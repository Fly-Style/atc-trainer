pub mod airborne;
pub mod pattern;
pub mod runway;

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use atc_shared::aircraft::{FlightPath, MovementMode, PhysicalAircraftState, TargetAltitude};
use atc_shared::ground::{
    append_bounded_corner_fillet, bounded_corner_fillet_polyline, AnchorSpeedClass, GroundAnchor,
    GroundState, PushbackPlan,
};
use atc_shared::ids::AircraftId;
use atc_shared::performance::AircraftPerformance;
use atc_shared::protocol::{AircraftEventPayload, AircraftRemovedPayload, ServerEvent};
use atc_shared::session::SessionStatus;
use tokio::task::JoinHandle;
use tokio::time::{interval_at, Instant, MissedTickBehavior};

pub use airborne::{step_airborne, AirborneMotion, AirborneTarget, TurnDirection};
pub use pattern::{DirectToPoint, TrafficPatternMotion};
use runway::{Approach, Rollout, RunwayNext, TakeoffRoll};

use crate::logging::{
    AircraftPhase, AircraftTelemetry, PhaseChangeRecord, PositionTrackSample, SessionLog,
    ACTOR_SIM,
};
use crate::sessions::{lock_session, publish_session_events, SessionRecord};

pub const SIM_TICK_SECS: f64 = 1.0;
pub const POSITION_TRACK_INTERVAL_SECS: f64 = 10.0;

const ACTION_LEFT_TOWER_VIEW: &str = "left_tower_view";
const ACTION_SIM_TICK: &str = "sim_tick";
const RESULT_REMOVED: &str = "removed";
const RESULT_STATE_UPDATED: &str = "state updated";

const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;
const METRES_PER_SECOND_PER_KNOT: f64 = 1852.0 / 3600.0;
const TAXI_ACCEL_KT_PER_SEC: f64 = 2.5;
const TAXI_BRAKE_KT_PER_SEC: f64 = 3.5;
const TURN_SPEED_KT: f64 = 10.0;
const PUSHBACK_SPEED_KT: f64 = 4.0;
const MAX_TOW_SPEED_KT: f64 = 7.5;
const PUSHBACK_TURN_RADIUS_M: f64 = 12.0;
const PUSHBACK_ACCEL_KT_PER_SEC: f64 = 2.0;
const PUSHBACK_TURN_DEG_PER_SEC: f64 = 12.0;
const MIN_FLIGHT_PATH_SPEED_KT: f64 = 1.0;
const OCCUPIED_SPEED_KT: f32 = 0.1;
const OCCUPIED_RADIUS_M: f64 = 25.0;
const OCCUPIED_STANDOFF_M: f64 = 35.0;
const ARRIVAL_TOLERANCE_M: f64 = 0.000_01;

/// Lightweight `Copy` traffic view used for start-of-tick occupancy checks without cloning
/// full `PhysicalAircraftState` records.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrafficSnapshot {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub ground_speed_kt: f32,
    pub movement_mode: MovementMode,
}

impl From<&PhysicalAircraftState> for TrafficSnapshot {
    fn from(physical: &PhysicalAircraftState) -> Self {
        Self {
            lat_deg: physical.lat_deg,
            lon_deg: physical.lon_deg,
            ground_speed_kt: physical.ground_speed_kt,
            movement_mode: physical.movement_mode,
        }
    }
}

/// Aircraft update produced by a simulation tick, ready to broadcast after releasing
/// the session lock.
#[derive(Debug)]
pub struct PendingSimEmit {
    pub aircraft_id: AircraftId,
    pub event: Arc<ServerEvent>,
    pub action: &'static str,
    pub result: &'static str,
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
            log.write_phase_change(ACTOR_SIM, &change);
        }
        for (aircraft_id, callsign) in self.removals.drain(..) {
            log.write_aircraft(
                ACTOR_SIM,
                &aircraft_id,
                &callsign,
                ACTION_LEFT_TOWER_VIEW,
                RESULT_REMOVED,
            );
        }
        for sample in self.position_tracks.drain(..) {
            log.write_position_track(&sample);
        }
    }
}

/// Per-aircraft movement state covering both ground routes and airborne `FlightPath` routes.
/// The session owns one instance per moving aircraft; no runtime or wall clock is used here.
#[derive(Debug, Default)]
pub struct AircraftMotion {
    active: ActiveMotion,
}

#[derive(Debug, Default)]
enum ActiveMotion {
    #[default]
    Idle,
    Taxi(Box<TaxiRoute>),
    Pushback(Box<PushbackMotion>),
    FlightPath(Box<FlightPathMotion>),
    Airborne(Box<AirborneMotion>),
    Takeoff(Box<TakeoffRoll>),
    Approach(Box<Approach>),
    Rollout(Box<Rollout>),
    TrafficPattern(Box<TrafficPatternMotion>),
    DirectTo(Box<DirectToPoint>),
}

impl AircraftMotion {
    /// Commit a new taxi trajectory only after checking the occupied-anchor standoff.
    #[must_use]
    pub(crate) fn start_taxi(
        aircraft: &mut PhysicalAircraftState,
        route: &[&GroundAnchor],
        catalog: &[GroundAnchor],
        others: impl Iterator<Item = TrafficSnapshot> + Clone,
    ) -> Option<Self> {
        let taxi = TaxiRoute::new(aircraft, route, catalog);
        if taxi.first_occupied(others, OCCUPIED_STANDOFF_M).is_some() {
            return None;
        }
        aircraft.active_ground_route.clear();
        aircraft
            .active_ground_route
            .extend(route.iter().map(|anchor| anchor.id.clone()));
        aircraft.active_ground_leg_speed_kt = taxi.current_leg_speed_kt();
        aircraft.auto_stopped_for_occupancy = false;
        aircraft.movement_mode = MovementMode::Taxiing;
        Some(Self {
            active: ActiveMotion::Taxi(Box::new(taxi)),
        })
    }

    /// Replace both the active anchor list and its trajectory with already validated anchors.
    /// Clearing a moving route retains its trajectory until braking finishes.
    pub fn replace_route(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        route: &[&GroundAnchor],
        catalog: &[GroundAnchor],
    ) {
        aircraft.active_ground_route.clear();
        aircraft
            .active_ground_route
            .extend(route.iter().map(|anchor| anchor.id.clone()));
        aircraft.auto_stopped_for_occupancy = false;
        if route.is_empty() {
            aircraft.active_ground_leg_speed_kt = None;
            if aircraft.movement_mode == MovementMode::Taxiing {
                if let ActiveMotion::Taxi(active_route) = &mut self.active {
                    active_route.stop_requested = true;
                }
            } else {
                self.active = ActiveMotion::Idle;
            }
            return;
        }

        let taxi = TaxiRoute::new(aircraft, route, catalog);
        aircraft.active_ground_leg_speed_kt = taxi.current_leg_speed_kt();
        self.active = ActiveMotion::Taxi(Box::new(taxi));
    }

    /// Start an atomic pushback to an already validated anchor and facing heading.
    pub fn start_pushback(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        anchor: &GroundAnchor,
        plan: PushbackPlan,
    ) {
        aircraft.active_pushback = Some(plan.clone());
        aircraft.movement_mode = MovementMode::Pushback;
        self.active = ActiveMotion::Pushback(Box::new(PushbackMotion::new(aircraft, anchor, plan)));
    }

    /// Start an airborne/path trajectory along the validated `FlightPath` waypoints.
    pub fn start_flight_path(&mut self, aircraft: &PhysicalAircraftState, path: &FlightPath) {
        self.active = ActiveMotion::FlightPath(Box::new(FlightPathMotion::new(aircraft, path)));
    }

    /// Start or update continuous airborne motion governed by `performance` and `target`.
    pub fn set_airborne_target(
        &mut self,
        performance: AircraftPerformance,
        target: AirborneTarget,
    ) {
        self.active = ActiveMotion::Airborne(Box::new(AirborneMotion::new(performance, target)));
    }

    /// Replace the motion with an already prepared airborne motion.
    pub fn set_airborne(&mut self, motion: AirborneMotion) {
        self.active = ActiveMotion::Airborne(Box::new(motion));
    }

    /// Start a line-up and takeoff roll that `TakeoffRoll::start` prepared.
    pub fn start_takeoff(&mut self, roll: TakeoffRoll) {
        self.active = ActiveMotion::Takeoff(Box::new(roll));
    }

    /// Start an approach to a `TDZ` anchor.
    pub fn start_approach(&mut self, approach: Approach) {
        self.active = ActiveMotion::Approach(Box::new(approach));
    }

    /// Start a braking roll on the runway.
    pub fn start_rollout(&mut self, rollout: Rollout) {
        self.active = ActiveMotion::Rollout(Box::new(rollout));
    }

    /// Start or replace a VFR traffic pattern motion.
    pub fn start_traffic_pattern(&mut self, pattern: TrafficPatternMotion) {
        self.active = ActiveMotion::TrafficPattern(Box::new(pattern));
    }

    /// Start a direct-to-point airborne motion (e.g. pattern departure toward a VFR point).
    pub fn start_direct_to(&mut self, direct: DirectToPoint) {
        self.active = ActiveMotion::DirectTo(Box::new(direct));
    }

    pub fn traffic_pattern_mut(&mut self) -> Option<&mut TrafficPatternMotion> {
        match &mut self.active {
            ActiveMotion::TrafficPattern(pattern) => Some(pattern),
            _ => None,
        }
    }

    pub fn airborne_mut(&mut self) -> Option<&mut AirborneMotion> {
        match &mut self.active {
            ActiveMotion::Airborne(airborne) => Some(airborne),
            _ => None,
        }
    }

    #[must_use]
    pub fn airborne(&self) -> Option<&AirborneMotion> {
        match &self.active {
            ActiveMotion::Airborne(airborne) => Some(airborne),
            _ => None,
        }
    }

    pub fn approach_mut(&mut self) -> Option<&mut Approach> {
        match &mut self.active {
            ActiveMotion::Approach(approach) => Some(approach),
            _ => None,
        }
    }

    #[must_use]
    pub fn approach(&self) -> Option<&Approach> {
        match &self.active {
            ActiveMotion::Approach(approach) => Some(approach),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_takeoff_active(&self) -> bool {
        match &self.active {
            ActiveMotion::Takeoff(_) => true,
            ActiveMotion::TrafficPattern(pattern) => pattern.is_takeoff_active(),
            _ => false,
        }
    }

    /// Request finite braking. Unvisited anchors remain available for resuming.
    pub fn request_stop(&mut self) {
        if let ActiveMotion::Taxi(route) = &mut self.active {
            route.stop_requested = true;
        }
    }

    /// Start or resume a loaded route if no occupied anchor is within the standoff distance.
    /// The command handler owns operational-state validation and transitions.
    #[must_use]
    pub fn resume(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        others: impl Iterator<Item = TrafficSnapshot> + Clone,
    ) -> bool {
        let ActiveMotion::Taxi(route) = &mut self.active else {
            return false;
        };
        if aircraft.active_ground_route.is_empty()
            || aircraft.movement_mode == MovementMode::Taxiing
            || route.first_occupied(others, OCCUPIED_STANDOFF_M).is_some()
        {
            return false;
        }

        route.stop_requested = false;
        aircraft.auto_stopped_for_occupancy = false;
        aircraft.movement_mode = MovementMode::Taxiing;
        true
    }

    #[must_use]
    pub const fn is_idle(&self) -> bool {
        matches!(self.active, ActiveMotion::Idle)
    }

    #[must_use]
    pub const fn is_flight_path_active(&self) -> bool {
        matches!(self.active, ActiveMotion::FlightPath(_))
    }

    #[must_use]
    pub const fn is_airborne_active(&self) -> bool {
        matches!(self.active, ActiveMotion::Airborne(_))
    }

    /// Advance pushback, taxiing, an active `FlightPath`, or continuous airborne motion and
    /// report whether state changed. Pass the other aircraft as observed at the start of the
    /// tick, excluding this aircraft.
    pub fn step(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        catalog: &[GroundAnchor],
        others: impl Iterator<Item = TrafficSnapshot> + Clone,
        dt_secs: f64,
    ) -> bool {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return false;
        }

        if let ActiveMotion::FlightPath(flight) = &mut self.active {
            let finished = flight.step(aircraft, dt_secs);
            if finished {
                self.active = ActiveMotion::Idle;
            }
            return true;
        }

        if let ActiveMotion::Airborne(airborne) = &self.active {
            return airborne.step(aircraft, dt_secs);
        }

        let next = match &mut self.active {
            ActiveMotion::Takeoff(roll) => Some(roll.step(aircraft, dt_secs)),
            ActiveMotion::Approach(approach) => Some(approach.step(aircraft, dt_secs)),
            ActiveMotion::Rollout(rollout) => Some(rollout.step(aircraft, dt_secs)),
            ActiveMotion::TrafficPattern(pattern) => Some(pattern.step(aircraft, dt_secs)),
            ActiveMotion::DirectTo(direct) => Some(direct.step(aircraft, dt_secs)),
            _ => None,
        };
        if let Some(next) = next {
            match next {
                RunwayNext::Stay => {}
                RunwayNext::Airborne(motion) => self.set_airborne(motion),
                RunwayNext::Rollout(rollout) => self.start_rollout(rollout),
                RunwayNext::Idle => self.active = ActiveMotion::Idle,
            }
            return true;
        }

        match aircraft.movement_mode {
            MovementMode::Pushback => {
                let Some(plan) = &aircraft.active_pushback else {
                    self.active = ActiveMotion::Idle;
                    return false;
                };
                let needs_rebuild = !matches!(
                    &self.active,
                    ActiveMotion::Pushback(pushback) if pushback.matches_plan(plan)
                );
                if needs_rebuild {
                    let Some(anchor) = catalog.iter().find(|anchor| {
                        anchor
                            .id
                            .as_str()
                            .eq_ignore_ascii_case(plan.anchor_id.as_str())
                    }) else {
                        self.active = ActiveMotion::Idle;
                        return false;
                    };
                    self.active = ActiveMotion::Pushback(Box::new(PushbackMotion::new(
                        aircraft,
                        anchor,
                        plan.clone(),
                    )));
                }
                if let ActiveMotion::Pushback(pushback) = &mut self.active {
                    pushback.step(
                        aircraft,
                        f64::from(plan.facing_deg % 360),
                        plan.with_startup,
                        dt_secs,
                    );
                }
                if aircraft.active_pushback.is_none() {
                    self.active = ActiveMotion::Idle;
                }
                true
            }
            MovementMode::Taxiing => {
                let changed = match &mut self.active {
                    ActiveMotion::Taxi(route) => {
                        let changed = route.step(aircraft, others, dt_secs);
                        if aircraft.movement_mode == MovementMode::Holding {
                            route.stop_requested = false;
                        }
                        changed
                    }
                    ActiveMotion::Idle
                    | ActiveMotion::Pushback(_)
                    | ActiveMotion::FlightPath(_)
                    | ActiveMotion::Airborne(_)
                    | ActiveMotion::Takeoff(_)
                    | ActiveMotion::Approach(_)
                    | ActiveMotion::Rollout(_)
                    | ActiveMotion::TrafficPattern(_)
                    | ActiveMotion::DirectTo(_) => false,
                };
                if aircraft.movement_mode == MovementMode::Holding
                    && aircraft.active_ground_route.is_empty()
                {
                    self.active = ActiveMotion::Idle;
                }
                changed
            }
            _ => false,
        }
    }
}

/// Advance all active aircraft motions in `rec` by `dt_secs`, reusing caller-provided buffers
/// across 1 Hz ticks to avoid per-tick heap allocations.
pub fn step_session_into(
    rec: &mut SessionRecord,
    dt_secs: f64,
    snapshots: &mut Vec<TrafficSnapshot>,
    emits: &mut Vec<PendingSimEmit>,
) {
    let mut logs = PendingSimLogs::default();
    step_session_into_with_logs(rec, dt_secs, snapshots, emits, &mut logs);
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
            motions,
            aircraft,
            revision,
            ..
        } = rec;
        let airport = runway::airport_reference(anchors);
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

            if runway::departure_left_tower_view(&ac.physical, airport) {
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
                    result: RESULT_REMOVED,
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
                    result: RESULT_STATE_UPDATED,
                });
            }
        }

        if left_tower_view {
            aircraft.retain(|ac| !runway::departure_left_tower_view(&ac.physical, airport));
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

#[derive(Debug, Clone, Copy)]
struct LocalPlane {
    lat_deg: f64,
    lon_deg: f64,
    east_scale: f64,
}

impl LocalPlane {
    fn at(lat_deg: f64, lon_deg: f64) -> Self {
        Self::with_scale_at_latitude(lat_deg, lon_deg, lat_deg)
    }

    fn with_scale_at_latitude(lat_deg: f64, lon_deg: f64, scale_lat_deg: f64) -> Self {
        Self {
            lat_deg,
            lon_deg,
            east_scale: (METRES_PER_DEGREE * scale_lat_deg.to_radians().cos()).max(f64::EPSILON),
        }
    }

    fn project(self, lat_deg: f64, lon_deg: f64) -> [f64; 2] {
        let lon_delta = wrap_longitude(lon_deg - self.lon_deg);
        [
            lon_delta * self.east_scale,
            (lat_deg - self.lat_deg) * METRES_PER_DEGREE,
        ]
    }

    fn unproject(self, [east, north]: [f64; 2]) -> (f64, f64) {
        (
            self.lat_deg + north / METRES_PER_DEGREE,
            wrap_longitude(self.lon_deg + east / self.east_scale),
        )
    }

    fn locate(self, position: [f64; 2], aircraft: &mut PhysicalAircraftState) {
        (aircraft.lat_deg, aircraft.lon_deg) = self.unproject(position);
    }
}

fn wrap_longitude(degrees: f64) -> f64 {
    if (-180.0..=180.0).contains(&degrees) {
        degrees
    } else {
        (degrees + 180.0).rem_euclid(360.0) - 180.0
    }
}

fn normalize_heading_f32(degrees: f64) -> f32 {
    if !degrees.is_finite() {
        return 0.0;
    }
    (degrees.rem_euclid(360.0) as f32).rem_euclid(360.0)
}

fn sanitize_speed(speed_kt: f32) -> f64 {
    let speed = f64::from(speed_kt);
    if speed.is_finite() {
        speed.max(0.0)
    } else {
        0.0
    }
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[derive(Debug)]
struct RouteSample {
    point: [f64; 2],
    distance_m: f64,
    incoming_speed_kt: f64,
}

#[derive(Debug)]
struct Trajectory {
    samples: Vec<RouteSample>,
    progress_m: f64,
}

impl Trajectory {
    fn new(capacity: usize) -> Self {
        Self {
            samples: Vec::with_capacity(capacity),
            progress_m: 0.0,
        }
    }

    fn append_sample(&mut self, point: [f64; 2], incoming_speed_kt: f64) -> f64 {
        let distance_m = if let Some(previous) = self.samples.last() {
            let length = distance(previous.point, point);
            let next_distance = previous.distance_m + length;
            if !next_distance.is_finite() || next_distance <= previous.distance_m {
                return previous.distance_m;
            }
            next_distance
        } else {
            0.0
        };
        self.samples.push(RouteSample {
            point,
            distance_m,
            incoming_speed_kt,
        });
        distance_m
    }

    fn length(&self) -> f64 {
        self.samples.last().map_or(0.0, |sample| sample.distance_m)
    }

    fn sample_end(&self) -> usize {
        self.samples
            .partition_point(|sample| sample.distance_m <= self.progress_m)
            .min(self.samples.len().saturating_sub(1))
    }

    fn locate(&self, plane: LocalPlane, aircraft: &mut PhysicalAircraftState, reverse: bool) {
        let end = self.sample_end();
        if end == 0 {
            return;
        }
        let before = &self.samples[end - 1];
        let after = &self.samples[end];
        let fraction =
            (self.progress_m - before.distance_m) / (after.distance_m - before.distance_m);
        let tangent = [
            after.point[0] - before.point[0],
            after.point[1] - before.point[1],
        ];
        plane.locate(
            [
                before.point[0] + tangent[0] * fraction,
                before.point[1] + tangent[1] * fraction,
            ],
            aircraft,
        );
        let heading = tangent[0].atan2(tangent[1]).to_degrees();
        aircraft.heading_deg = normalize_heading_f32(heading + if reverse { 180.0 } else { 0.0 });
    }
}

#[derive(Debug)]
struct FlightLeg {
    plane: LocalPlane,
    delta: [f64; 2],
    end_lat_lon: [f64; 2],
    distance_m: f64,
    target_altitude: TargetAltitude,
    heading_deg: f32,
    start_alt_ft: f32,
    target_speed_kt: f32,
}

#[derive(Debug)]
struct FlightPathMotion {
    legs: Vec<FlightLeg>,
    current_leg: usize,
    progress_m: f64,
}

impl FlightPathMotion {
    fn new(aircraft: &PhysicalAircraftState, path: &FlightPath) -> Self {
        let mut legs = Vec::with_capacity(path.points.len());
        let [mut lat_deg, mut lon_deg] = [aircraft.lat_deg, aircraft.lon_deg];
        let mut start_alt_ft = if aircraft.altitude_ft.is_finite() {
            aircraft.altitude_ft
        } else {
            0.0
        };

        for point in &path.points {
            // A leg-local origin wraps each longitude delta independently of earlier legs.
            let scale_lat_deg = f64::midpoint(lat_deg, point.lat_deg);
            let plane = LocalPlane::with_scale_at_latitude(lat_deg, lon_deg, scale_lat_deg);
            let delta @ [east, north] = plane.project(point.lat_deg, point.lon_deg);
            let distance_m = east.hypot(north);
            legs.push(FlightLeg {
                plane,
                delta,
                end_lat_lon: [point.lat_deg, point.lon_deg],
                distance_m,
                target_altitude: point.target_altitude,
                heading_deg: normalize_heading_f32(east.atan2(north).to_degrees()),
                start_alt_ft,
                target_speed_kt: sanitize_speed(point.target_speed_kt) as f32,
            });
            [lat_deg, lon_deg] = [point.lat_deg, point.lon_deg];
            start_alt_ft = match point.target_altitude {
                TargetAltitude::Gnd => 0.0,
                TargetAltitude::MslFt { value_ft } => value_ft as f32,
            };
        }

        Self {
            legs,
            current_leg: 0,
            progress_m: 0.0,
        }
    }

    /// Advance the flight path by `dt_secs` and return `true` when all legs have completed.
    fn step(&mut self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> bool {
        let mut remaining_dt = dt_secs;
        while self.current_leg < self.legs.len() && remaining_dt > 0.0 {
            let leg = &self.legs[self.current_leg];
            let speed_kt = f64::from(leg.target_speed_kt).max(MIN_FLIGHT_PATH_SPEED_KT);
            let speed_mps = speed_kt * METRES_PER_SECOND_PER_KNOT;
            let remaining_m = leg.distance_m - self.progress_m;
            let step_m = speed_mps * remaining_dt;
            if leg.distance_m > ARRIVAL_TOLERANCE_M {
                aircraft.heading_deg = leg.heading_deg;
            }

            if step_m + ARRIVAL_TOLERANCE_M >= remaining_m {
                remaining_dt = (remaining_dt - remaining_m / speed_mps).max(0.0);
                [aircraft.lat_deg, aircraft.lon_deg] = leg.end_lat_lon;
                apply_leg_kinematics(aircraft, leg, 1.0);
                self.current_leg += 1;
                self.progress_m = 0.0;
            } else {
                self.progress_m += step_m;
                let fraction = self.progress_m / leg.distance_m;
                leg.plane
                    .locate(leg.delta.map(|delta| delta * fraction), aircraft);
                apply_leg_kinematics(aircraft, leg, fraction);
                break;
            }
        }

        self.current_leg >= self.legs.len()
    }
}

fn apply_leg_kinematics(aircraft: &mut PhysicalAircraftState, leg: &FlightLeg, fraction: f64) {
    aircraft.ground_speed_kt = leg.target_speed_kt;
    match leg.target_altitude {
        TargetAltitude::Gnd => {
            aircraft.altitude_ft = 0.0;
            aircraft.air_speed_kt = None;
        }
        TargetAltitude::MslFt { value_ft } => {
            aircraft.movement_mode = MovementMode::Airborne;
            aircraft.altitude_ft =
                (value_ft as f32 - leg.start_alt_ft).mul_add(fraction as f32, leg.start_alt_ft);
            aircraft.air_speed_kt = Some(leg.target_speed_kt);
        }
    }
}

#[derive(Debug)]
struct RouteAnchor {
    point: [f64; 2],
    distance_m: f64,
    leg_speed_kt: u8,
}

#[derive(Debug)]
struct TaxiRoute {
    plane: LocalPlane,
    trajectory: Trajectory,
    anchors: Vec<RouteAnchor>,
    next_anchor: usize,
    final_lat_lon: [f64; 2],
    stop_requested: bool,
}

impl TaxiRoute {
    fn new(
        aircraft: &PhysicalAircraftState,
        route: &[&GroundAnchor],
        catalog: &[GroundAnchor],
    ) -> Self {
        let plane = LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg);
        let mut from = [0.0; 2];
        let mut previous_class = catalog
            .iter()
            .find(|anchor| {
                distance([0.0; 2], plane.project(anchor.lat_deg, anchor.lon_deg))
                    <= ARRIVAL_TOLERANCE_M
            })
            .map_or(AnchorSpeedClass::Standard, |anchor| anchor.speed_class);

        let mut result = Self {
            plane,
            trajectory: Trajectory::new(route.len() + 1),
            anchors: Vec::with_capacity(route.len()),
            next_anchor: 0,
            final_lat_lon: [aircraft.lat_deg, aircraft.lon_deg],
            stop_requested: false,
        };
        result.trajectory.append_sample(from, 0.0);

        let mut arc = Vec::new();
        for (index, anchor) in route.iter().enumerate() {
            let point = plane.project(anchor.lat_deg, anchor.lon_deg);
            let incoming_speed = leg_speed(previous_class, anchor.speed_class);
            let anchor_distance = if let Some(next) = route.get(index + 1) {
                arc.clear();
                let to = plane.project(next.lat_deg, next.lon_deg);
                let tight = append_bounded_corner_fillet(from, point, to, &mut arc);
                let outgoing_speed = leg_speed(anchor.speed_class, next.speed_class);
                let middle = arc.len() / 2;
                let mut anchor_distance = result.trajectory.length();
                for (sample, &point) in arc.iter().enumerate() {
                    let speed = if tight && sample != 0 {
                        TURN_SPEED_KT
                    } else if sample <= middle {
                        incoming_speed
                    } else {
                        outgoing_speed
                    };
                    let length = result.trajectory.append_sample(point, speed);
                    if sample == middle {
                        anchor_distance = length;
                    }
                }
                anchor_distance
            } else {
                result.final_lat_lon = [anchor.lat_deg, anchor.lon_deg];
                result.trajectory.append_sample(point, incoming_speed)
            };
            result.anchors.push(RouteAnchor {
                point,
                distance_m: anchor_distance,
                leg_speed_kt: leg_speed_kt_u8(previous_class, anchor.speed_class),
            });
            from = point;
            previous_class = anchor.speed_class;
        }
        result
    }

    fn current_leg_speed_kt(&self) -> Option<u8> {
        self.anchors
            .get(self.next_anchor)
            .map(|anchor| anchor.leg_speed_kt)
    }

    fn first_occupied(
        &self,
        others: impl Iterator<Item = TrafficSnapshot> + Clone,
        lookahead_m: f64,
    ) -> Option<usize> {
        // Closely spaced anchors can become next within one braking distance.
        self.anchors[self.next_anchor..]
            .iter()
            .take_while(|anchor| {
                anchor.distance_m - self.trajectory.progress_m <= lookahead_m + ARRIVAL_TOLERANCE_M
            })
            .position(|anchor| occupied(self.plane, anchor.point, others.clone()))
            .map(|offset| self.next_anchor + offset)
    }

    fn speed_limit(&self, current: f64, stop_at: f64, dt_secs: f64) -> f64 {
        let sample_end = self.trajectory.sample_end();
        let mut limit = self.trajectory.samples[sample_end]
            .incoming_speed_kt
            .min(braking_limit(
                stop_at - self.trajectory.progress_m,
                0.0,
                current,
                TAXI_BRAKE_KT_PER_SEC,
                dt_secs,
            ));
        for [before, after] in self.trajectory.samples[sample_end..].array_windows::<2>() {
            let distance = before.distance_m - self.trajectory.progress_m;
            let stopping_limit =
                braking_limit(distance, 0.0, current, TAXI_BRAKE_KT_PER_SEC, dt_secs);
            if stopping_limit >= limit {
                break;
            }
            limit = limit.min(braking_limit(
                distance,
                after.incoming_speed_kt,
                current,
                TAXI_BRAKE_KT_PER_SEC,
                dt_secs,
            ));
        }
        limit
    }

    fn step(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        others: impl Iterator<Item = TrafficSnapshot> + Clone,
        dt_secs: f64,
    ) -> bool {
        let stop_requested = self.stop_requested;
        let speed = sanitize_speed(aircraft.ground_speed_kt);
        let accelerating_speed = speed + TAXI_ACCEL_KT_PER_SEC * dt_secs;
        let braking_distance = (accelerating_speed * dt_secs
            + accelerating_speed.powi(2) / (2.0 * TAXI_BRAKE_KT_PER_SEC))
            * METRES_PER_SECOND_PER_KNOT;
        let blocked = if aircraft.active_ground_route.is_empty() {
            None
        } else {
            self.first_occupied(others, OCCUPIED_STANDOFF_M + braking_distance)
        };
        let stop_at = blocked.map_or(self.trajectory.length(), |index| {
            (self.anchors[index].distance_m - OCCUPIED_STANDOFF_M).max(self.trajectory.progress_m)
        });
        let target = if stop_requested {
            0.0
        } else {
            self.speed_limit(speed, stop_at, dt_secs)
        };
        let (next_speed, travel) = advance_speed(
            speed,
            target,
            TAXI_ACCEL_KT_PER_SEC,
            TAXI_BRAKE_KT_PER_SEC,
            dt_secs,
        );

        let previous_progress = self.trajectory.progress_m;
        self.trajectory.progress_m = (previous_progress + travel).min(stop_at);
        if next_speed == 0.0 && stop_at - self.trajectory.progress_m <= ARRIVAL_TOLERANCE_M {
            self.trajectory.progress_m = stop_at;
        }
        if self.trajectory.progress_m > previous_progress {
            self.trajectory.locate(self.plane, aircraft, false);
        }
        let arrived = blocked.is_none() && self.trajectory.progress_m >= self.trajectory.length();
        let stopped_for_blocker = blocked.is_some() && self.trajectory.progress_m >= stop_at;
        let stopped_at_limit = arrived || stopped_for_blocker;
        // TODO(#53): Model realistic braking overshoot instead of stopping immediately when
        // a live route edit or sudden occupancy leaves less than one braking distance.
        let next_speed = if stopped_at_limit { 0.0 } else { next_speed };
        aircraft.ground_speed_kt = next_speed as f32;

        if !aircraft.active_ground_route.is_empty() {
            let advances = self.anchors[self.next_anchor..]
                .iter()
                .take(blocked.unwrap_or(self.anchors.len()) - self.next_anchor)
                .take_while(|anchor| anchor.distance_m <= self.trajectory.progress_m)
                .count();
            let drained = advances.min(aircraft.active_ground_route.len());
            aircraft.active_ground_route.drain(..drained);
            self.next_anchor += advances;
        }
        aircraft.active_ground_leg_speed_kt = if aircraft.active_ground_route.is_empty() {
            None
        } else {
            self.current_leg_speed_kt()
        };
        if next_speed == 0.0 && (stop_requested || stopped_at_limit) {
            aircraft.movement_mode = MovementMode::Holding;
            aircraft.auto_stopped_for_occupancy = stopped_for_blocker;
            if arrived {
                [aircraft.lat_deg, aircraft.lon_deg] = self.final_lat_lon;
            }
        }
        true
    }
}

const fn leg_speed_kt_u8(from: AnchorSpeedClass, to: AnchorSpeedClass) -> u8 {
    if matches!((from, to), (AnchorSpeedClass::Main, AnchorSpeedClass::Main)) {
        30
    } else {
        15
    }
}

fn leg_speed(from: AnchorSpeedClass, to: AnchorSpeedClass) -> f64 {
    f64::from(leg_speed_kt_u8(from, to))
}

fn occupied(
    plane: LocalPlane,
    anchor: [f64; 2],
    mut others: impl Iterator<Item = TrafficSnapshot>,
) -> bool {
    others.any(|other| {
        other.movement_mode != MovementMode::Airborne
            && other.ground_speed_kt <= OCCUPIED_SPEED_KT
            && distance(anchor, plane.project(other.lat_deg, other.lon_deg)) <= OCCUPIED_RADIUS_M
    })
}

#[derive(Debug)]
struct PushbackMotion {
    plan: PushbackPlan,
    plane: LocalPlane,
    trajectory: Trajectory,
    final_lat_lon: [f64; 2],
}

impl PushbackMotion {
    fn new(aircraft: &PhysicalAircraftState, anchor: &GroundAnchor, plan: PushbackPlan) -> Self {
        let plane = LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg);
        let target = plane.project(anchor.lat_deg, anchor.lon_deg);
        let points = pushback_polyline(
            target,
            f64::from(aircraft.heading_deg),
            f64::from(plan.facing_deg % 360),
        );
        let mut trajectory = Trajectory::new(points.len());
        for point in points {
            trajectory.append_sample(point, PUSHBACK_SPEED_KT);
        }
        Self {
            plan,
            plane,
            trajectory,
            final_lat_lon: [anchor.lat_deg, anchor.lon_deg],
        }
    }

    fn matches_plan(&self, plan: &PushbackPlan) -> bool {
        self.plan
            .anchor_id
            .as_str()
            .eq_ignore_ascii_case(plan.anchor_id.as_str())
            && self.plan.facing_deg == plan.facing_deg
    }

    fn step(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        facing: f64,
        with_startup: bool,
        dt_secs: f64,
    ) {
        let remaining = self.trajectory.length() - self.trajectory.progress_m;
        let current = sanitize_speed(aircraft.ground_speed_kt).min(MAX_TOW_SPEED_KT);
        let target = PUSHBACK_SPEED_KT.min(braking_limit(
            remaining,
            0.0,
            current,
            PUSHBACK_ACCEL_KT_PER_SEC,
            dt_secs,
        ));
        let (speed, travel) = advance_speed(
            current,
            target,
            PUSHBACK_ACCEL_KT_PER_SEC,
            PUSHBACK_ACCEL_KT_PER_SEC,
            dt_secs,
        );
        aircraft.ground_speed_kt = speed as f32;

        if remaining > 0.0 && travel > 0.0 {
            self.trajectory.progress_m += travel.min(remaining);
            self.trajectory.locate(self.plane, aircraft, true);
        }
        if remaining - travel > ARRIVAL_TOLERANCE_M || speed > 0.0 {
            return;
        }

        // A plan targeting the current position only needs to finish aligning the aircraft.
        let turn = wrap_longitude(facing - f64::from(aircraft.heading_deg));
        let turn_step = PUSHBACK_TURN_DEG_PER_SEC * dt_secs;
        if self.trajectory.length() == 0.0 && turn.abs() > turn_step {
            aircraft.heading_deg = normalize_heading_f32(
                f64::from(aircraft.heading_deg) + turn.clamp(-turn_step, turn_step),
            );
            return;
        }
        [aircraft.lat_deg, aircraft.lon_deg] = self.final_lat_lon;
        aircraft.heading_deg = normalize_heading_f32(facing);
        aircraft.movement_mode = MovementMode::Holding;
        if with_startup {
            aircraft.ground_state = GroundState::Startup;
        }
        aircraft.active_pushback = None;
    }
}

fn pushback_polyline(target: [f64; 2], heading: f64, facing: f64) -> Vec<[f64; 2]> {
    let start = [0.0; 2];
    let direct_m = distance(start, target);
    if direct_m <= ARRIVAL_TOLERANCE_M {
        return vec![start];
    }

    let (east, north) = heading.to_radians().sin_cos();
    let out = [-east, -north];
    let (east, north) = facing.to_radians().sin_cos();
    let into = [-east, -north];
    let cross = |a: [f64; 2], b: [f64; 2]| a[0] * b[1] - a[1] * b[0];
    let dot = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];

    if cross(out, target).abs() <= ARRIVAL_TOLERANCE_M
        && cross(into, target).abs() <= ARRIVAL_TOLERANCE_M
        && dot(out, target) > 0.0
        && dot(into, target) > 0.0
    {
        return vec![start, target];
    }

    // Intersect the reverse ray from the stand with the required approach to the target.
    let determinant = cross(out, into);
    if determinant.abs() > 1e-6 {
        let first_leg = cross(target, into) / determinant;
        let last_leg = cross(out, target) / determinant;
        if first_leg > ARRIVAL_TOLERANCE_M
            && last_leg > ARRIVAL_TOLERANCE_M
            && first_leg + last_leg <= 2.0 * direct_m
        {
            let corner = out.map(|axis| axis * first_leg);
            return bounded_corner_fillet_polyline(&[start, corner, target]);
        }
    }

    curved_pushback_polyline(target, out, into)
}

fn curved_pushback_polyline(target: [f64; 2], out: [f64; 2], into: [f64; 2]) -> Vec<[f64; 2]> {
    use std::f64::consts::TAU;

    let radius = PUSHBACK_TURN_RADIUS_M;
    let initial = out[1].atan2(out[0]);
    let final_bearing = into[1].atan2(into[0]);
    let sweep = |from: f64, to: f64, sign: f64| {
        let turn = (sign * (to - from)).rem_euclid(TAU);
        if TAU - turn < 1e-9 {
            0.0
        } else {
            turn
        }
    };

    // Join the departure and arrival turns with a common tangent. Choose the shortest
    // valid pair of left/right turns so the aircraft leaves and arrives tail-first.
    let best = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
        .into_iter()
        .filter_map(|(first, last)| {
            let start_center = [-first * radius * out[1], first * radius * out[0]];
            let end_center = [
                target[0] - last * radius * into[1],
                target[1] + last * radius * into[0],
            ];
            let dx = end_center[0] - start_center[0];
            let dy = end_center[1] - start_center[1];
            let separation = dx.hypot(dy);
            let offset = (last - first) * radius;
            if separation < offset.abs() {
                return None;
            }
            let tangent = if separation <= ARRIVAL_TOLERANCE_M {
                initial
            } else {
                dy.atan2(dx) - (offset / separation).clamp(-1.0, 1.0).asin()
            };
            let start_sweep = sweep(initial, tangent, first);
            let end_sweep = sweep(tangent, final_bearing, last);
            let length =
                radius * (start_sweep + end_sweep) + (separation.powi(2) - offset.powi(2)).sqrt();
            Some((
                length,
                [
                    (start_center, initial, first, start_sweep),
                    (end_center, tangent, last, end_sweep),
                ],
            ))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));

    let mut points = vec![[0.0; 2]];
    if let Some((_, arcs)) = best {
        for (center, bearing, sign, arc_sweep) in arcs {
            let turn = sign * arc_sweep;
            let samples = (arc_sweep / 2_f64.to_radians()).ceil().max(1.0) as u32;
            let offset = radius * sign;
            for step in 0..=samples {
                let (sin, cos) = (bearing + turn * f64::from(step) / f64::from(samples)).sin_cos();
                points.push([center[0] + offset * sin, center[1] - offset * cos]);
            }
        }
    }
    if let Some(last) = points
        .last_mut()
        .filter(|point| distance(**point, target) <= ARRIVAL_TOLERANCE_M)
    {
        *last = target;
    } else {
        points.push(target);
    }
    points
}

// Solve for the end-of-tick speed such that this tick's travel plus the
// remaining braking distance fits before the stop or lower speed limit.
// Once a speed limit is reached, its braking envelope levels out at that speed.
fn braking_limit(distance_m: f64, limit: f64, speed: f64, decel: f64, dt_secs: f64) -> f64 {
    let distance = distance_m / METRES_PER_SECOND_PER_KNOT;
    let half_step = 0.5 * decel * dt_secs;
    ((half_step.powi(2) + limit.powi(2) + 2.0 * decel * (distance - speed * dt_secs * 0.5))
        .max(0.0)
        .sqrt()
        - half_step)
        .max(limit)
}

fn advance_speed(speed: f64, target: f64, accel: f64, decel: f64, dt_secs: f64) -> (f64, f64) {
    if !speed.is_finite() || !target.is_finite() {
        return (0.0, 0.0);
    }
    let speed = speed.max(0.0);
    let target = target.max(0.0);
    let next = target.clamp((speed - decel * dt_secs).max(0.0), speed + accel * dt_secs);
    let travel = 0.5 * (speed + next) * dt_secs * METRES_PER_SECOND_PER_KNOT;
    (next, travel)
}
