use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use atc_shared::aircraft::MovementMode;
use atc_shared::ids::AircraftId;
use atc_shared::protocol::{AircraftEventPayload, AircraftRemovedPayload, ServerEvent};
use atc_shared::session::SessionStatus;
use atc_shared::visibility::ControlledVolume;
use tokio::task::JoinHandle;
use tokio::time::{interval_at, Instant, MissedTickBehavior};

use crate::logging::{
    AircraftPhase, AircraftTelemetry, LogActor, PhaseChangeRecord, PositionTrackSample, SessionLog,
};
use crate::sessions::{lock_session, publish_session_events, SessionRecord};

use super::runway;
use super::{AircraftMotion, TrafficSnapshot};

pub const SIM_TICK_SECS: f64 = 1.0;
pub const POSITION_TRACK_INTERVAL_SECS: f64 = 10.0;

const ACTION_LEFT_TOWER_VIEW: &str = "left_tower_view";
const ACTION_SIM_TICK: &str = "sim_tick";
const DESC_LEFT_TOWER_VIEW: &str = "Left tower airspace (removed)";

/// Aircraft update produced by a simulation tick, ready to broadcast after releasing
/// the session lock.
#[derive(Debug)]
pub struct PendingSimEmit {
    pub aircraft_id: AircraftId,
    pub event: Arc<ServerEvent>,
    pub action: &'static str,
}

/// Structured session-log entries produced by a simulation tick, flushed after releasing
/// the session lock.
#[derive(Debug, Default)]
pub struct PendingSimLogs {
    pub phase_changes: Vec<PhaseChangeRecord>,
    pub position_tracks: Vec<PositionTrackSample>,
    pub removals: Vec<(AircraftId, String)>,
}

impl PendingSimLogs {
    fn clear(&mut self) {
        self.phase_changes.clear();
        self.position_tracks.clear();
        self.removals.clear();
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.phase_changes.is_empty() && self.position_tracks.is_empty() && self.removals.is_empty()
    }

    fn flush_to(&mut self, log: &SessionLog) {
        for change in self.phase_changes.drain(..) {
            log.write_phase_change(LogActor::Sim, &change);
        }
        for (_, callsign) in self.removals.drain(..) {
            log.write_command(LogActor::Sim, Some(&callsign), DESC_LEFT_TOWER_VIEW);
        }
        for sample in self.position_tracks.drain(..) {
            log.write_position_track(&sample);
        }
    }
}

/// Advance all active aircraft motions in `rec` by `dt_secs` and collect structured
/// phase-change and periodic 10-second position-tracking log entries.
pub fn step_session_into_with_logs(
    rec: &mut SessionRecord,
    dt_secs: f64,
    snapshots: &mut Vec<TrafficSnapshot>,
    emits: &mut Vec<PendingSimEmit>,
    logs: &mut PendingSimLogs,
) {
    emits.clear();
    logs.clear();
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }

    rec.position_track_elapsed_secs += dt_secs;

    let has_pending_work = !rec.motions.is_empty()
        || rec.aircraft.iter().any(|ac| {
            ac.active_path.is_some()
                || (ac.physical.movement_mode == MovementMode::Pushback
                    && ac.physical.active_pushback.is_some())
        });

    if has_pending_work {
        snapshots.clear();
        snapshots.extend(
            rec.aircraft
                .iter()
                .map(|ac| TrafficSnapshot::from(&ac.physical)),
        );

        let SessionRecord {
            anchors,
            runways,
            student_position,
            motions,
            aircraft,
            revision,
            ..
        } = rec;
        let airport = runways.centroid();
        let departure_volume =
            ControlledVolume::for_departures(student_position.as_ref().map(|pos| pos.position_type));
        let mut left_tower_view = false;

        for (idx, ac) in aircraft.iter_mut().enumerate() {
            let phase_before = AircraftPhase::from_physical(&ac.physical);
            let needs_pushback_entry = ac.physical.movement_mode == MovementMode::Pushback
                && ac.physical.active_pushback.is_some()
                && !motions.contains_key(&ac.aircraft_id);
            if needs_pushback_entry {
                motions.insert(ac.aircraft_id.clone(), AircraftMotion::default());
            }

            let mut changed = false;
            let mut remove_motion = false;
            if let Some(motion) = motions.get_mut(&ac.aircraft_id) {
                let others = snapshots[..idx]
                    .iter()
                    .chain(&snapshots[idx + 1..])
                    .copied();
                changed = motion.step(&mut ac.physical, anchors, others, dt_secs);
                if !motion.is_flight_path_active() && ac.active_path.is_some() {
                    ac.active_path = None;
                    changed = true;
                }
                remove_motion = motion.is_idle();
            } else if ac.active_path.is_some() {
                ac.active_path = None;
                changed = true;
            }

            if remove_motion {
                motions.remove(&ac.aircraft_id);
            }

            let phase_after = AircraftPhase::from_physical(&ac.physical);
            if phase_before != phase_after {
                logs.phase_changes.push(PhaseChangeRecord {
                    aircraft_id: ac.aircraft_id.clone(),
                    callsign: ac.callsign.clone(),
                    from: phase_before,
                    to: phase_after,
                    telemetry: AircraftTelemetry::from(&ac.physical),
                });
            }

            if runway::departure_left_controlled_volume(&ac.physical, airport, departure_volume) {
                motions.remove(&ac.aircraft_id);
                left_tower_view = true;
                *revision = revision.saturating_add(1);
                logs.removals
                    .push((ac.aircraft_id.clone(), ac.callsign.clone()));
                emits.push(PendingSimEmit {
                    aircraft_id: ac.aircraft_id.clone(),
                    event: Arc::new(ServerEvent::AircraftRemoved(AircraftRemovedPayload {
                        aircraft_id: ac.aircraft_id.clone(),
                        revision: *revision,
                    })),
                    action: ACTION_LEFT_TOWER_VIEW,
                });
            } else if changed {
                *revision = revision.saturating_add(1);
                ac.revision = *revision;
                emits.push(PendingSimEmit {
                    aircraft_id: ac.aircraft_id.clone(),
                    event: Arc::new(ServerEvent::AircraftUpdated(Box::new(
                        AircraftEventPayload {
                            aircraft: ac.clone(),
                        },
                    ))),
                    action: ACTION_SIM_TICK,
                });
            }
        }

        if left_tower_view {
            aircraft.retain(|ac| {
                !runway::departure_left_controlled_volume(&ac.physical, airport, departure_volume)
            });
        }
    }

    if rec.position_track_elapsed_secs >= POSITION_TRACK_INTERVAL_SECS {
        rec.position_track_elapsed_secs %= POSITION_TRACK_INTERVAL_SECS;
        for ac in &rec.aircraft {
            logs.position_tracks.push(PositionTrackSample {
                aircraft_id: ac.aircraft_id.clone(),
                callsign: ac.callsign.clone(),
                phase: AircraftPhase::from_physical(&ac.physical),
                telemetry: AircraftTelemetry::from(&ac.physical),
            });
        }
    }
}

/// Deterministic single-tick entry point for unit tests and direct simulation stepping.
#[must_use]
pub fn step_session(rec: &mut SessionRecord, dt_secs: f64) -> Vec<PendingSimEmit> {
    let mut snapshots = Vec::new();
    let mut emits = Vec::new();
    let mut logs = PendingSimLogs::default();
    step_session_into_with_logs(rec, dt_secs, &mut snapshots, &mut emits, &mut logs);
    logs.flush_to(&rec.log);
    emits
}

/// Spawn the unified 1 Hz per-session simulation task if a Tokio runtime is active.
pub(crate) fn spawn_session_loop(session: Weak<Mutex<SessionRecord>>) -> Option<JoinHandle<()>> {
    tokio::runtime::Handle::try_current()
        .ok()
        .map(|handle| handle.spawn(run_session_loop(session)))
}

async fn run_session_loop(session: Weak<Mutex<SessionRecord>>) {
    let period = Duration::from_secs_f64(SIM_TICK_SECS);
    let mut ticker = interval_at(Instant::now() + period, period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let mut snapshots = Vec::new();
    let mut emits = Vec::new();
    let mut logs = PendingSimLogs::default();

    loop {
        ticker.tick().await;
        let Some(arc) = session.upgrade() else {
            break;
        };

        let (publish_events, log) = {
            let Ok(mut rec) = lock_session(&arc) else {
                break;
            };
            match rec.status {
                SessionStatus::Ended => break,
                SessionStatus::Draft | SessionStatus::Paused => (false, None),
                SessionStatus::Running | SessionStatus::WaitingForStudent => {
                    step_session_into_with_logs(
                        &mut rec,
                        SIM_TICK_SECS,
                        &mut snapshots,
                        &mut emits,
                        &mut logs,
                    );
                    let has_emits = !emits.is_empty();
                    if has_emits {
                        rec.events
                            .pending
                            .extend(emits.iter().map(|update| Arc::clone(&update.event)));
                    }
                    let log = (!logs.is_empty()).then(|| Arc::clone(&rec.log));
                    (has_emits, log)
                }
            }
        };

        if publish_events {
            if publish_session_events(&arc).is_err() {
                break;
            }
            emits.clear();
        }
        if let Some(log) = log {
            logs.flush_to(&log);
        }
    }
}
