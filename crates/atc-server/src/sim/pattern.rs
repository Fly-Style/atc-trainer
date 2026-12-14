//! Runway-referenced VFR traffic pattern 1 Hz simulation state machine.
//!
//! Tracks `UPWIND` → `CROSSWIND` → `DOWNWIND` → `BASE-TO-FINAL`, plus tactical
//! `ExtendUpwind`, `ExtendDownwind`, continuous `OrbitLeft` / `OrbitRight`,
//! `TouchAndGo` touchdown-and-liftoff loops, overhead/VFR-point joins, and VFR-point departures.

use atc_shared::aircraft::{LandingOption, MovementMode, PhysicalAircraftState, RunwayClearance};
use atc_shared::ground::GroundState;
use atc_shared::pattern::{
    PatternDirection, PatternLeg, PatternManeuver, TrafficPatternGeometry, TrafficPatternState,
    VfrReportingPoint, UPWIND_TURN_MIN_HEIGHT_FT,
};
use atc_shared::performance::AircraftPerformance;

use super::airborne::heading_delta_deg;
use super::runway::{Rollout, RunwayNext, TOUCHDOWN_MAX_ALTITUDE_FT};
use super::{
    advance_speed, normalize_heading_f32, sanitize_speed, step_airborne, AirborneMotion,
    AirborneTarget, LocalPlane, TurnDirection,
};

const METRES_PER_SECOND_PER_KNOT: f64 = 1_852.0 / 3_600.0;
const LINEUP_TURN_DEG_PER_SEC: f64 = 15.0;
const ESTABLISHED_CROSS_TRACK_M: f64 = 150.0;
const ESTABLISHED_HEADING_DEG: f64 = 15.0;
const LOW_PASS_MIN_ALTITUDE_FT: f64 = 100.0;
const UNCLEARED_APPROACH_FLOOR_FT: f64 = 200.0;
const TOUCH_AND_GO_DECEL_TICKS: u8 = 3;
const TOUCH_AND_GO_MIN_VR_RATIO: f64 = 0.65;
const WAYPOINT_CAPTURE_MIN_M: f64 = 250.0;
const FINAL_DESCENT_MAX_HEADING_ERROR_DEG: f64 = 120.0;
const CIRCUIT_START: PatternSimPhase = PatternSimPhase::ActiveCircuit {
    on_final: false,
    established: false,
    downwind: DownwindEntry::Pending,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownwindEntry {
    Pending,
    ToJoinPoint,
    AfterJoinPoint,
    Joined,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PatternSimPhase {
    /// Line-up and takeoff roll from `TORA` (or post-stop-and-go) into `UPWIND`.
    TakeoffRoll,
    /// Brief touchdown roll at `TDZ` before re-accelerating back to `V_R` into `UPWIND`.
    TouchAndGoRoll { decel_ticks_remaining: u8 },
    /// Inbound leg to a sector VFR reporting point before entering `target_leg`.
    ViaVfrPoint {
        target_lat_deg: f64,
        target_lon_deg: f64,
        target_alt_ft: f64,
        target_leg: PatternLeg,
    },
    /// Overhead midfield crossing at `1,500 ft` before joining `DOWNWIND` at `1,000 ft`.
    OverheadJoin { crossed_midfield: bool },
    /// Active traffic pattern sequencing (`UPWIND`, `CROSSWIND`, `DOWNWIND`, `BASE-TO-FINAL`).
    ActiveCircuit {
        on_final: bool,
        established: bool,
        downwind: DownwindEntry,
    },
}

/// Active VFR traffic pattern motion for one aircraft on the 1 Hz simulation loop.
#[derive(Debug, Clone, PartialEq)]
pub struct TrafficPatternMotion {
    performance: AircraftPerformance,
    geometry: TrafficPatternGeometry,
    phase: PatternSimPhase,
}

impl TrafficPatternMotion {
    /// Prepare a line-up and takeoff roll into the runway's traffic pattern.
    pub fn start_takeoff(
        aircraft: &mut PhysicalAircraftState,
        performance: AircraftPerformance,
        geometry: TrafficPatternGeometry,
    ) -> Self {
        aircraft.ground_speed_kt = 0.0;
        aircraft.movement_mode = if heading_aligned(aircraft, geometry.course_deg) {
            MovementMode::TakeoffRoll
        } else {
            MovementMode::Lineup
        };
        aircraft.traffic_pattern = Some(TrafficPatternState {
            runway: geometry.runway.clone(),
            direction: geometry.direction,
            leg: PatternLeg::Upwind,
            maneuver: PatternManeuver::Normal,
            joining_via: None,
            overhead_joining: false,
        });
        Self {
            performance,
            geometry,
            phase: PatternSimPhase::TakeoffRoll,
        }
    }

    /// Join the traffic pattern directly onto `leg` while airborne.
    #[must_use]
    pub fn join_direct(
        aircraft: &mut PhysicalAircraftState,
        performance: AircraftPerformance,
        geometry: TrafficPatternGeometry,
        leg: PatternLeg,
    ) -> Self {
        aircraft.runway_clearance = None;
        aircraft.traffic_pattern = Some(TrafficPatternState {
            runway: geometry.runway.clone(),
            direction: geometry.direction,
            leg,
            maneuver: PatternManeuver::Normal,
            joining_via: None,
            overhead_joining: false,
        });
        Self {
            performance,
            geometry,
            phase: CIRCUIT_START,
        }
    }

    /// Join the traffic pattern overhead midfield at `1,500 ft`, descending into `DOWNWIND`.
    #[must_use]
    pub fn join_overhead(
        aircraft: &mut PhysicalAircraftState,
        performance: AircraftPerformance,
        geometry: TrafficPatternGeometry,
    ) -> Self {
        aircraft.runway_clearance = None;
        aircraft.traffic_pattern = Some(TrafficPatternState {
            runway: geometry.runway.clone(),
            direction: geometry.direction,
            leg: PatternLeg::Downwind,
            maneuver: PatternManeuver::Normal,
            joining_via: None,
            overhead_joining: true,
        });
        Self {
            performance,
            geometry,
            phase: PatternSimPhase::OverheadJoin {
                crossed_midfield: false,
            },
        }
    }

    /// Fly via a named sector VFR reporting point, then enter `target_leg`.
    #[must_use]
    pub fn join_via_vfr_point(
        aircraft: &mut PhysicalAircraftState,
        performance: AircraftPerformance,
        geometry: TrafficPatternGeometry,
        point: &VfrReportingPoint,
        target_leg: PatternLeg,
    ) -> Self {
        aircraft.runway_clearance = None;
        aircraft.traffic_pattern = Some(TrafficPatternState {
            runway: geometry.runway.clone(),
            direction: geometry.direction,
            leg: target_leg,
            maneuver: PatternManeuver::Normal,
            joining_via: Some(point.name.clone()),
            overhead_joining: false,
        });
        let pattern_alt_ft = f64::from(geometry.pattern_height_ft);
        Self {
            performance,
            geometry,
            phase: PatternSimPhase::ViaVfrPoint {
                target_lat_deg: point.lat_deg,
                target_lon_deg: point.lon_deg,
                // The point altitude is a ceiling: descend to it, never climb above pattern height.
                target_alt_ft: point
                    .altitude_ft
                    .map_or(pattern_alt_ft, f64::from)
                    .min(f64::from(aircraft.altitude_ft))
                    .max(pattern_alt_ft),
                target_leg,
            },
        }
    }

    #[must_use]
    pub const fn is_takeoff_active(&self) -> bool {
        matches!(self.phase, PatternSimPhase::TakeoffRoll)
    }

    #[must_use]
    pub const fn geometry(&self) -> &TrafficPatternGeometry {
        &self.geometry
    }

    /// Reset an active circuit (e.g. after `TriggerGoAround`) onto `UPWIND` climbing out.
    pub fn restart_upwind(&mut self, aircraft: &mut PhysicalAircraftState) {
        aircraft.runway_clearance = None;
        if let Some(tp) = aircraft.traffic_pattern.as_mut() {
            tp.leg = PatternLeg::Upwind;
            tp.maneuver = PatternManeuver::Normal;
            tp.joining_via = None;
            tp.overhead_joining = false;
        }
        self.phase = CIRCUIT_START;
    }

    /// Reset base-to-final intercept flags when transitioning into `BaseToFinal` (e.g. from `ResumePattern`).
    pub fn reset_final_capture(&mut self) {
        if let PatternSimPhase::ActiveCircuit {
            on_final,
            established,
            ..
        } = &mut self.phase
        {
            *on_final = false;
            *established = false;
        }
    }

    pub(crate) fn step(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
    ) -> RunwayNext {
        match self.phase {
            PatternSimPhase::TakeoffRoll => self.step_takeoff_roll(aircraft, dt_secs),
            PatternSimPhase::TouchAndGoRoll {
                decel_ticks_remaining,
            } => self.step_touch_and_go_roll(aircraft, dt_secs, decel_ticks_remaining),
            PatternSimPhase::ViaVfrPoint {
                target_lat_deg,
                target_lon_deg,
                target_alt_ft,
                target_leg,
            } => self.step_via_vfr_point(
                aircraft,
                dt_secs,
                target_lat_deg,
                target_lon_deg,
                target_alt_ft,
                target_leg,
            ),
            PatternSimPhase::OverheadJoin { crossed_midfield } => {
                self.step_overhead_join(aircraft, dt_secs, crossed_midfield)
            }
            PatternSimPhase::ActiveCircuit {
                on_final,
                established,
                downwind,
            } => self.step_active_circuit(aircraft, dt_secs, on_final, established, downwind),
        }
    }

    fn step_takeoff_roll(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
    ) -> RunwayNext {
        if aircraft.movement_mode == MovementMode::Lineup {
            let delta = heading_delta_deg(
                f64::from(aircraft.heading_deg),
                self.geometry.course_deg,
                TurnDirection::Shortest,
            );
            let turn = LINEUP_TURN_DEG_PER_SEC * dt_secs;
            if delta.abs() <= turn {
                aircraft.heading_deg = normalize_heading_f32(self.geometry.course_deg);
                aircraft.movement_mode = MovementMode::TakeoffRoll;
            } else {
                aircraft.heading_deg =
                    normalize_heading_f32(f64::from(aircraft.heading_deg) + turn.copysign(delta));
            }
            return RunwayNext::Stay;
        }

        let vr = self.performance.vr_kt;
        let (speed, travel_m) = advance_speed(
            sanitize_speed(aircraft.ground_speed_kt),
            vr,
            self.performance.takeoff_accel_kt_per_sec,
            0.0,
            dt_secs,
        );
        move_along(aircraft, self.geometry.course_deg, travel_m);
        aircraft.heading_deg = normalize_heading_f32(self.geometry.course_deg);
        aircraft.ground_speed_kt = speed as f32;
        if speed < vr {
            return RunwayNext::Stay;
        }

        aircraft.ground_state = GroundState::Flight;
        aircraft.movement_mode = MovementMode::Airborne;
        aircraft.air_speed_kt = Some(aircraft.ground_speed_kt);
        aircraft.runway_clearance = None;
        if let Some(tp) = aircraft.traffic_pattern.as_mut() {
            tp.leg = PatternLeg::Upwind;
            tp.maneuver = PatternManeuver::Normal;
        }
        self.phase = CIRCUIT_START;
        RunwayNext::Stay
    }

    fn step_touch_and_go_roll(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
        decel_ticks_remaining: u8,
    ) -> RunwayNext {
        if decel_ticks_remaining > 0 {
            let floor_kt = self.performance.vr_kt * TOUCH_AND_GO_MIN_VR_RATIO;
            let (speed, travel_m) = advance_speed(
                sanitize_speed(aircraft.ground_speed_kt),
                floor_kt,
                0.0,
                self.performance.rollout_decel_kt_per_sec,
                dt_secs,
            );
            move_along(aircraft, self.geometry.course_deg, travel_m);
            aircraft.heading_deg = normalize_heading_f32(self.geometry.course_deg);
            aircraft.ground_speed_kt = speed as f32;
            aircraft.movement_mode = MovementMode::LandingRoll;
            let next_ticks = decel_ticks_remaining - 1;
            if next_ticks == 0 {
                aircraft.movement_mode = MovementMode::TakeoffRoll;
            }
            self.phase = PatternSimPhase::TouchAndGoRoll {
                decel_ticks_remaining: next_ticks,
            };
            return RunwayNext::Stay;
        }

        aircraft.movement_mode = MovementMode::TakeoffRoll;
        let vr = self.performance.vr_kt;
        let (speed, travel_m) = advance_speed(
            sanitize_speed(aircraft.ground_speed_kt),
            vr,
            self.performance.takeoff_accel_kt_per_sec,
            0.0,
            dt_secs,
        );
        move_along(aircraft, self.geometry.course_deg, travel_m);
        aircraft.heading_deg = normalize_heading_f32(self.geometry.course_deg);
        aircraft.ground_speed_kt = speed as f32;
        if speed < vr {
            return RunwayNext::Stay;
        }

        aircraft.ground_state = GroundState::Flight;
        aircraft.movement_mode = MovementMode::Airborne;
        aircraft.air_speed_kt = Some(aircraft.ground_speed_kt);
        aircraft.runway_clearance = None;
        if let Some(tp) = aircraft.traffic_pattern.as_mut() {
            tp.leg = PatternLeg::Upwind;
            tp.maneuver = PatternManeuver::Normal;
            tp.joining_via = None;
            tp.overhead_joining = false;
        }
        self.phase = CIRCUIT_START;
        RunwayNext::Stay
    }

    fn step_via_vfr_point(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
        target_lat_deg: f64,
        target_lon_deg: f64,
        target_alt_ft: f64,
        target_leg: PatternLeg,
    ) -> RunwayNext {
        let Some(maneuver) = aircraft.traffic_pattern.as_ref().map(|tp| tp.maneuver) else {
            return RunwayNext::Idle;
        };
        if maneuver.is_orbit() {
            self.step_orbit(aircraft, maneuver, self.performance.circuit_kt, dt_secs);
            return RunwayNext::Stay;
        }

        let [east, north] = LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg)
            .project(target_lat_deg, target_lon_deg);
        let dist_m = east.hypot(north);
        let capture_m = self
            .turn_radius_m(self.performance.circuit_kt)
            .max(WAYPOINT_CAPTURE_MIN_M);
        if dist_m <= capture_m {
            if let Some(tp) = aircraft.traffic_pattern.as_mut() {
                tp.joining_via = None;
                tp.leg = target_leg;
            }
            self.phase = CIRCUIT_START;
            return self.step_active_circuit(
                aircraft,
                dt_secs,
                false,
                false,
                DownwindEntry::Pending,
            );
        }

        let heading_deg = east.atan2(north).to_degrees().rem_euclid(360.0);
        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt: self.performance.circuit_kt,
                altitude_ft: target_alt_ft,
                heading_deg,
                turn_direction: TurnDirection::Shortest,
            },
            dt_secs,
        );
        RunwayNext::Stay
    }

    fn step_overhead_join(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
        mut crossed_midfield: bool,
    ) -> RunwayNext {
        let Some(maneuver) = aircraft.traffic_pattern.as_ref().map(|tp| tp.maneuver) else {
            return RunwayNext::Idle;
        };
        if maneuver.is_orbit() {
            self.step_orbit(aircraft, maneuver, self.performance.circuit_kt, dt_secs);
            return RunwayNext::Stay;
        }

        let (along_m, side_m) = self.geometry.to_local(aircraft.lat_deg, aircraft.lon_deg);
        let midfield_m = self.geometry.midfield_along_m();
        let turn_r = self.turn_radius_m(self.performance.circuit_kt);
        if !crossed_midfield {
            let dist = (along_m - midfield_m).hypot(side_m);
            if dist <= turn_r.max(300.0) {
                crossed_midfield = true;
            }
        }

        let (aim_along, aim_side, target_alt_ft) = if crossed_midfield {
            if side_m >= 0.75 * self.geometry.downwind_offset_m {
                if let Some(tp) = aircraft.traffic_pattern.as_mut() {
                    tp.overhead_joining = false;
                    tp.leg = PatternLeg::Downwind;
                }
                self.phase = CIRCUIT_START;
                return self.step_active_circuit(
                    aircraft,
                    dt_secs,
                    false,
                    false,
                    DownwindEntry::Pending,
                );
            }
            (
                midfield_m,
                self.geometry.downwind_offset_m,
                f64::from(self.geometry.pattern_height_ft),
            )
        } else {
            (
                midfield_m,
                0.0,
                f64::from(self.geometry.pattern_height_ft) + 500.0,
            )
        };

        let heading_deg = self.heading_to_local(
            aircraft,
            aim_along,
            aim_side,
            self.geometry.downwind_course_deg,
        );
        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt: self.performance.circuit_kt,
                altitude_ft: target_alt_ft,
                heading_deg,
                turn_direction: TurnDirection::Shortest,
            },
            dt_secs,
        );
        self.phase = PatternSimPhase::OverheadJoin { crossed_midfield };
        RunwayNext::Stay
    }

    fn step_active_circuit(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
        mut on_final: bool,
        mut established: bool,
        downwind: DownwindEntry,
    ) -> RunwayNext {
        let Some((mut leg, maneuver)) = aircraft
            .traffic_pattern
            .as_ref()
            .map(|tp| (tp.leg, tp.maneuver))
        else {
            return RunwayNext::Idle;
        };

        if maneuver.is_orbit() {
            let orbit_speed = if leg == PatternLeg::BaseToFinal {
                self.performance.approach_kt
            } else {
                self.performance.circuit_kt
            };
            self.step_orbit(aircraft, maneuver, orbit_speed, dt_secs);
            return RunwayNext::Stay;
        }

        let (along_m, side_m) = self.geometry.to_local(aircraft.lat_deg, aircraft.lon_deg);
        let circuit_turn_r = self.turn_radius_m(self.performance.circuit_kt);
        let lookahead_m = (1.5 * circuit_turn_r).max(400.0);

        match leg {
            PatternLeg::Upwind => {
                let speed_kt = if aircraft.altitude_ft < UPWIND_TURN_MIN_HEIGHT_FT {
                    self.performance.initial_climb_kt
                } else {
                    self.performance.circuit_kt
                };
                if maneuver == PatternManeuver::Normal
                    && aircraft.altitude_ft >= UPWIND_TURN_MIN_HEIGHT_FT
                    && along_m
                        >= self
                            .geometry
                            .departure_end_along_m
                            .max(self.geometry.upwind_turn_along_m - circuit_turn_r)
                {
                    leg = PatternLeg::Crosswind;
                    set_leg(aircraft, leg);
                    return self.step_crosswind(aircraft, dt_secs);
                }
                let heading_deg = if maneuver == PatternManeuver::ExtendedUpwind {
                    self.geometry.course_deg
                } else {
                    self.heading_to_local(
                        aircraft,
                        along_m + lookahead_m,
                        0.0,
                        self.geometry.course_deg,
                    )
                };
                step_airborne(
                    aircraft,
                    self.performance,
                    AirborneTarget {
                        speed_kt,
                        altitude_ft: f64::from(self.geometry.pattern_height_ft),
                        heading_deg,
                        turn_direction: TurnDirection::Shortest,
                    },
                    dt_secs,
                );
                RunwayNext::Stay
            }
            PatternLeg::Crosswind => {
                if side_m >= self.geometry.downwind_offset_m - circuit_turn_r {
                    leg = PatternLeg::Downwind;
                    set_leg(aircraft, leg);
                    return self.step_downwind(aircraft, maneuver, along_m, lookahead_m, dt_secs);
                }
                self.step_crosswind(aircraft, dt_secs)
            }
            PatternLeg::Downwind => {
                let downwind =
                    self.next_downwind_entry(downwind, aircraft, along_m, side_m, circuit_turn_r);
                self.phase = PatternSimPhase::ActiveCircuit {
                    on_final,
                    established,
                    downwind,
                };
                if downwind == DownwindEntry::ToJoinPoint {
                    return self.step_to_downwind_join_point(aircraft, dt_secs);
                }
                if maneuver == PatternManeuver::Normal
                    && downwind == DownwindEntry::Joined
                    && side_m >= 0.6 * self.geometry.downwind_offset_m
                    && along_m <= self.geometry.base_turn_along_m + circuit_turn_r
                {
                    leg = PatternLeg::BaseToFinal;
                    set_leg(aircraft, leg);
                    on_final = false;
                    established = false;
                    return self.step_base_to_final(aircraft, dt_secs, on_final, established);
                }
                self.step_downwind(aircraft, maneuver, along_m, lookahead_m, dt_secs)
            }
            PatternLeg::BaseToFinal => {
                self.step_base_to_final(aircraft, dt_secs, on_final, established)
            }
        }
    }

    fn next_downwind_entry(
        &self,
        entry: DownwindEntry,
        aircraft: &PhysicalAircraftState,
        along_m: f64,
        side_m: f64,
        turn_r: f64,
    ) -> DownwindEntry {
        let line_error_m = (side_m - self.geometry.downwind_offset_m).abs();
        let on_line = line_error_m <= turn_r
            && heading_delta_deg(
                f64::from(aircraft.heading_deg),
                self.geometry.downwind_course_deg,
                TurnDirection::Shortest,
            )
            .abs()
                <= ESTABLISHED_HEADING_DEG;
        match entry {
            DownwindEntry::Pending
                if along_m < self.geometry.threshold_along_m || line_error_m > 2.0 * turn_r =>
            {
                DownwindEntry::ToJoinPoint
            }
            DownwindEntry::Pending | DownwindEntry::AfterJoinPoint if on_line => {
                DownwindEntry::Joined
            }
            DownwindEntry::ToJoinPoint
                if {
                    let (join_along_m, join_side_m) = self.downwind_join_point();
                    (along_m - join_along_m).hypot(side_m - join_side_m)
                        <= turn_r.max(WAYPOINT_CAPTURE_MIN_M)
                } =>
            {
                DownwindEntry::AfterJoinPoint
            }
            other => other,
        }
    }

    const fn downwind_join_point(&self) -> (f64, f64) {
        (
            self.geometry.upwind_turn_along_m,
            self.geometry.downwind_offset_m,
        )
    }

    fn step_to_downwind_join_point(
        &self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
    ) -> RunwayNext {
        let (join_along_m, join_side_m) = self.downwind_join_point();
        let heading_deg = self.heading_to_local(
            aircraft,
            join_along_m,
            join_side_m,
            self.geometry.downwind_course_deg,
        );
        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt: self.performance.circuit_kt,
                altitude_ft: f64::from(self.geometry.pattern_height_ft),
                heading_deg,
                turn_direction: TurnDirection::Shortest,
            },
            dt_secs,
        );
        RunwayNext::Stay
    }

    fn step_crosswind(&self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> RunwayNext {
        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt: self.performance.circuit_kt,
                altitude_ft: f64::from(self.geometry.pattern_height_ft),
                heading_deg: self.geometry.crosswind_course_deg,
                turn_direction: TurnDirection::Shortest,
            },
            dt_secs,
        );
        RunwayNext::Stay
    }

    fn step_downwind(
        &self,
        aircraft: &mut PhysicalAircraftState,
        maneuver: PatternManeuver,
        along_m: f64,
        lookahead_m: f64,
        dt_secs: f64,
    ) -> RunwayNext {
        let heading_deg = if maneuver == PatternManeuver::ExtendedDownwind {
            self.geometry.downwind_course_deg
        } else {
            self.heading_to_local(
                aircraft,
                along_m - lookahead_m,
                self.geometry.downwind_offset_m,
                self.geometry.downwind_course_deg,
            )
        };
        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt: self.performance.circuit_kt,
                altitude_ft: f64::from(self.geometry.pattern_height_ft),
                heading_deg,
                turn_direction: TurnDirection::Shortest,
            },
            dt_secs,
        );
        RunwayNext::Stay
    }

    fn step_base_to_final(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
        mut on_final: bool,
        mut established: bool,
    ) -> RunwayNext {
        let (along_m, side_m) = self.geometry.to_local(aircraft.lat_deg, aircraft.lon_deg);
        let app_turn_r = self.turn_radius_m(self.performance.approach_kt);
        let final_lookahead_m = (1.6 * app_turn_r).max(400.0);

        if !on_final && along_m < -300.0 && side_m.abs() <= app_turn_r {
            on_final = true;
        }

        let heading_error = heading_delta_deg(
            f64::from(aircraft.heading_deg),
            self.geometry.course_deg,
            TurnDirection::Shortest,
        )
        .abs();
        established |= on_final
            && along_m < 0.0
            && side_m.abs() <= ESTABLISHED_CROSS_TRACK_M
            && heading_error <= ESTABLISHED_HEADING_DEG;

        // Joined from downwind short of the base corner: fly out to it instead of cutting across.
        let short_of_base = side_m > 0.5 * self.geometry.downwind_offset_m
            && along_m > self.geometry.base_turn_along_m + app_turn_r;

        let heading_deg = if on_final {
            let aim_along = (along_m + final_lookahead_m).min(0.0);
            self.heading_to_local(aircraft, aim_along, 0.0, self.geometry.course_deg)
        } else if short_of_base {
            self.heading_to_local(
                aircraft,
                along_m - final_lookahead_m,
                self.geometry.downwind_offset_m,
                self.geometry.downwind_course_deg,
            )
        } else if along_m >= -300.0 {
            // If joined onto BASE-TO-FINAL ahead of TDZ, steer back toward the final turn fix.
            self.heading_to_local(
                aircraft,
                self.geometry.base_turn_along_m,
                0.0,
                self.geometry.base_course_deg,
            )
        } else {
            let base_along = along_m.min(self.geometry.base_turn_along_m);
            self.heading_to_local(aircraft, base_along, 0.0, self.geometry.base_course_deg)
        };

        let speed_kt = if established {
            self.performance.final_kt
        } else {
            self.performance.approach_kt
        };

        let current_ft = f64::from(aircraft.altitude_ft);
        let pattern_ft = f64::from(self.geometry.pattern_height_ft);
        let inbound = along_m < -300.0 && heading_error <= FINAL_DESCENT_MAX_HEADING_ERROR_DEG;
        let profile_ft = if inbound {
            let remaining_m = side_m.abs() - along_m;
            let nominal_track_m = (self.geometry.downwind_offset_m
                + (-self.geometry.base_turn_along_m).max(1_000.0))
            .max(2_000.0);
            pattern_ft * (remaining_m / nominal_track_m).clamp(0.0, 1.0)
        } else {
            pattern_ft
        }
        .min(current_ft);
        let cleared_floor_ft = if established {
            0.0
        } else {
            UNCLEARED_APPROACH_FLOOR_FT
        };
        let landing_option = match &aircraft.runway_clearance {
            Some(RunwayClearance::Landing { option, .. }) => Some(*option),
            _ => None,
        };
        let target_alt_ft = match landing_option {
            Some(
                LandingOption::FullStop | LandingOption::StopAndGo | LandingOption::TouchAndGo,
            ) => profile_ft.max(cleared_floor_ft),
            Some(LandingOption::LowPass) => {
                profile_ft.max(LOW_PASS_MIN_ALTITUDE_FT.max(cleared_floor_ft))
            }
            None => profile_ft.max(UNCLEARED_APPROACH_FLOOR_FT),
        };

        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt,
                altitude_ft: target_alt_ft,
                heading_deg,
                turn_direction: TurnDirection::Shortest,
            },
            dt_secs,
        );

        let (after_along_m, _) = self.geometry.to_local(aircraft.lat_deg, aircraft.lon_deg);
        if !on_final || after_along_m < 0.0 {
            self.phase = PatternSimPhase::ActiveCircuit {
                on_final,
                established,
                downwind: DownwindEntry::Pending,
            };
            return RunwayNext::Stay;
        }

        let can_touch_down = established && aircraft.altitude_ft <= TOUCHDOWN_MAX_ALTITUDE_FT;
        match landing_option {
            Some(LandingOption::FullStop) if can_touch_down => {
                touch_down(aircraft, self.geometry.course_deg, GroundState::Arrived);
                aircraft.traffic_pattern = None;
                RunwayNext::Rollout(Rollout::new(
                    self.performance,
                    self.geometry.course_deg,
                    GroundState::Arrived,
                    false,
                ))
            }
            Some(LandingOption::StopAndGo) if can_touch_down => {
                touch_down(aircraft, self.geometry.course_deg, GroundState::DepReady);
                aircraft.traffic_pattern = None;
                RunwayNext::Rollout(Rollout::new(
                    self.performance,
                    self.geometry.course_deg,
                    GroundState::DepReady,
                    true,
                ))
            }
            Some(LandingOption::TouchAndGo) if can_touch_down => {
                touch_down(aircraft, self.geometry.course_deg, GroundState::DepReady);
                if let Some(tp) = aircraft.traffic_pattern.as_mut() {
                    tp.leg = PatternLeg::Upwind;
                    tp.maneuver = PatternManeuver::Normal;
                }
                self.phase = PatternSimPhase::TouchAndGoRoll {
                    decel_ticks_remaining: TOUCH_AND_GO_DECEL_TICKS,
                };
                RunwayNext::Stay
            }
            // Low pass, un-cleared arrival at TDZ, or unstable/too-high approach: go around into UPWIND.
            _ => {
                self.restart_upwind(aircraft);
                RunwayNext::Stay
            }
        }
    }

    fn step_orbit(
        &self,
        aircraft: &mut PhysicalAircraftState,
        maneuver: PatternManeuver,
        speed_kt: f64,
        dt_secs: f64,
    ) {
        let current_hdg = f64::from(normalize_heading_f32(f64::from(aircraft.heading_deg)));
        let (offset, turn_direction) = match maneuver {
            PatternManeuver::OrbitLeft => (-90.0, TurnDirection::Left),
            PatternManeuver::OrbitRight => (90.0, TurnDirection::Right),
            _ => return,
        };
        let target_hdg = (current_hdg + offset).rem_euclid(360.0);
        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt,
                altitude_ft: f64::from(self.geometry.pattern_height_ft),
                heading_deg: target_hdg,
                turn_direction,
            },
            dt_secs,
        );
    }

    fn turn_radius_m(&self, speed_kt: f64) -> f64 {
        let speed_mps = speed_kt * METRES_PER_SECOND_PER_KNOT;
        let turn_rad_per_sec = self
            .performance
            .turn_rate_deg_per_sec(speed_kt)
            .to_radians()
            .max(f64::EPSILON);
        speed_mps / turn_rad_per_sec
    }

    fn heading_to_local(
        &self,
        aircraft: &PhysicalAircraftState,
        aim_along_m: f64,
        aim_side_m: f64,
        fallback_deg: f64,
    ) -> f64 {
        let (target_lat, target_lon) = self.geometry.from_local(aim_along_m, aim_side_m);
        let [east, north] =
            LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg).project(target_lat, target_lon);
        if east.hypot(north) > 1.0 {
            east.atan2(north).to_degrees().rem_euclid(360.0)
        } else {
            fallback_deg
        }
    }
}

/// Direct-to-point airborne leg used when departing a traffic pattern toward a VFR reporting point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectToPoint {
    performance: AircraftPerformance,
    target_lat_deg: f64,
    target_lon_deg: f64,
    target_alt_ft: f64,
}

impl DirectToPoint {
    #[must_use]
    pub const fn new(
        performance: AircraftPerformance,
        target_lat_deg: f64,
        target_lon_deg: f64,
        target_alt_ft: f64,
    ) -> Self {
        Self {
            performance,
            target_lat_deg,
            target_lon_deg,
            target_alt_ft,
        }
    }

    pub(crate) fn step(&self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> RunwayNext {
        let [east, north] = LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg)
            .project(self.target_lat_deg, self.target_lon_deg);
        let dist_m = east.hypot(north);
        let heading_deg = if dist_m > 1.0 {
            east.atan2(north).to_degrees().rem_euclid(360.0)
        } else {
            f64::from(aircraft.heading_deg)
        };
        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt: self.performance.cruise_kt,
                altitude_ft: self.target_alt_ft,
                heading_deg,
                turn_direction: TurnDirection::Shortest,
            },
            dt_secs,
        );

        let speed_mps = self.performance.cruise_kt * METRES_PER_SECOND_PER_KNOT;
        let turn_r = speed_mps
            / self
                .performance
                .turn_rate_deg_per_sec(self.performance.cruise_kt)
                .to_radians()
                .max(f64::EPSILON);
        let [after_e, after_n] = LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg)
            .project(self.target_lat_deg, self.target_lon_deg);
        if after_e.hypot(after_n) <= turn_r.max(WAYPOINT_CAPTURE_MIN_M) {
            return RunwayNext::Airborne(AirborneMotion::new(
                self.performance,
                AirborneTarget {
                    speed_kt: self.performance.cruise_kt,
                    altitude_ft: self.target_alt_ft,
                    heading_deg,
                    turn_direction: TurnDirection::Shortest,
                },
            ));
        }
        RunwayNext::Stay
    }
}

fn set_leg(aircraft: &mut PhysicalAircraftState, leg: PatternLeg) {
    if let Some(tp) = aircraft.traffic_pattern.as_mut() {
        tp.leg = leg;
    }
}

fn touch_down(aircraft: &mut PhysicalAircraftState, course_deg: f64, ground_state: GroundState) {
    aircraft.altitude_ft = 0.0;
    aircraft.vertical_speed_fpm = 0.0;
    aircraft.air_speed_kt = None;
    aircraft.heading_deg = normalize_heading_f32(course_deg);
    aircraft.ground_state = ground_state;
    aircraft.movement_mode = MovementMode::LandingRoll;
}

fn heading_aligned(aircraft: &PhysicalAircraftState, course_deg: f64) -> bool {
    heading_delta_deg(
        f64::from(aircraft.heading_deg),
        course_deg,
        TurnDirection::Shortest,
    )
    .abs()
        < 1.0
}

fn move_along(aircraft: &mut PhysicalAircraftState, course_deg: f64, travel_m: f64) {
    let (sin, cos) = course_deg.to_radians().sin_cos();
    LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg)
        .locate([travel_m * sin, travel_m * cos], aircraft);
}

#[must_use]
pub const fn orbit_maneuver(direction: PatternDirection) -> PatternManeuver {
    match direction {
        PatternDirection::Left => PatternManeuver::OrbitLeft,
        PatternDirection::Right => PatternManeuver::OrbitRight,
    }
}
