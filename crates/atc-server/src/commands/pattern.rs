use std::borrow::Cow;

use atc_shared::aircraft::{aviation_heading, AirborneTargets};
use atc_shared::pattern::{
    PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, TrafficPatternGeometry,
    DEFAULT_PATTERN_HEIGHT_FT,
};
use atc_shared::performance::AircraftPerformance;
use atc_shared::rules;
use atc_shared::VfrReportingPoint;

use crate::error::AppError;
use crate::sessions::SessionRecord;
use crate::sim::pattern::{DirectToPoint, TrafficPatternMotion};
use crate::sim::{AirborneMotion, AirborneTarget, AircraftMotion, MotionStart, TurnDirection};

use super::runway::takeoff_clearance;

pub(super) const fn pattern_direction_word(direction: PatternDirection) -> &'static str {
    match direction {
        PatternDirection::Left => "left",
        PatternDirection::Right => "right",
    }
}

fn bad_request(message: impl Into<String>) -> AppError {
    AppError::BadRequest(message.into())
}

fn find_vfr_point<'a>(
    points: &'a [VfrReportingPoint],
    name: &str,
) -> Result<&'a VfrReportingPoint, AppError> {
    let wanted = name.trim();
    if wanted.is_empty() {
        return Err(bad_request("VFR reporting point name must not be empty"));
    }
    points
        .iter()
        .find(|point| point.name.eq_ignore_ascii_case(wanted))
        .ok_or_else(|| bad_request(format!("Unknown VFR reporting point {wanted}")))
}

fn resolve_geometry(
    rec: &SessionRecord,
    runway: &str,
    direction: Option<PatternDirection>,
) -> Result<TrafficPatternGeometry, AppError> {
    TrafficPatternGeometry::resolve_from_catalog(
        &rec.runways,
        &rec.catalog.traffic_patterns,
        runway,
        direction,
    )
    .ok_or_else(|| {
        bad_request(format!(
            "Runway {runway} requires a TDZ anchor to fly a traffic pattern"
        ))
    })
}

/// Start a line-up and takeoff from `TORA` (or after stop-and-go) directly into the traffic pattern.
pub(super) fn takeoff_into_pattern(
    rec: &mut SessionRecord,
    idx: usize,
    direction: Option<PatternDirection>,
) -> Result<Cow<'static, str>, AppError> {
    if !rec.aircraft[idx].can_fly_traffic_pattern() {
        return Err(rules::Refusal::PatternRequiresLightVfr.into());
    }
    let clearance = takeoff_clearance(rec, idx)?;
    let geometry = resolve_geometry(rec, &clearance.runway, direction)?;
    let resolved_dir = geometry.direction;
    let runway = clearance.runway;
    let motion = TrafficPatternMotion::new_takeoff(clearance.performance, geometry);
    rec.start_motion(idx, MotionStart::TrafficPattern(motion));
    Ok(Cow::Owned(format!(
        "Cleared for takeoff into {} pattern RWY {runway}",
        pattern_direction_word(resolved_dir)
    )))
}

/// Join a runway's VFR traffic pattern while airborne.
pub(super) fn join_traffic_pattern(
    rec: &mut SessionRecord,
    idx: usize,
    runway: &str,
    direction: Option<PatternDirection>,
    join: PatternJoinMode,
) -> Result<Cow<'static, str>, AppError> {
    if !rec.aircraft[idx].can_fly_traffic_pattern() {
        return Err(rules::Refusal::PatternRequiresLightVfr.into());
    }
    let geometry = resolve_geometry(rec, runway, direction)?;
    rules::join_pattern(&rec.aircraft[idx], &join, &geometry)?;
    let resolved_rwy = geometry.runway.clone();
    let resolved_dir = geometry.direction;
    let performance = AircraftPerformance::for_model(rec.aircraft[idx].model());
    let current_alt_ft = rec.aircraft[idx].physical.altitude_ft;

    let motion = match join {
        PatternJoinMode::Direct { leg } => {
            TrafficPatternMotion::join_direct(performance, geometry, leg)
        }
        PatternJoinMode::Overhead => TrafficPatternMotion::join_overhead(performance, geometry),
        PatternJoinMode::ViaVfrPoint {
            point_name,
            target_leg,
        } => {
            let point = find_vfr_point(&rec.catalog.vfr_points, &point_name)?;
            TrafficPatternMotion::join_via_vfr_point(
                performance,
                geometry,
                point,
                current_alt_ft,
                target_leg,
            )
        }
    };
    rec.start_motion(idx, MotionStart::TrafficPattern(motion));
    Ok(Cow::Owned(format!(
        "Instructed to join {} pattern RWY {resolved_rwy}",
        pattern_direction_word(resolved_dir)
    )))
}

/// Continue flying the upwind course while on `UPWIND` in normal sequencing.
pub(super) fn extend_upwind(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<Cow<'static, str>, AppError> {
    extend_leg(rec, idx, PatternLeg::Upwind, "Instructed to extend upwind")
}

/// Continue flying the downwind course while on `DOWNWIND` in normal sequencing.
pub(super) fn extend_downwind(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<Cow<'static, str>, AppError> {
    extend_leg(
        rec,
        idx,
        PatternLeg::Downwind,
        "Instructed to extend downwind",
    )
}

fn extend_leg(
    rec: &mut SessionRecord,
    idx: usize,
    leg: PatternLeg,
    log_text: &'static str,
) -> Result<Cow<'static, str>, AppError> {
    rules::extend_pattern(&rec.aircraft[idx].physical, leg)?;
    let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
    if let Some(pattern) = rec
        .motions
        .get_mut(&aircraft_id)
        .and_then(AircraftMotion::traffic_pattern_mut)
    {
        pattern.extend(&mut rec.aircraft[idx].physical, leg);
    }
    Ok(Cow::Borrowed(log_text))
}

/// Start continuous 360° left or right orbits on any active pattern leg (or while freely airborne).
pub(super) fn orbit_pattern(
    rec: &mut SessionRecord,
    idx: usize,
    direction: PatternDirection,
) -> Result<Cow<'static, str>, AppError> {
    rules::orbit_pattern(&rec.aircraft[idx], direction)?;
    if rec.aircraft[idx].physical.traffic_pattern.is_none() {
        return super::airborne::orbit(rec, idx, direction);
    }
    let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
    if let Some(pattern) = rec
        .motions
        .get_mut(&aircraft_id)
        .and_then(AircraftMotion::traffic_pattern_mut)
    {
        pattern.orbit(&mut rec.aircraft[idx].physical, direction);
    }
    Ok(Cow::Owned(format!(
        "Instructed to make {} orbit",
        pattern_direction_word(direction)
    )))
}

/// Resume normal pattern sequencing from an orbit, extended upwind, or extended downwind.
pub(super) fn resume_pattern(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<Cow<'static, str>, AppError> {
    let next_leg = rules::resume_pattern(&rec.aircraft[idx].physical)?;
    let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
    if let Some(pattern) = rec
        .motions
        .get_mut(&aircraft_id)
        .and_then(AircraftMotion::traffic_pattern_mut)
    {
        pattern.resume(&mut rec.aircraft[idx].physical, next_leg);
    }
    Ok(Cow::Owned(format!(
        "Instructed to resume traffic pattern ({})",
        next_leg.label()
    )))
}

/// Exit the active VFR traffic pattern on a commanded heading or toward a VFR reporting point.
pub(super) fn depart_traffic_pattern(
    rec: &mut SessionRecord,
    idx: usize,
    departure: PatternDeparture,
) -> Result<Cow<'static, str>, AppError> {
    rules::depart_pattern(&rec.aircraft[idx].physical, &departure)?;
    let performance = AircraftPerformance::for_model(rec.aircraft[idx].model());

    let detail = match departure {
        PatternDeparture::Heading { heading_deg } => {
            let normalized = f64::from(heading_deg).rem_euclid(360.0);
            let target_alt = f64::from(rec.aircraft[idx].physical.altitude_ft)
                .max(f64::from(DEFAULT_PATTERN_HEIGHT_FT));
            let heading_u16 = aviation_heading(normalized);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "pattern departure altitude is bounded well within i32"
            )]
            let target_alt_i32 = target_alt.round() as i32;
            let motion = AirborneMotion::new(
                performance,
                AirborneTarget {
                    speed_kt: performance.cruise_kt,
                    altitude_ft: target_alt,
                    heading_deg: normalized,
                    turn_direction: TurnDirection::Shortest,
                },
            );
            rec.start_motion(
                idx,
                MotionStart::Airborne {
                    motion,
                    targets: Some(AirborneTargets {
                        heading_deg: Some(heading_u16),
                        turn_direction: TurnDirection::Shortest,
                        altitude_ft: Some(target_alt_i32),
                        speed_kt: None,
                    }),
                    runway_clearance: None,
                },
            );
            format!("heading {heading_u16:03}")
        }
        PatternDeparture::ViaVfrPoint { point_name } => {
            let point = find_vfr_point(&rec.catalog.vfr_points, &point_name)?;
            let name = point.name.clone();
            let lat_deg = point.lat_deg;
            let lon_deg = point.lon_deg;
            let target_alt = point
                .altitude_ft
                .map_or(f64::from(DEFAULT_PATTERN_HEIGHT_FT), f64::from);
            rec.start_motion(
                idx,
                MotionStart::DirectTo(DirectToPoint::new(
                    performance,
                    lat_deg,
                    lon_deg,
                    target_alt,
                )),
            );
            format!("via {name}")
        }
    };
    Ok(Cow::Owned(format!(
        "Instructed to depart traffic pattern ({detail})"
    )))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use atc_shared::aircraft::{
        FlightRuleType, LandingOption, MovementMode, PhysicalAircraftState, TurnDirection,
        WakeTurbulenceCategory,
    };
    use atc_shared::pattern::{
        PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, PatternManeuver,
        TrafficPatternDefinition, TrafficPatternGeometry, DEFAULT_BASE_EXTENSION_NM,
        DEFAULT_DOWNWIND_OFFSET_NM, DEFAULT_PATTERN_HEIGHT_FT, DEFAULT_UPWIND_EXTENSION_NM,
        UPWIND_TURN_MIN_HEIGHT_FT,
    };
    use atc_shared::performance::C172_PERFORMANCE;
    use atc_shared::protocol::TrainerCommand;
    use atc_shared::role::StudentPositionType;
    use atc_shared::{
        AircraftId, AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState,
        VfrReportingPoint,
    };

    use crate::commands::handle_trainer_command;
    use crate::commands::tests::sample_record;
    use crate::error::AppError;
    use crate::sessions::SessionRecord;
    use atc_shared::geo::distance_m;
    use crate::sim::{step_session, SIM_TICK_SECS};

    const RWY_36L: &str = "36L";
    const TDZ_36L_ID: &str = "RWY-36L-TDZ";
    const TORA_36L: (f64, f64) = (50.321_247_5, 30.879_337_5);
    const TDZ_36L: (f64, f64) = (50.324_584_2, 30.879_592_4);
    const TDZ_18R: (f64, f64) = (50.348_259_5, 30.881_309_3);
    const TORA_18R: (f64, f64) = (50.351_713_9, 30.881_580_6);
    const VFR_BRAVO: (f64, f64) = (50.335, 30.820);
    const VFR_ALPHA: (f64, f64) = (50.390, 30.810);
    const VFR_BRAVO_NAME: &str = "BRAVO";

    fn anchor(
        id: &str,
        (lat_deg, lon_deg): (f64, f64),
        capabilities: &[AnchorCapability],
    ) -> GroundAnchor {
        GroundAnchor {
            id: id.into(),
            lat_deg,
            lon_deg,
            speed_class: AnchorSpeedClass::Main,
            capabilities: capabilities.to_vec(),
        }
    }

    fn ukbb_c172_session(
        position: (f64, f64),
        heading_deg: f32,
        ground_state: GroundState,
        altitude_ft: f32,
    ) -> Arc<Mutex<SessionRecord>> {
        use AnchorCapability::{Taxi, Tdz, Tora};
        let arc = sample_record(StudentPositionType::Twr);
        {
            let mut rec = arc.lock().unwrap();
            rec.set_anchors(vec![
                anchor("RWY-36L-TORA", TORA_36L, &[Taxi, Tora]),
                anchor(TDZ_36L_ID, TDZ_36L, &[Tdz]),
                anchor("RWY-18R-TDZ", TDZ_18R, &[Tdz]),
                anchor("RWY-18R-TORA", TORA_18R, &[Taxi, Tora]),
                anchor("EXIT-W", (50.335, 30.885), &[Taxi]),
            ]);
            rec.catalog.traffic_patterns = vec![
                TrafficPatternDefinition {
                    runway: RWY_36L.into(),
                    direction: PatternDirection::Left,
                    pattern_altitude_ft: DEFAULT_PATTERN_HEIGHT_FT,
                    downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
                    upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
                    base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
                },
                TrafficPatternDefinition {
                    runway: "18R".into(),
                    direction: PatternDirection::Right,
                    pattern_altitude_ft: DEFAULT_PATTERN_HEIGHT_FT,
                    downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
                    upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
                    base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
                },
            ];
            rec.catalog.vfr_points = vec![
                VfrReportingPoint {
                    name: VFR_BRAVO_NAME.into(),
                    lat_deg: VFR_BRAVO.0,
                    lon_deg: VFR_BRAVO.1,
                    altitude_ft: Some(1_000),
                },
                VfrReportingPoint {
                    name: "ALPHA".into(),
                    lat_deg: VFR_ALPHA.0,
                    lon_deg: VFR_ALPHA.1,
                    altitude_ft: Some(1_500),
                },
            ];
            let aircraft = &mut rec.aircraft[0];
            aircraft.aircraft_type = "C172".into();
            aircraft.wake_turbulence = WakeTurbulenceCategory::Light;
            aircraft.flight_plan.flight_rules = FlightRuleType::Vfr;
            aircraft.student.scratchpad = Some("VFR".into());
            let p = &mut aircraft.physical;
            (p.lat_deg, p.lon_deg) = position;
            p.heading_deg = heading_deg;
            p.ground_state = ground_state;
            p.altitude_ft = altitude_ft;
            p.active_pushback = None;
            if ground_state == GroundState::Flight {
                p.movement_mode = MovementMode::Airborne;
                p.ground_speed_kt = C172_PERFORMANCE.circuit_kt as f32;
                p.air_speed_kt = Some(C172_PERFORMANCE.circuit_kt as f32);
            } else {
                p.movement_mode = MovementMode::Holding;
                p.ground_speed_kt = 0.0;
                p.air_speed_kt = None;
            }
        }
        arc
    }

    fn id() -> AircraftId {
        AircraftId::new("ac_t")
    }

    fn send(arc: &Arc<Mutex<SessionRecord>>, command: TrainerCommand) -> Result<(), AppError> {
        handle_trainer_command(arc, "trainer", command)
    }

    fn tick(arc: &Arc<Mutex<SessionRecord>>) {
        let _ = step_session(&mut arc.lock().unwrap(), SIM_TICK_SECS);
    }

    fn physical(arc: &Arc<Mutex<SessionRecord>>) -> PhysicalAircraftState {
        arc.lock().unwrap().aircraft[0].physical.clone()
    }

    fn advance_until_leg(arc: &Arc<Mutex<SessionRecord>>, target: PatternLeg, max_ticks: usize) {
        for _ in 0..max_ticks {
            let p = physical(arc);
            if p.traffic_pattern.as_ref().is_some_and(|tp| {
                tp.leg == target && tp.joining_via.is_none() && !tp.overhead_joining
            }) {
                return;
            }
            tick(arc);
        }
        panic!(
            "aircraft did not reach {target:?}; last state: {:?}",
            physical(arc).traffic_pattern
        );
    }

    #[test]
    fn c172_flies_repeatable_left_and_right_ukbb_circuits_with_landing_gate_and_auto_go_around() {
        for (tora, runway, heading, expected_dir) in [
            (TORA_36L, RWY_36L, 3.0_f32, PatternDirection::Left),
            (TORA_18R, "18R", 183.0_f32, PatternDirection::Right),
        ] {
            let arc = ukbb_c172_session(tora, heading, GroundState::DepReady, 0.0);
            let student = arc.lock().unwrap().aircraft[0].student.clone();
            let geom = {
                let rec = arc.lock().unwrap();
                TrafficPatternGeometry::resolve(
                    &rec.catalog.anchors,
                    &rec.catalog.traffic_patterns,
                    runway,
                    None,
                )
                    .unwrap()
            };
            assert_eq!(geom.direction, expected_dir);

            send(
                &arc,
                TrainerCommand::TakeoffIntoPattern {
                    aircraft_id: id(),
                    direction: None,
                },
            )
            .unwrap();

            // Must stay on UPWIND until BOTH >= 500 ft height and past the departure threshold.
            let mut saw_airborne_upwind = false;
            for _ in 0..250 {
                tick(&arc);
                let p = physical(&arc);
                let tp = p.traffic_pattern.as_ref().unwrap();
                if p.ground_state == GroundState::Flight && tp.leg == PatternLeg::Upwind {
                    saw_airborne_upwind = true;
                    // Landing must be rejected on UPWIND.
                    assert!(matches!(
                        send(
                            &arc,
                            TrainerCommand::Land {
                                aircraft_id: id(),
                                anchor_id: format!("RWY-{runway}-TDZ").into(),
                                option: LandingOption::FullStop,
                            }
                        ),
                        Err(AppError::BadRequest(_))
                    ));
                }
                if tp.leg == PatternLeg::Crosswind {
                    let (along_m, _) = geom.to_local(p.lat_deg, p.lon_deg);
                    assert!(
                        p.altitude_ft >= UPWIND_TURN_MIN_HEIGHT_FT,
                        "{runway}: turned crosswind at {} ft",
                        p.altitude_ft
                    );
                    assert!(
                        along_m >= geom.departure_end_along_m,
                        "{runway}: turned crosswind before departure end ({along_m} < {})",
                        geom.departure_end_along_m
                    );
                    break;
                }
            }
            assert!(saw_airborne_upwind);

            // Landing rejected on CROSSWIND.
            assert!(matches!(
                send(
                    &arc,
                    TrainerCommand::Land {
                        aircraft_id: id(),
                        anchor_id: format!("RWY-{runway}-TDZ").into(),
                        option: LandingOption::TouchAndGo,
                    }
                ),
                Err(AppError::BadRequest(_))
            ));

            advance_until_leg(&arc, PatternLeg::Downwind, 200);
            // Let downwind stabilize and verify west-side track and 1,000 ft pattern height.
            for _ in 0..40 {
                tick(&arc);
            }
            let dw = physical(&arc);
            assert_eq!(
                dw.traffic_pattern.as_ref().unwrap().leg,
                PatternLeg::Downwind
            );
            assert!(
                (dw.altitude_ft - DEFAULT_PATTERN_HEIGHT_FT).abs() < 25.0,
                "{runway}: downwind alt {}",
                dw.altitude_ft
            );
            assert!(
                dw.lon_deg < geom.tdz_lon_deg - 0.015,
                "{runway}: UKBB downwind must lie west of 36L/18R"
            );
            // Landing rejected on DOWNWIND.
            assert!(matches!(
                send(
                    &arc,
                    TrainerCommand::Land {
                        aircraft_id: id(),
                        anchor_id: format!("RWY-{runway}-TDZ").into(),
                        option: LandingOption::FullStop,
                    }
                ),
                Err(AppError::BadRequest(_))
            ));

            // Advance into BASE-TO-FINAL without issuing landing clearance -> auto go-around into UPWIND.
            advance_until_leg(&arc, PatternLeg::BaseToFinal, 250);
            advance_until_leg(&arc, PatternLeg::Upwind, 350);
            let ga = physical(&arc);
            assert_eq!(ga.ground_state, GroundState::Flight);
            assert!(ga.altitude_ft > 0.0, "auto go-around must stay airborne");
            assert_eq!(ga.runway_clearance, None);

            // Repeatable second circuit reaches DOWNWIND again and never mutates student marks.
            advance_until_leg(&arc, PatternLeg::Downwind, 300);
            assert_eq!(arc.lock().unwrap().aircraft.len(), 1);
            assert_eq!(arc.lock().unwrap().aircraft[0].student, student);
        }
    }

    #[test]
    fn touch_and_go_full_stop_low_pass_and_manual_go_around_in_pattern() {
        // 1. Touch-and-go on BASE-TO-FINAL touches down at TDZ, rolls, re-accelerates, and re-enters UPWIND.
        let arc = ukbb_c172_session((50.335, 30.848), 183.0, GroundState::Flight, 1_000.0);
        send(
            &arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        advance_until_leg(&arc, PatternLeg::BaseToFinal, 250);
        // Mismatched runway TDZ is rejected.
        assert!(matches!(
            send(
                &arc,
                TrainerCommand::Land {
                    aircraft_id: id(),
                    anchor_id: "RWY-18R-TDZ".into(),
                    option: LandingOption::TouchAndGo,
                }
            ),
            Err(AppError::BadRequest(_))
        ));
        send(
            &arc,
            TrainerCommand::Land {
                aircraft_id: id(),
                anchor_id: TDZ_36L_ID.into(),
                option: LandingOption::TouchAndGo,
            },
        )
        .unwrap();

        let mut saw_touchdown = false;
        let mut saw_reaccel = false;
        let mut saw_liftoff_upwind = false;
        for _ in 0..350 {
            tick(&arc);
            let p = physical(&arc);
            if p.movement_mode == MovementMode::LandingRoll {
                saw_touchdown = true;
                assert_eq!(p.altitude_ft, 0.0);
                assert!(distance_m(TDZ_36L, (p.lat_deg, p.lon_deg)) < 200.0);
            } else if saw_touchdown && p.movement_mode == MovementMode::TakeoffRoll {
                saw_reaccel = true;
            } else if saw_reaccel && p.ground_state == GroundState::Flight {
                assert_eq!(p.traffic_pattern.as_ref().unwrap().leg, PatternLeg::Upwind);
                assert_eq!(p.runway_clearance, None);
                saw_liftoff_upwind = true;
                break;
            }
        }
        assert!(saw_touchdown && saw_reaccel && saw_liftoff_upwind);

        // 2. Full-stop landing on BASE-TO-FINAL exits pattern and transitions to ground vacate.
        let arc_fs = ukbb_c172_session((50.335, 30.848), 183.0, GroundState::Flight, 1_000.0);
        send(
            &arc_fs,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        advance_until_leg(&arc_fs, PatternLeg::BaseToFinal, 250);
        send(
            &arc_fs,
            TrainerCommand::Land {
                aircraft_id: id(),
                anchor_id: TDZ_36L_ID.into(),
                option: LandingOption::FullStop,
            },
        )
        .unwrap();
        for _ in 0..350 {
            tick(&arc_fs);
            let p = physical(&arc_fs);
            if p.ground_state == GroundState::Arrived && p.movement_mode == MovementMode::Holding {
                break;
            }
        }
        let stopped = physical(&arc_fs);
        assert_eq!(stopped.ground_state, GroundState::Arrived);
        assert_eq!(stopped.movement_mode, MovementMode::Holding);
        assert_eq!(stopped.ground_speed_kt, 0.0);
        assert_eq!(stopped.traffic_pattern, None);
        assert_eq!(stopped.runway_clearance, None);

        // 3. Low pass and manual go-around stay airborne and re-enter UPWIND in the pattern.
        let arc_lp = ukbb_c172_session((50.335, 30.848), 183.0, GroundState::Flight, 1_000.0);
        send(
            &arc_lp,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        advance_until_leg(&arc_lp, PatternLeg::BaseToFinal, 250);
        send(
            &arc_lp,
            TrainerCommand::Land {
                aircraft_id: id(),
                anchor_id: TDZ_36L_ID.into(),
                option: LandingOption::LowPass,
            },
        )
        .unwrap();
        for _ in 0..300 {
            tick(&arc_lp);
            let p = physical(&arc_lp);
            assert!(p.altitude_ft > 0.0, "low pass must not touch down");
            if p.traffic_pattern.as_ref().unwrap().leg == PatternLeg::Upwind {
                break;
            }
        }
        assert_eq!(
            physical(&arc_lp).traffic_pattern.as_ref().unwrap().leg,
            PatternLeg::Upwind
        );

        // Manual go-around on BASE-TO-FINAL immediately re-enters UPWIND.
        advance_until_leg(&arc_lp, PatternLeg::BaseToFinal, 400);
        send(
            &arc_lp,
            TrainerCommand::TriggerGoAround { aircraft_id: id() },
        )
        .unwrap();
        let after_ga = physical(&arc_lp);
        assert_eq!(
            after_ga.traffic_pattern.as_ref().unwrap().leg,
            PatternLeg::Upwind
        );
        assert_eq!(after_ga.runway_clearance, None);
    }

    #[test]
    fn extend_upwind_extend_downwind_and_continuous_orbits_resume_cleanly() {
        let arc = ukbb_c172_session(TORA_36L, 3.0, GroundState::DepReady, 0.0);
        let geom = {
            let rec = arc.lock().unwrap();
            TrafficPatternGeometry::resolve(
                &rec.catalog.anchors,
                &rec.catalog.traffic_patterns,
                RWY_36L,
                None,
            )
                .unwrap()
        };
        send(
            &arc,
            TrainerCommand::TakeoffIntoPattern {
                aircraft_id: id(),
                direction: None,
            },
        )
        .unwrap();
        for _ in 0..30 {
            tick(&arc);
            if physical(&arc).ground_state == GroundState::Flight {
                break;
            }
        }

        // Extend upwind keeps aircraft flying upwind course past departure end.
        send(&arc, TrainerCommand::ExtendUpwind { aircraft_id: id() }).unwrap();
        // Extend downwind is rejected while on UPWIND.
        assert!(matches!(
            send(&arc, TrainerCommand::ExtendDownwind { aircraft_id: id() }),
            Err(AppError::BadRequest(_))
        ));
        for _ in 0..140 {
            tick(&arc);
        }
        let ext_up = physical(&arc);
        assert_eq!(
            ext_up.traffic_pattern.as_ref().unwrap().leg,
            PatternLeg::Upwind
        );
        assert_eq!(
            ext_up.traffic_pattern.as_ref().unwrap().maneuver,
            PatternManeuver::ExtendedUpwind
        );
        assert!(
            geom.to_local(ext_up.lat_deg, ext_up.lon_deg).0 > geom.departure_end_along_m + 1_000.0
        );

        // Resume pattern from extended upwind immediately advances to CROSSWIND -> DOWNWIND.
        send(&arc, TrainerCommand::ResumePattern { aircraft_id: id() }).unwrap();
        assert_eq!(
            physical(&arc).traffic_pattern.as_ref().unwrap().leg,
            PatternLeg::Crosswind
        );
        advance_until_leg(&arc, PatternLeg::Downwind, 200);

        // Continuous left orbit completes more than 360 degrees without stopping and preserves DOWNWIND.
        send(
            &arc,
            TrainerCommand::OrbitPattern {
                aircraft_id: id(),
                direction: PatternDirection::Left,
            },
        )
        .unwrap();
        let mut cumulative_turn_deg = 0.0_f64;
        let mut prev_hdg = f64::from(physical(&arc).heading_deg);
        for _ in 0..140 {
            tick(&arc);
            let now_hdg = f64::from(physical(&arc).heading_deg);
            let step = (prev_hdg - now_hdg).rem_euclid(360.0);
            cumulative_turn_deg += step;
            prev_hdg = now_hdg;
        }
        assert!(
            cumulative_turn_deg > 390.0,
            "continuous left orbit should exceed 360 deg, turned {cumulative_turn_deg}"
        );
        assert_eq!(
            physical(&arc).traffic_pattern.as_ref().unwrap().leg,
            PatternLeg::Downwind
        );

        // Resume from orbit stays on DOWNWIND, then extend downwind flies past normal base turn.
        send(&arc, TrainerCommand::ResumePattern { aircraft_id: id() }).unwrap();
        let resumed_tp = physical(&arc).traffic_pattern.unwrap();
        assert_eq!(resumed_tp.leg, PatternLeg::Downwind);
        assert_eq!(resumed_tp.maneuver, PatternManeuver::Normal);
        send(&arc, TrainerCommand::ExtendDownwind { aircraft_id: id() }).unwrap();
        for _ in 0..250 {
            tick(&arc);
        }
        let ext_dw = physical(&arc);
        assert_eq!(
            ext_dw.traffic_pattern.as_ref().unwrap().leg,
            PatternLeg::Downwind
        );
        assert!(geom.to_local(ext_dw.lat_deg, ext_dw.lon_deg).0 < geom.base_turn_along_m - 1_000.0);

        // Resume from extended downwind turns onto BASE-TO-FINAL.
        send(&arc, TrainerCommand::ResumePattern { aircraft_id: id() }).unwrap();
        assert_eq!(
            physical(&arc).traffic_pattern.as_ref().unwrap().leg,
            PatternLeg::BaseToFinal
        );
        // Right orbit works on BASE-TO-FINAL too and clears landing clearance.
        send(
            &arc,
            TrainerCommand::Land {
                aircraft_id: id(),
                anchor_id: TDZ_36L_ID.into(),
                option: LandingOption::FullStop,
            },
        )
        .unwrap();
        send(
            &arc,
            TrainerCommand::OrbitPattern {
                aircraft_id: id(),
                direction: PatternDirection::Right,
            },
        )
        .unwrap();
        assert_eq!(physical(&arc).runway_clearance, None);
        assert!(matches!(
            send(
                &arc,
                TrainerCommand::Land {
                    aircraft_id: id(),
                    anchor_id: TDZ_36L_ID.into(),
                    option: LandingOption::FullStop,
                }
            ),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn vfr_point_join_overhead_join_and_pattern_departures() {
        // 1. Join via VFR reporting point BRAVO -> enters DOWNWIND after reaching BRAVO.
        let arc = ukbb_c172_session((50.335, 30.780), 90.0, GroundState::Flight, 1_500.0);
        send(
            &arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::ViaVfrPoint {
                    point_name: "bravo".into(),
                    target_leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        assert_eq!(
            physical(&arc)
                .traffic_pattern
                .as_ref()
                .unwrap()
                .joining_via
                .as_deref(),
            Some(VFR_BRAVO_NAME)
        );
        advance_until_leg(&arc, PatternLeg::Downwind, 200);
        assert_eq!(
            physical(&arc).traffic_pattern.as_ref().unwrap().joining_via,
            None
        );

        // Depart pattern toward VFR reporting point ALPHA.
        send(
            &arc,
            TrainerCommand::DepartTrafficPattern {
                aircraft_id: id(),
                departure: PatternDeparture::ViaVfrPoint {
                    point_name: "ALPHA".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(physical(&arc).traffic_pattern, None);
        let start_dist = distance_m((physical(&arc).lat_deg, physical(&arc).lon_deg), VFR_ALPHA);
        for _ in 0..45 {
            tick(&arc);
        }
        let later_dist = distance_m((physical(&arc).lat_deg, physical(&arc).lon_deg), VFR_ALPHA);
        assert!(later_dist < start_dist - 800.0);

        // 2. Overhead join crosses midfield at 1,500 ft and joins DOWNWIND at 1,000 ft.
        let arc_oh = ukbb_c172_session((50.335, 30.920), 270.0, GroundState::Flight, 1_500.0);
        send(
            &arc_oh,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::Overhead,
            },
        )
        .unwrap();
        assert!(
            physical(&arc_oh)
                .traffic_pattern
                .as_ref()
                .unwrap()
                .overhead_joining
        );
        advance_until_leg(&arc_oh, PatternLeg::Downwind, 250);
        assert!(
            !physical(&arc_oh)
                .traffic_pattern
                .as_ref()
                .unwrap()
                .overhead_joining
        );

        // Depart pattern on commanded heading 270.
        send(
            &arc_oh,
            TrainerCommand::DepartTrafficPattern {
                aircraft_id: id(),
                departure: PatternDeparture::Heading { heading_deg: 270.0 },
            },
        )
        .unwrap();
        assert_eq!(physical(&arc_oh).traffic_pattern, None);
        for _ in 0..60 {
            tick(&arc_oh);
        }
        assert!((f64::from(physical(&arc_oh).heading_deg) - 270.0).abs() < 2.0);
    }

    #[test]
    fn invalid_pattern_commands_leave_aircraft_and_student_state_unchanged() {
        let arc = ukbb_c172_session((50.335, 30.848), 180.0, GroundState::Flight, 1_000.0);
        let invalid_commands = [
            TrainerCommand::ExtendUpwind { aircraft_id: id() },
            TrainerCommand::ExtendDownwind { aircraft_id: id() },
            TrainerCommand::ResumePattern { aircraft_id: id() },
            TrainerCommand::DepartTrafficPattern {
                aircraft_id: id(),
                departure: PatternDeparture::Heading { heading_deg: 270.0 },
            },
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: "99".into(),
                direction: None,
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            },
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::ViaVfrPoint {
                    point_name: "MISSING".into(),
                    target_leg: PatternLeg::Downwind,
                },
            },
        ];

        for cmd in invalid_commands {
            let (before, revision) = {
                let rec = arc.lock().unwrap();
                (rec.aircraft.clone(), rec.revision)
            };
            assert!(
                matches!(send(&arc, cmd.clone()), Err(AppError::BadRequest(_))),
                "{cmd:?}"
            );
            let rec = arc.lock().unwrap();
            assert_eq!(rec.aircraft, before, "{cmd:?}");
            assert_eq!(rec.revision, revision);
        }
    }

    fn geometry_36l(arc: &Arc<Mutex<SessionRecord>>) -> TrafficPatternGeometry {
        let rec = arc.lock().unwrap();
        TrafficPatternGeometry::resolve(
            &rec.catalog.anchors,
            &rec.catalog.traffic_patterns,
            RWY_36L,
            None,
        )
        .unwrap()
    }

    fn heading_error_deg(heading_deg: f32, course_deg: f64) -> f64 {
        ((f64::from(heading_deg) - course_deg + 540.0).rem_euclid(360.0) - 180.0).abs()
    }

    fn join_36l(arc: &Arc<Mutex<SessionRecord>>, leg: PatternLeg) {
        send(
            arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::Direct { leg },
            },
        )
        .unwrap();
    }

    fn land_36l(arc: &Arc<Mutex<SessionRecord>>, option: LandingOption) {
        send(
            arc,
            TrainerCommand::Land {
                aircraft_id: id(),
                anchor_id: TDZ_36L_ID.into(),
                option,
            },
        )
        .unwrap();
    }

    #[test]
    fn published_ukbb_pattern_altitude_flies_1000_ft_height_and_touch_and_go_touches_down() {
        let arc = ukbb_c172_session(TORA_36L, 3.0, GroundState::DepReady, 0.0);
        for definition in &mut arc.lock().unwrap().catalog.traffic_patterns {
            definition.pattern_altitude_ft = 1_500.0;
        }
        send(
            &arc,
            TrainerCommand::TakeoffIntoPattern {
                aircraft_id: id(),
                direction: None,
            },
        )
        .unwrap();
        advance_until_leg(&arc, PatternLeg::Downwind, 400);
        for _ in 0..40 {
            tick(&arc);
        }
        let downwind_ft = physical(&arc).altitude_ft;
        assert!(
            (downwind_ft - DEFAULT_PATTERN_HEIGHT_FT).abs() < 25.0,
            "downwind at {downwind_ft} ft"
        );

        advance_until_leg(&arc, PatternLeg::BaseToFinal, 400);
        land_36l(&arc, LandingOption::TouchAndGo);
        let touched_down = (0..400).any(|_| {
            tick(&arc);
            physical(&arc).ground_state != GroundState::Flight
        });
        assert!(
            touched_down,
            "touch-and-go went around instead of touching down"
        );
    }

    #[test]
    fn cleared_base_to_final_join_ahead_of_tdz_stays_above_floor_until_established_on_final() {
        let arc = ukbb_c172_session((50.385, 30.883), 183.0, GroundState::Flight, 1_000.0);
        let geom = geometry_36l(&arc);
        join_36l(&arc, PatternLeg::BaseToFinal);
        land_36l(&arc, LandingOption::FullStop);

        for _ in 0..900 {
            tick(&arc);
            let p = physical(&arc);
            if p.ground_state != GroundState::Flight {
                break;
            }
            let (along_m, side_m) = geom.to_local(p.lat_deg, p.lon_deg);
            if p.altitude_ft < 200.0 {
                assert!(
                    along_m < 0.0
                        && side_m.abs() <= 150.0
                        && heading_error_deg(p.heading_deg, geom.course_deg) <= 15.0,
                    "{} ft off final at along {along_m:.0} m, side {side_m:.0} m, heading {}",
                    p.altitude_ft,
                    p.heading_deg
                );
            }
        }
    }

    #[test]
    fn downwind_join_from_final_far_side_or_far_west_flies_downwind_abeam_threshold_before_base() {
        for (position, heading_deg) in [
            ((50.258, 30.875), 3.0),
            ((50.336, 30.955), 270.0),
            ((50.300, 30.690), 45.0),
        ] {
            let arc = ukbb_c172_session(position, heading_deg, GroundState::Flight, 1_000.0);
            let geom = geometry_36l(&arc);
            join_36l(&arc, PatternLeg::Downwind);

            let mut flew_downwind_abeam_threshold = false;
            let mut turned_base = false;
            for _ in 0..1_200 {
                tick(&arc);
                let p = physical(&arc);
                if p.traffic_pattern.as_ref().unwrap().leg == PatternLeg::BaseToFinal {
                    turned_base = true;
                    break;
                }
                let (along_m, side_m) = geom.to_local(p.lat_deg, p.lon_deg);
                flew_downwind_abeam_threshold |= along_m >= geom.threshold_along_m
                    && (side_m - geom.downwind_offset_m).abs() <= 300.0
                    && heading_error_deg(p.heading_deg, geom.downwind_course_deg) <= 15.0;
            }
            assert!(
                turned_base && flew_downwind_abeam_threshold,
                "join from {position:?}: turned base {turned_base}, \
                 flew downwind abeam threshold {flew_downwind_abeam_threshold}"
            );
        }
    }

    #[test]
    fn pattern_entry_is_rejected_for_jets_and_ifr_flights() {
        for (model, wake, rules) in [
            ("B738", WakeTurbulenceCategory::Medium, FlightRuleType::Vfr),
            ("C172", WakeTurbulenceCategory::Light, FlightRuleType::Ifr),
        ] {
            let airborne = ukbb_c172_session((50.335, 30.848), 183.0, GroundState::Flight, 1_000.0);
            let on_runway = ukbb_c172_session(TORA_36L, 3.0, GroundState::DepReady, 0.0);
            for arc in [&airborne, &on_runway] {
                let mut rec = arc.lock().unwrap();
                rec.aircraft[0].aircraft_type = model.into();
                rec.aircraft[0].wake_turbulence = wake;
                rec.aircraft[0].flight_plan.flight_rules = rules;
            }
            let join = TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            };
            assert!(matches!(
                send(&airborne, join),
                Err(AppError::BadRequest(_))
            ));
            assert!(matches!(
                send(
                    &on_runway,
                    TrainerCommand::TakeoffIntoPattern {
                        aircraft_id: id(),
                        direction: None,
                    }
                ),
                Err(AppError::BadRequest(_))
            ));
        }
    }

    #[test]
    fn vfr_point_join_does_not_climb_to_the_published_point_altitude() {
        let arc = ukbb_c172_session((50.335, 30.760), 90.0, GroundState::Flight, 2_000.0);
        arc.lock().unwrap().catalog.vfr_points[0].altitude_ft = Some(3_000);
        send(
            &arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: None,
                join: PatternJoinMode::ViaVfrPoint {
                    point_name: VFR_BRAVO_NAME.into(),
                    target_leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        for _ in 0..400 {
            tick(&arc);
            let altitude_ft = physical(&arc).altitude_ft;
            assert!(altitude_ft <= 2_005.0, "climbed to {altitude_ft} ft");
        }
        assert!(physical(&arc)
            .traffic_pattern
            .unwrap()
            .joining_via
            .is_none());
    }

    #[test]
    fn takeoff_into_pattern_turns_crosswind_at_the_charted_upwind_corner() {
        let arc = ukbb_c172_session(TORA_36L, 3.0, GroundState::DepReady, 0.0);
        let geom = {
            let rec = arc.lock().unwrap();
            TrafficPatternGeometry::resolve(
                &rec.catalog.anchors,
                &rec.catalog.traffic_patterns,
                RWY_36L,
                None,
            )
                .unwrap()
        };
        send(
            &arc,
            TrainerCommand::TakeoffIntoPattern {
                aircraft_id: id(),
                direction: None,
            },
        )
        .unwrap();
        let mut farthest_m = 0.0_f64;
        for _ in 0..300 {
            tick(&arc);
            let p = physical(&arc);
            farthest_m = farthest_m.max(geom.to_local(p.lat_deg, p.lon_deg).0);
            if p.traffic_pattern.unwrap().leg == PatternLeg::Downwind {
                break;
            }
        }
        assert!(
            (farthest_m - geom.upwind_turn_along_m).abs() < 250.0,
            "crosswind flown at {farthest_m} m, charted at {} m",
            geom.upwind_turn_along_m
        );
    }

    #[test]
    fn straight_in_landing_cleared_from_the_wrong_side_touches_down() {
        // North of the 36L TDZ, on and beside the centerline, flying against the landing course.
        for position in [(50.358, 30.882), (50.358, 30.860), (50.358, 30.905)] {
            let arc = ukbb_c172_session(position, 183.0, GroundState::Flight, 1_000.0);
            send(
                &arc,
                TrainerCommand::Land {
                    aircraft_id: id(),
                    anchor_id: TDZ_36L_ID.into(),
                    option: LandingOption::FullStop,
                },
            )
            .unwrap();
            for _ in 0..600 {
                tick(&arc);
                let p = physical(&arc);
                assert!(
                    p.ground_state != GroundState::Flight || p.runway_clearance.is_some(),
                    "{position:?}: went around at {} ft",
                    p.altitude_ft
                );
            }
            assert_eq!(physical(&arc).ground_state, GroundState::Arrived);
        }
    }

    #[test]
    fn base_final_join_from_downwind_flies_to_the_base_corner_before_turning() {
        let start = (50.29, 30.88);
        let geometry = geometry_36l(&ukbb_c172_session(
            start,
            183.0,
            GroundState::Flight,
            1_000.0,
        ));
        // On downwind, abeam midfield.
        let abeam = geometry.from_local(1_000.0, geometry.downwind_offset_m);
        let arc = ukbb_c172_session(abeam, 183.0, GroundState::Flight, 1_000.0);
        send(
            &arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: Some(PatternDirection::Left),
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::BaseToFinal,
                },
            },
        )
        .unwrap();

        let corner_along_m = geometry.base_turn_along_m;
        for _ in 0..300 {
            tick(&arc);
            let p = physical(&arc);
            let (along_m, side_m) = geometry.to_local(p.lat_deg, p.lon_deg);
            if along_m <= corner_along_m + 400.0 {
                return;
            }
            assert!(
                side_m >= 0.8 * geometry.downwind_offset_m,
                "cut the corner at along {along_m:.0} m, side {side_m:.0} m"
            );
        }
        panic!("never reached the base corner");
    }

    #[test]
    fn vfr_aircraft_outside_the_pattern_takes_vectors_and_orbits_until_a_new_heading() {
        let arc = ukbb_c172_session((50.29, 30.88), 360.0, GroundState::Flight, 1_500.0);
        let heading = |heading_deg| TrainerCommand::AssignHeading {
            aircraft_id: id(),
            heading_deg,
            turn_direction: TurnDirection::Shortest,
        };
        send(&arc, heading(90)).unwrap();
        for _ in 0..40 {
            tick(&arc);
        }
        assert!((physical(&arc).heading_deg - 90.0).abs() < 1.0);

        send(
            &arc,
            TrainerCommand::OrbitPattern {
                aircraft_id: id(),
                direction: PatternDirection::Left,
            },
        )
        .unwrap();
        let mut previous = physical(&arc).heading_deg;
        let mut turned_deg = 0.0;
        for _ in 0..130 {
            tick(&arc);
            let current = physical(&arc).heading_deg;
            let delta = (current - previous + 540.0).rem_euclid(360.0) - 180.0;
            assert!(delta < 0.0, "left orbit turned {delta} degrees");
            turned_deg -= delta;
            previous = current;
        }
        assert!(turned_deg > 360.0, "turned only {turned_deg} degrees");
        assert!((physical(&arc).altitude_ft - 1_500.0).abs() < 5.0);

        send(&arc, heading(180)).unwrap();
        for _ in 0..80 {
            tick(&arc);
        }
        assert!((physical(&arc).heading_deg - 180.0).abs() < 1.0);
    }

    #[test]
    fn vfr_depart_via_point_then_assign_altitude_preserves_departure_track_without_stale_heading() {
        // Bug B1 regression test (#146):
        // Assign heading 090 -> join VFR pattern -> depart via BRAVO (~272° west) -> assign altitude only.
        // Pattern join/depart clear stale `airborne_targets`, so assigning altitude keeps the
        // aircraft tracking west toward BRAVO with `heading_deg: None` and climbs to 2,500 ft.
        let arc = ukbb_c172_session((50.345, 30.895), 360.0, GroundState::Flight, 1_500.0);

        send(
            &arc,
            TrainerCommand::AssignHeading {
                aircraft_id: id(),
                heading_deg: 90,
                turn_direction: TurnDirection::Shortest,
            },
        )
        .unwrap();
        assert_eq!(
            physical(&arc).airborne_targets.and_then(|t| t.heading_deg),
            Some(90)
        );

        send(
            &arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: Some(PatternDirection::Left),
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        assert!(physical(&arc).traffic_pattern.is_some());
        assert_eq!(physical(&arc).airborne_targets, None);

        send(
            &arc,
            TrainerCommand::DepartTrafficPattern {
                aircraft_id: id(),
                departure: PatternDeparture::ViaVfrPoint {
                    point_name: VFR_BRAVO_NAME.into(),
                },
            },
        )
        .unwrap();
        assert_eq!(physical(&arc).airborne_targets, None);
        for _ in 0..40 {
            tick(&arc);
        }
        let departure_heading = physical(&arc).heading_deg;
        assert!(
            (220.0..=300.0).contains(&departure_heading),
            "expected departure track toward BRAVO (~272°), got {departure_heading:.1}°"
        );

        send(
            &arc,
            TrainerCommand::AssignAltitude {
                aircraft_id: id(),
                altitude_ft: 2_500,
            },
        )
        .unwrap();
        assert_eq!(
            physical(&arc).airborne_targets.and_then(|t| t.heading_deg),
            None,
            "stale heading target 090 must not survive pattern join/depart"
        );
        assert_eq!(
            physical(&arc).airborne_targets.and_then(|t| t.altitude_ft),
            Some(2_500)
        );

        for _ in 0..80 {
            tick(&arc);
        }
        let after = physical(&arc);
        assert!(
            (220.0..=300.0).contains(&after.heading_deg),
            "aircraft must stay on westerly departure track instead of turning back to 090° (got {:.1}°)",
            after.heading_deg
        );
        assert!(
            after.altitude_ft > 2_000.0,
            "aircraft should climb toward assigned 2,500 ft (got {:.0} ft)",
            after.altitude_ft
        );
    }

    #[test]
    fn direct_to_vfr_departure_keeps_lateral_nav_on_altitude_and_speed_assignments() {
        let arc = ukbb_c172_session((50.335, 30.895), 360.0, GroundState::Flight, 1_000.0);
        send(
            &arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: Some(PatternDirection::Left),
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        send(
            &arc,
            TrainerCommand::DepartTrafficPattern {
                aircraft_id: id(),
                departure: PatternDeparture::ViaVfrPoint {
                    point_name: "ALPHA".into(),
                },
            },
        )
        .unwrap();

        // Issue altitude and speed clearances while still turning toward ALPHA (~315°).
        send(
            &arc,
            TrainerCommand::AssignAltitude {
                aircraft_id: id(),
                altitude_ft: 2_200,
            },
        )
        .unwrap();
        send(
            &arc,
            TrainerCommand::AssignSpeed {
                aircraft_id: id(),
                speed_kt: Some(95),
            },
        )
        .unwrap();
        assert!(
            arc.lock()
                .unwrap()
                .motions
                .get(&id())
                .and_then(crate::sim::AircraftMotion::direct_to)
                .is_some(),
            "altitude/speed overrides must keep DirectToPoint active"
        );

        let start_dist = distance_m((physical(&arc).lat_deg, physical(&arc).lon_deg), VFR_ALPHA);
        for _ in 0..45 {
            tick(&arc);
        }
        let later = physical(&arc);
        let later_dist = distance_m((later.lat_deg, later.lon_deg), VFR_ALPHA);
        assert!(later_dist < start_dist - 1_000.0);
        assert!((f64::from(later.ground_speed_kt) - 95.0).abs() < 1.0);
        assert!(later.altitude_ft > 1_400.0);

        // An explicit heading assignment takes lateral control while preserving altitude & speed.
        send(
            &arc,
            TrainerCommand::AssignHeading {
                aircraft_id: id(),
                heading_deg: 180,
                turn_direction: TurnDirection::Shortest,
            },
        )
        .unwrap();
        assert!(
            arc.lock()
                .unwrap()
                .motions
                .get(&id())
                .and_then(crate::sim::AircraftMotion::airborne)
                .is_some()
        );
        assert_eq!(
            physical(&arc).airborne_targets.and_then(|t| t.altitude_ft),
            Some(2_200)
        );
        assert_eq!(
            physical(&arc).airborne_targets.and_then(|t| t.speed_kt),
            Some(95)
        );
    }

    #[test]
    fn launch_path_clears_active_traffic_pattern_and_airborne_targets() {
        let arc = ukbb_c172_session((50.335, 30.848), 180.0, GroundState::Flight, 1_000.0);
        send(
            &arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: Some(PatternDirection::Left),
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        assert!(physical(&arc).traffic_pattern.is_some());

        let path = atc_shared::aircraft::FlightPath {
            points: vec![atc_shared::aircraft::PathPoint {
                seq: 1,
                lat_deg: 50.36,
                lon_deg: 30.86,
                target_speed_kt: 110.0,
                target_altitude: atc_shared::aircraft::TargetAltitude::MslFt { value_ft: 2_000 },
            }],
            launched: false,
        };
        send(
            &arc,
            TrainerCommand::SetPath {
                aircraft_id: id(),
                path,
            },
        )
        .unwrap();
        send(&arc, TrainerCommand::LaunchPath { aircraft_id: id() }).unwrap();

        let p = physical(&arc);
        assert_eq!(p.traffic_pattern, None);
        assert_eq!(p.airborne_targets, None);
        assert_eq!(p.runway_clearance, None);
        assert!(arc.lock().unwrap().aircraft[0].active_path.is_some());
    }

    #[test]
    fn dead_side_base_to_final_join_and_repeated_leg_extensions_are_rejected() {
        let arc = ukbb_c172_session(
            (50.32, 30.92), // east of 36L left-hand circuit (dead side)
            270.0,
            GroundState::Flight,
            1_500.0,
        );
        assert!(matches!(
            send(
                &arc,
                TrainerCommand::JoinTrafficPattern {
                    aircraft_id: id(),
                    runway: RWY_36L.into(),
                    direction: Some(PatternDirection::Left),
                    join: PatternJoinMode::Direct {
                        leg: PatternLeg::BaseToFinal,
                    },
                }
            ),
            Err(AppError::BadRequest(_))
        ));

        // Joining downwind from the dead side succeeds, and extending downwind twice is rejected.
        send(
            &arc,
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: id(),
                runway: RWY_36L.into(),
                direction: Some(PatternDirection::Left),
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
            },
        )
        .unwrap();
        send(&arc, TrainerCommand::ExtendDownwind { aircraft_id: id() }).unwrap();
        assert!(matches!(
            send(&arc, TrainerCommand::ExtendDownwind { aircraft_id: id() }),
            Err(AppError::BadRequest(_))
        ));
    }
}
