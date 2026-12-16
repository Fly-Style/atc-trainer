pub mod airborne;
mod flight_path;
mod ground;
mod kinematics;
pub mod pattern;
pub mod runway;
mod tick;

use atc_shared::aircraft::{FlightPath, MovementMode, PhysicalAircraftState};
use atc_shared::ground::{GroundAnchor, PushbackPlan};

pub use airborne::{step_airborne, AirborneMotion, AirborneTarget, TurnDirection};
use flight_path::FlightPathMotion;
use ground::{PushbackMotion, TaxiRoute, OCCUPIED_STANDOFF_M};
pub use ground::TrafficSnapshot;
#[cfg(test)]
use kinematics::{METRES_PER_DEGREE, METRES_PER_SECOND_PER_KNOT};
use kinematics::{advance_speed, normalize_heading_f32, sanitize_speed, LocalPlane};
pub use pattern::{DirectToPoint, TrafficPatternMotion};
use runway::{Approach, Rollout, RunwayNext, TakeoffRoll};
pub(crate) use tick::spawn_session_loop;
pub use tick::{
    step_session, step_session_into_with_logs, PendingSimEmit, PendingSimLogs,
    POSITION_TRACK_INTERVAL_SECS, SIM_TICK_SECS,
};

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

        if let ActiveMotion::Airborne(airborne) = &mut self.active {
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
