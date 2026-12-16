mod catalog;

use std::borrow::Borrow;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use atc_shared::aircraft::{AircraftState, MovementMode};
use atc_shared::ground::AnchorCapability;
#[cfg(test)]
use atc_shared::ground::GroundAnchor;
use atc_shared::ids::{
    AircraftId, AtcCallsign, PositionId, SectorId, SessionHash, SessionId, TrainerId,
};
use atc_shared::protocol::{
    AircraftEventPayload, AircraftRemovedPayload, ServerEvent, SessionUpdatedPayload,
};
use atc_shared::role::StudentPositionType;
use atc_shared::runway::RunwayCatalog;
use atc_shared::scenario::ResolvedScenario;
use atc_shared::sector::{SectorIdentity, BUILTIN_SECTOR_ID, BUILTIN_SECTOR_NAME};
use atc_shared::session::{
    ConnectionState, SessionCatalog, SessionState, SessionStatus, SessionSummary, StudentPosition,
    TrainerInfo, DEFAULT_TRANSITION_ALTITUDE_FT,
};
use rand::distr::{Alphanumeric, SampleString};
use time::OffsetDateTime;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::auth::TokenSubject;
use crate::config::ServerConfig;
use crate::error::AppError;
use crate::logging::{SessionLog, SessionStartLog};
use crate::sim::ground::{anchor_with, taxi_route};
use crate::sim::{begin, spawn_session_loop, AircraftMotion, MotionStart};

pub(crate) use catalog::SessionSeed;

/// Capacity for per-session broadcast channels (v1 = 2 trainers + 1 student).
const BROADCAST_CAPACITY: usize = 64;

pub struct SessionRecord {
    pub(crate) catalog: SessionCatalog,
    pub(crate) runways: RunwayCatalog,
    pub(crate) motions: HashMap<AircraftId, AircraftMotion>,
    pub session_id: SessionId,
    pub(crate) session_hash: SessionHash,
    pub(crate) name: String,
    pub status: SessionStatus,
    pub(crate) sector_id: SectorId,
    pub(crate) sector_name: String,
    pub(crate) airport_icao: Option<String>,
    pub(crate) emulated_neighbors: Vec<AtcCallsign>,
    pub(crate) student_position: Option<StudentPosition>,
    pub(crate) trainers: Vec<TrainerInfo>,
    pub aircraft: Vec<AircraftState>,
    pub(crate) active_runway: String,
    pub(crate) metar: String,
    pub(crate) transition_altitude_ft: i32,
    pub(crate) revision: u64,
    pub(crate) broadcaster: broadcast::Sender<Arc<ServerEvent>>,
    pub(crate) log: Arc<SessionLog>,
    pub(crate) sim_task: Option<JoinHandle<()>>,
    pub(crate) events: SessionEvents,
    pub(crate) position_track_elapsed_secs: f64,
}

#[derive(Default)]
pub(crate) struct SessionEvents {
    pub(crate) pending: VecDeque<Arc<ServerEvent>>,
    publishing: bool,
}

impl Drop for SessionRecord {
    fn drop(&mut self) {
        if let Some(task) = self.sim_task.take() {
            task.abort();
        }
    }
}

impl SessionRecord {
    /// Replace the session anchor catalog and rebuild the precomputed [`RunwayCatalog`].
    #[cfg(test)]
    pub fn set_anchors(&mut self, anchors: Vec<GroundAnchor>) {
        self.runways = RunwayCatalog::from_anchors(&anchors);
        self.catalog.anchors = anchors;
    }

    /// Advance the session's monotonic revision counter and return the new value.
    pub(crate) fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    /// Start a new motion for `self.aircraft[idx]`, clearing all prior mode-owned fields first.
    pub(crate) fn start_motion(&mut self, idx: usize, start: MotionStart) {
        let aircraft = &mut self.aircraft[idx];
        let motion = begin(aircraft, start);
        self.motions.insert(aircraft.aircraft_id.clone(), motion);
    }

    /// Open the single student position for this session, enforcing ended/duplicate guards.
    pub(crate) fn open_student_position(
        &mut self,
        arc: &Arc<Mutex<Self>>,
        position_type: StudentPositionType,
    ) -> Result<StudentPosition, AppError> {
        if self.status == SessionStatus::Ended {
            return Err(AppError::SessionEnded);
        }
        if self.student_position.is_some() {
            return Err(AppError::StudentPositionAlreadyExists);
        }
        let position = StudentPosition {
            position_id: PositionId::new(prefixed_id("pos_", 6)),
            position_type,
            position_callsign: None,
            frequency_mhz: None,
            occupied: false,
            connection_state: ConnectionState::Disconnected,
        };
        self.student_position = Some(position.clone());
        self.status = SessionStatus::WaitingForStudent;
        self.ensure_sim_task(arc);
        self.next_revision();
        Ok(position)
    }

    /// Mark the open student position as occupied when a student joins.
    pub(crate) fn occupy_student_position(&mut self) -> Result<StudentPosition, AppError> {
        let position = self
            .student_position
            .as_mut()
            .ok_or(AppError::StudentPositionMissing)?;
        if position.occupied {
            return Err(AppError::StudentPositionOccupied);
        }
        position.occupied = true;
        let snapshot = position.clone();
        self.next_revision();
        Ok(snapshot)
    }

    /// Transition the session to [`SessionStatus::Running`] and return its start log header.
    pub(crate) fn start(&mut self, arc: &Arc<Mutex<Self>>) -> Result<SessionStartLog, AppError> {
        if self.student_position.is_none() {
            return Err(AppError::StudentPositionMissing);
        }
        self.status = SessionStatus::Running;
        self.ensure_sim_task(arc);
        self.next_revision();
        Ok(self.session_start_log())
    }

    /// Update WebSocket connection state for `subject` and return student log data when applicable.
    pub(crate) fn set_connected(
        &mut self,
        subject: &TokenSubject,
        connected: bool,
    ) -> Option<(Arc<SessionLog>, StudentPosition)> {
        match subject {
            TokenSubject::Trainer { trainer_id } => {
                if let Some(trainer) = self
                    .trainers
                    .iter_mut()
                    .find(|trainer| trainer.trainer_id == *trainer_id)
                {
                    trainer.connected = connected;
                }
                None
            }
            TokenSubject::Student { .. } => {
                let log = Arc::clone(&self.log);
                self.student_position.as_mut().map(|position| {
                    position.connection_state = if connected {
                        ConnectionState::Connected
                    } else {
                        ConnectionState::Disconnected
                    };
                    (log, position.clone())
                })
            }
        }
    }

    pub(crate) fn ensure_sim_task(&mut self, arc: &Arc<Mutex<Self>>) {
        if self.sim_task.is_none() && self.status != SessionStatus::Ended {
            self.sim_task = spawn_session_loop(Arc::downgrade(arc));
        }
    }

    /// Take ownership of the background 1 Hz simulation task handle (e.g. to await clean
    /// termination after setting [`SessionStatus::Ended`]).
    #[must_use]
    pub fn take_sim_task(&mut self) -> Option<JoinHandle<()>> {
        self.sim_task.take()
    }

    /// Snapshot of session metadata for `event=session_started` log lines.
    #[must_use]
    pub fn session_start_log(&self) -> SessionStartLog {
        SessionStartLog {
            name: self.name.clone(),
            airport_icao: self.airport_icao.clone(),
            sector_name: self.sector_name.clone(),
            active_runway: self.active_runway.clone(),
            position_type: self.student_position.as_ref().map(|p| p.position_type),
            position_callsign: self
                .student_position
                .as_ref()
                .and_then(|p| p.position_callsign.as_ref())
                .map(|c| c.as_str().to_owned()),
            aircraft_count: self.aircraft.len(),
            status: self.status,
        }
    }

    #[must_use]
    pub fn to_state(&self) -> SessionState {
        SessionState {
            session_id: self.session_id.clone(),
            name: self.name.clone(),
            session_hash: self.session_hash.clone(),
            status: self.status,
            sector_id: self.sector_id.clone(),
            sector_name: self.sector_name.clone(),
            airport_icao: self.airport_icao.clone(),
            atc_positions: self.catalog.atc_positions.clone(),
            traffic_patterns: self.catalog.traffic_patterns.clone(),
            vfr_points: self.catalog.vfr_points.clone(),
            emulated_neighbors: self.emulated_neighbors.clone(),
            student_position: self.student_position.clone(),
            trainers: self.trainers.clone(),
            aircraft: self.aircraft.clone(),
            active_runway: self.active_runway.clone(),
            metar: self.metar.clone(),
            transition_altitude_ft: self.transition_altitude_ft,
            server_time: OffsetDateTime::now_utc(),
            revision: self.revision,
        }
    }

    pub(crate) fn queue_aircraft_created(&mut self, idx: usize) {
        let aircraft = self.aircraft[idx].clone();
        self.events
            .pending
            .push_back(Arc::new(ServerEvent::AircraftCreated(Box::new(
                AircraftEventPayload { aircraft },
            ))));
    }

    pub(crate) fn queue_aircraft_updated(&mut self, idx: usize) -> AircraftId {
        let revision = self.next_revision();
        self.aircraft[idx].revision = revision;
        let aircraft = self.aircraft[idx].clone();
        let aircraft_id = aircraft.aircraft_id.clone();
        self.events
            .pending
            .push_back(Arc::new(ServerEvent::AircraftUpdated(Box::new(
                AircraftEventPayload { aircraft },
            ))));
        aircraft_id
    }

    pub(crate) fn queue_aircraft_removed(&mut self, aircraft_id: AircraftId) {
        let revision = self.next_revision();
        self.events
            .pending
            .push_back(Arc::new(ServerEvent::AircraftRemoved(
                AircraftRemovedPayload {
                    aircraft_id,
                    revision,
                },
            )));
    }

    /// Bump the revision and queue a `SessionUpdated` event for publication.
    pub(crate) fn queue_session_update(
        &mut self,
        status: Option<SessionStatus>,
        active_runway: Option<String>,
    ) -> u64 {
        if let Some(s) = status {
            self.status = s;
        }
        if let Some(r) = &active_runway {
            self.active_runway.clone_from(r);
        }
        self.push_session_updated(status, active_runway, None, None)
    }

    /// Bump the revision and queue already-applied incremental session deltas for publication.
    pub(crate) fn queue_session_delta(
        &mut self,
        student_position: Option<StudentPosition>,
        emulated_neighbors: Option<Vec<AtcCallsign>>,
    ) -> u64 {
        self.push_session_updated(None, None, student_position, emulated_neighbors)
    }

    fn push_session_updated(
        &mut self,
        status: Option<SessionStatus>,
        active_runway: Option<String>,
        student_position: Option<StudentPosition>,
        emulated_neighbors: Option<Vec<AtcCallsign>>,
    ) -> u64 {
        let revision = self.next_revision();
        let payload = SessionUpdatedPayload {
            status,
            active_runway,
            student_position,
            emulated_neighbors,
            revision,
        };
        self.events
            .pending
            .push_back(Arc::new(ServerEvent::SessionUpdated(Box::new(payload))));
        revision
    }

    #[must_use]
    pub fn to_summary(&self) -> SessionSummary {
        SessionSummary {
            session_id: self.session_id.clone(),
            name: self.name.clone(),
            session_hash: self.session_hash.clone(),
            status: self.status,
            student_position_type: self.student_position.as_ref().map(|p| p.position_type),
            student_connected: self
                .student_position
                .as_ref()
                .is_some_and(|p| p.connection_state == ConnectionState::Connected),
            connected_trainers: self.trainers.iter().filter(|t| t.connected).count(),
        }
    }
}

pub(crate) fn lock_session(
    arc: &Mutex<SessionRecord>,
) -> Result<MutexGuard<'_, SessionRecord>, AppError> {
    arc.lock()
        .map_err(|_| AppError::Internal("session state poisoned".into()))
}

pub(crate) fn publish_session_events(arc: &Mutex<SessionRecord>) -> Result<(), AppError> {
    let mut rec = lock_session(arc)?;
    if rec.events.publishing || rec.events.pending.is_empty() {
        return Ok(());
    }
    // One publisher preserves mutation order while releasing the state lock for each send.
    rec.events.publishing = true;
    let broadcaster = rec.broadcaster.clone();
    while let Some(event) = rec.events.pending.pop_front() {
        drop(rec);
        let _ = broadcaster.send(event);
        rec = lock_session(arc)?;
    }
    rec.events.publishing = false;
    Ok(())
}

/// Publish a session update after applying it to the authoritative state.
pub fn update_session(
    arc: &Mutex<SessionRecord>,
    status: Option<SessionStatus>,
    active_runway: Option<String>,
) -> Result<u64, AppError> {
    let revision = lock_session(arc)?.queue_session_update(status, active_runway);
    publish_session_events(arc)?;
    Ok(revision)
}

#[derive(Default)]
struct RegistryInner {
    by_id: HashMap<SessionId, Arc<Mutex<SessionRecord>>>,
    by_hash: HashMap<SessionHash, Arc<Mutex<SessionRecord>>>,
}

#[derive(Default)]
pub struct SessionRegistry {
    inner: RwLock<RegistryInner>,
}

impl SessionRegistry {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn create(
        &self,
        cfg: &ServerConfig,
        name: String,
        lead_trainer_id: TrainerId,
        sector: Option<SectorIdentity>,
    ) -> Result<Arc<Mutex<SessionRecord>>, AppError> {
        self.create_seeded(
            cfg,
            name,
            lead_trainer_id,
            sector,
            None,
            SessionCatalog::default(),
        )
    }

    /// Create an in-app session, optionally seeded by a scenario resolved against its local sector.
    pub fn create_with_scenario(
        &self,
        cfg: &ServerConfig,
        name: String,
        lead_trainer_id: TrainerId,
        sector: SectorIdentity,
        scenario: Option<ResolvedScenario>,
        catalog: SessionCatalog,
    ) -> Result<Arc<Mutex<SessionRecord>>, AppError> {
        let seed = scenario.map(|scenario| SessionSeed {
            airport_icao: Some(scenario.airport_icao),
            aircraft: scenario.aircraft,
            active_runway: scenario.initial_active_runway,
            metar: scenario.metar,
            transition_altitude_ft: scenario.transition_altitude_ft,
        });
        self.create_seeded(cfg, name, lead_trainer_id, Some(sector), seed, catalog)
    }

    pub(crate) fn create_seeded(
        &self,
        cfg: &ServerConfig,
        name: String,
        lead_trainer_id: TrainerId,
        sector: Option<SectorIdentity>,
        seed: Option<SessionSeed>,
        catalog: SessionCatalog,
    ) -> Result<Arc<Mutex<SessionRecord>>, AppError> {
        let seed = catalog::resolve_seed(cfg, seed)?;
        let SessionSeed {
            airport_icao,
            mut aircraft,
            active_runway,
            metar,
            transition_altitude_ft,
        } = seed.unwrap_or_else(|| SessionSeed {
            airport_icao: None,
            aircraft: Vec::new(),
            active_runway: "18".into(),
            metar: String::new(),
            transition_altitude_ft: DEFAULT_TRANSITION_ALTITUDE_FT,
        });
        let catalog = catalog::validate_and_normalize_catalog(catalog, airport_icao.as_deref())?;

        let mut motions = HashMap::new();
        for entry in &mut aircraft {
            let physical = &mut entry.physical;
            if !physical.active_ground_route.is_empty() {
                let route = taxi_route(&catalog.anchors, &physical.active_ground_route)?;
                let mut motion = AircraftMotion::default();
                motion.replace_route(physical, &route, &catalog.anchors);
                motions.insert(entry.aircraft_id.clone(), motion);
            } else if physical.movement_mode == MovementMode::Pushback {
                if let Some(plan) = physical.active_pushback.clone() {
                    let anchor = anchor_with(
                        &catalog.anchors,
                        &plan.anchor_id,
                        AnchorCapability::PushbackFacing(plan.facing_deg),
                    )?;
                    let mut motion = AircraftMotion::default();
                    motion.start_pushback(physical, anchor, plan);
                    motions.insert(entry.aircraft_id.clone(), motion);
                }
            }
            entry.physical.heading_deg = entry.physical.heading_deg.rem_euclid(360.0);
            entry.active_path = None;
            entry.revision = 1;
        }

        let session_id = SessionId::new(prefixed_id("sess_", 8));
        let session_hash = SessionHash::new(prefixed_upper_id("join-", 6));

        let (broadcaster, _) = broadcast::channel(BROADCAST_CAPACITY);
        let log = Arc::new(
            SessionLog::new(session_id.clone(), cfg.log_dir.as_deref())
                .map_err(|e| AppError::Internal(format!("log init: {e}")))?,
        );

        let (sector_id, sector_name) = match sector {
            Some(identity) => (identity.sector_id, identity.name),
            None => (
                SectorId::new(BUILTIN_SECTOR_ID),
                BUILTIN_SECTOR_NAME.to_owned(),
            ),
        };

        let runways = RunwayCatalog::from_anchors(&catalog.anchors);
        let record = SessionRecord {
            catalog,
            runways,
            motions,
            session_id: session_id.clone(),
            session_hash: session_hash.clone(),
            name,
            status: SessionStatus::Draft,
            sector_id,
            sector_name,
            airport_icao,
            emulated_neighbors: Vec::new(),
            student_position: None,
            trainers: vec![TrainerInfo {
                trainer_id: lead_trainer_id,
                connected: true,
            }],
            aircraft,
            active_runway,
            metar,
            transition_altitude_ft,
            revision: 1,
            broadcaster,
            log,
            sim_task: None,
            events: SessionEvents::default(),
            position_track_elapsed_secs: 0.0,
        };
        let arc = Arc::new(Mutex::new(record));
        lock_session(&arc)?.ensure_sim_task(&arc);
        let mut inner = self
            .inner
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        inner.by_id.insert(session_id, Arc::clone(&arc));
        inner.by_hash.insert(session_hash, Arc::clone(&arc));
        drop(inner);
        Ok(arc)
    }

    #[must_use]
    pub fn get<Q>(&self, id: &Q) -> Option<Arc<Mutex<SessionRecord>>>
    where
        SessionId: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .by_id
            .get(id)
            .cloned()
    }

    #[must_use]
    pub fn find_by_hash<Q>(&self, hash: &Q) -> Option<Arc<Mutex<SessionRecord>>>
    where
        SessionHash: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .by_hash
            .get(hash)
            .cloned()
    }
}

#[must_use]
pub fn prefixed_id(prefix: &str, random_len: usize) -> String {
    let mut out = String::with_capacity(prefix.len() + random_len);
    out.push_str(prefix);
    let mut rng = rand::rng();
    Alphanumeric.append_string(&mut rng, &mut out, random_len);
    out
}

#[must_use]
pub fn prefixed_upper_id(prefix: &str, random_len: usize) -> String {
    let mut out = prefixed_id(prefix, random_len);
    out[prefix.len()..].make_ascii_uppercase();
    out
}

#[cfg(test)]
mod tests {
    use atc_shared::aircraft::{MovementMode, PhysicalAircraftState};
    use atc_shared::fixtures::{base_aircraft, ground_anchor};
    use atc_shared::ground::{AnchorCapability, GroundState, PushbackPlan};
    use atc_shared::ids::{GroundAnchorId, TrainerId};
    use atc_shared::role::StudentPositionType;
    use atc_shared::session::{SessionCatalog, SessionStatus};

    use super::{SessionRegistry, SessionSeed};
    use crate::config::ServerConfig;
    use crate::error::AppError;
    use crate::sim::{step_session, SIM_TICK_SECS};

    #[test]
    fn session_creation_rebuilds_initial_pushback_motion_and_enforces_open_guards() {
        let registry = SessionRegistry::new();
        let cfg = ServerConfig::test_default();
        let mut ac = base_aircraft("ac_pb", "PB1", 0.0, 0.0);
        ac.physical = PhysicalAircraftState {
            ground_state: GroundState::Pushback,
            movement_mode: MovementMode::Pushback,
            active_pushback: Some(PushbackPlan {
                anchor_id: GroundAnchorId::new("PB-1"),
                facing_deg: 90,
                with_startup: true,
            }),
            ..PhysicalAircraftState::parked_at(0.0, 0.0, 0.0)
        };
        let catalog = SessionCatalog {
            anchors: vec![ground_anchor(
                "PB-1",
                -0.0004,
                0.0,
                vec![AnchorCapability::PushbackFacing(90)],
            )],
            ..SessionCatalog::default()
        };
        let seed = SessionSeed {
            airport_icao: Some("UKBB".into()),
            aircraft: vec![ac],
            active_runway: "36R".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        };
        let arc = registry
            .create_seeded(
                &cfg,
                "pb-init".into(),
                TrainerId::new("tr_1"),
                None,
                Some(seed),
                catalog,
            )
            .unwrap();

        {
            let mut rec = arc.lock().unwrap();
            assert!(rec.motions.contains_key(&rec.aircraft[0].aircraft_id));
            let before_lat = rec.aircraft[0].physical.lat_deg;
            let _ = step_session(&mut rec, SIM_TICK_SECS);
            assert!(rec.aircraft[0].physical.lat_deg < before_lat);

            // Opening a student position succeeds once, then rejects duplicates.
            rec.open_student_position(&arc, StudentPositionType::Gnd)
                .unwrap();
            assert!(matches!(
                rec.open_student_position(&arc, StudentPositionType::Gnd),
                Err(AppError::StudentPositionAlreadyExists)
            ));

            // Ended sessions reject opening a student position even when none exists.
            rec.student_position = None;
            rec.status = SessionStatus::Ended;
            assert!(matches!(
                rec.open_student_position(&arc, StudentPositionType::Gnd),
                Err(AppError::SessionEnded)
            ));
        }
    }
}
