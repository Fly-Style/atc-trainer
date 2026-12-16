pub mod airborne;
mod flight_path;
pub(crate) mod ground;
mod kinematics;
pub mod pattern;
pub mod runway;
mod tick;

use atc_shared::aircraft::{
    AirborneTargets, AircraftState, FlightPath, LandingOption, MovementMode, PhysicalAircraftState,
    RunwayClearance,
};
use atc_shared::ground::{GroundAnchor, GroundState, PushbackPlan};
use atc_shared::performance::AircraftPerformance;

pub use airborne::{step_airborne, AirborneMotion, AirborneTarget, TurnDirection};
use flight_path::FlightPathMotion;
use ground::{PushbackMotion, TaxiRoute, OCCUPIED_STANDOFF_M};
pub use ground::TrafficSnapshot;
use kinematics::{
    advance_speed, locate_aircraft, normalize_heading_f32, sanitize_speed, LocalPlane,
};
pub use pattern::{DirectToPoint, TrafficPatternMotion};
use runway::{Approach, Rollout, TakeoffRoll};
pub(crate) use tick::spawn_session_loop;
pub use tick::{
    step_session, step_session_into_with_logs, PendingSimEmit, PendingSimLogs,
    POSITION_TRACK_INTERVAL_SECS, SIM_TICK_SECS,
};

/// Transition returned by each active motion after advancing one simulation tick.
#[derive(Debug)]
pub(crate) enum MotionNext {
    Unchanged,
    Stay,
    Airborne(AirborneMotion),
    Rollout(Rollout),
    Idle,
}

/// Flight-mode startup payload passed to [`begin`] so every mode transition clears all
/// prior mode-owned fields before projecting the new mode's wire state.
pub(crate) enum MotionStart {
    FlightPath(FlightPath),
    Airborne {
        motion: AirborneMotion,
        targets: Option<AirborneTargets>,
        runway_clearance: Option<RunwayClearance>,
    },
    Takeoff {
        runway: String,
        performance: AircraftPerformance,
        course_deg: f64,
        climb_altitude_ft: f64,
    },
    Approach {
        runway: String,
        option: LandingOption,
        approach: Approach,
    },
    Rollout {
        rollout: Rollout,
        runway_clearance: Option<RunwayClearance>,
    },
    TrafficPattern(TrafficPatternMotion),
    DirectTo(DirectToPoint),
}

/// Single owner of flight-mode startup: clears every mode-owned field on `aircraft`,
/// projects the wire state for `start`, and returns the corresponding [`AircraftMotion`].
pub(crate) fn begin(aircraft: &mut AircraftState, start: MotionStart) -> AircraftMotion {
    aircraft.draft_path = None;
    aircraft.active_path = None;
    let p = &mut aircraft.physical;
    p.airborne_targets = None;
    p.traffic_pattern = None;
    p.runway_clearance = None;
    p.active_pushback = None;
    p.active_ground_route.clear();
    p.draft_ground_route.clear();
    p.active_ground_leg_speed_kt = None;
    p.auto_stopped_for_occupancy = false;

    let active = match start {
        MotionStart::FlightPath(mut path) => {
            path.launched = true;
            let motion = FlightPathMotion::new(&aircraft.physical, &path);
            aircraft.active_path = Some(path);
            ActiveMotion::FlightPath(Box::new(motion))
        }
        MotionStart::Airborne {
            motion,
            targets,
            runway_clearance,
        } => {
            aircraft.physical.airborne_targets = targets;
            aircraft.physical.runway_clearance = runway_clearance;
            ActiveMotion::Airborne(Box::new(motion))
        }
        MotionStart::Takeoff {
            runway,
            performance,
            course_deg,
            climb_altitude_ft,
        } => {
            let p = &mut aircraft.physical;
            p.ground_state = GroundState::DepReady;
            p.runway_clearance = Some(RunwayClearance::Takeoff { runway });
            let roll = TakeoffRoll::start(p, performance, course_deg, climb_altitude_ft);
            ActiveMotion::Takeoff(Box::new(roll))
        }
        MotionStart::Approach {
            runway,
            option,
            approach,
        } => {
            aircraft.physical.runway_clearance = Some(RunwayClearance::Landing { runway, option });
            ActiveMotion::Approach(Box::new(approach))
        }
        MotionStart::Rollout {
            rollout,
            runway_clearance,
        } => {
            aircraft.physical.runway_clearance = runway_clearance;
            ActiveMotion::Rollout(Box::new(rollout))
        }
        MotionStart::TrafficPattern(pattern) => {
            pattern.prepare_on_start(&mut aircraft.physical);
            ActiveMotion::TrafficPattern(Box::new(pattern))
        }
        MotionStart::DirectTo(direct) => ActiveMotion::DirectTo(Box::new(direct)),
    };

    AircraftMotion { active }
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

    pub fn direct_to_mut(&mut self) -> Option<&mut DirectToPoint> {
        match &mut self.active {
            ActiveMotion::DirectTo(direct) => Some(direct),
            _ => None,
        }
    }

    #[must_use]
    pub fn direct_to(&self) -> Option<&DirectToPoint> {
        match &self.active {
            ActiveMotion::DirectTo(direct) => Some(direct),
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

    /// Advance the active motion by `dt_secs` and report whether aircraft state changed.
    /// Pass the other aircraft as observed at the start of the tick, excluding this aircraft.
    pub fn step(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        others: impl Iterator<Item = TrafficSnapshot> + Clone,
        dt_secs: f64,
    ) -> bool {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return false;
        }

        let next = match &mut self.active {
            ActiveMotion::Idle => MotionNext::Unchanged,
            ActiveMotion::Taxi(route) => {
                if aircraft.movement_mode == MovementMode::Taxiing {
                    route.step(aircraft, others, dt_secs)
                } else {
                    MotionNext::Unchanged
                }
            }
            ActiveMotion::Pushback(pushback) => pushback.step(aircraft, dt_secs),
            ActiveMotion::FlightPath(flight) => flight.step(aircraft, dt_secs),
            ActiveMotion::Airborne(airborne) => airborne.step(aircraft, dt_secs),
            ActiveMotion::Takeoff(roll) => roll.step(aircraft, dt_secs),
            ActiveMotion::Approach(approach) => approach.step(aircraft, dt_secs),
            ActiveMotion::Rollout(rollout) => rollout.step(aircraft, dt_secs),
            ActiveMotion::TrafficPattern(pattern) => pattern.step(aircraft, dt_secs),
            ActiveMotion::DirectTo(direct) => direct.step(aircraft, dt_secs),
        };

        match next {
            MotionNext::Unchanged => false,
            MotionNext::Stay => true,
            MotionNext::Airborne(motion) => {
                self.active = ActiveMotion::Airborne(Box::new(motion));
                true
            }
            MotionNext::Rollout(rollout) => {
                self.active = ActiveMotion::Rollout(Box::new(rollout));
                true
            }
            MotionNext::Idle => {
                self.active = ActiveMotion::Idle;
                true
            }
        }
    }
}
