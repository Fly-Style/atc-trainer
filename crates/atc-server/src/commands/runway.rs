use atc_shared::aircraft::{LandingOption, MovementMode, RunwayClearance};
use atc_shared::performance::AircraftPerformance;
use atc_shared::{AnchorCapability, GroundAnchorId, GroundState};

use crate::error::AppError;
use crate::sessions::SessionRecord;
use crate::sim::runway::{
    distance_m, go_around, runway_course_deg, runway_designator, Approach, Rollout, TakeoffRoll,
    DEFAULT_DEPARTURE_CLIMB_FT,
};

use super::ground::anchor_with;

/// Largest distance from a `TORA` anchor where a stationary aircraft can take off.
const TORA_TOLERANCE_M: f64 = 10.0;

fn bad_request(message: impl Into<String>) -> AppError {
    AppError::BadRequest(message.into())
}

fn course(rec: &SessionRecord, runway: &str) -> Result<f64, AppError> {
    runway_course_deg(&rec.anchors, runway)
        .ok_or_else(|| bad_request(format!("Unknown runway designator {runway}")))
}

/// Start a line-up and takeoff from a `TORA` anchor or after a stop-and-go.
pub(super) fn takeoff(rec: &mut SessionRecord, idx: usize) -> Result<String, AppError> {
    let aircraft = &rec.aircraft[idx];
    let p = &aircraft.physical;
    let stationary = p.ground_speed_kt == 0.0
        && matches!(
            p.movement_mode,
            MovementMode::Holding | MovementMode::Parked
        );
    if !stationary || !matches!(p.ground_state, GroundState::TaxiOut | GroundState::DepReady) {
        return Err(bad_request(
            "Takeoff requires a stationary aircraft in TaxiOut or DepReady",
        ));
    }
    let runway = match &p.runway_clearance {
        Some(RunwayClearance::Landing {
            runway,
            option: LandingOption::StopAndGo,
        }) => runway.clone(),
        _ => {
            let tora = rec
                .anchors
                .iter()
                .filter(|anchor| anchor.capabilities.contains(&AnchorCapability::Tora))
                .find(|anchor| {
                    distance_m((anchor.lat_deg, anchor.lon_deg), (p.lat_deg, p.lon_deg))
                        <= TORA_TOLERANCE_M
                })
                .ok_or_else(|| {
                    bad_request("Takeoff requires a TORA anchor or a stop-and-go on the runway")
                })?;
            runway_designator(tora.id.as_str()).ok_or_else(|| {
                bad_request(format!(
                    "TORA anchor {} does not name a runway (RWY-<designator>-TORA)",
                    tora.id
                ))
            })?
        }
    };
    let course_deg = course(rec, &runway)?;
    let climb_ft = aircraft
        .flight_plan
        .cruise_altitude_ft
        .filter(|feet| *feet > 0)
        .map_or(DEFAULT_DEPARTURE_CLIMB_FT, f64::from);
    let performance = AircraftPerformance::for_model(aircraft.model());

    let aircraft = &mut rec.aircraft[idx];
    let p = &mut aircraft.physical;
    let roll = TakeoffRoll::start(p, performance, course_deg, climb_ft);
    p.active_ground_route.clear();
    p.draft_ground_route.clear();
    p.active_ground_leg_speed_kt = None;
    p.auto_stopped_for_occupancy = false;
    p.ground_state = GroundState::DepReady;
    p.runway_clearance = Some(RunwayClearance::Takeoff {
        runway: runway.clone(),
    });
    p.traffic_pattern = None;
    p.airborne_targets = None;
    aircraft.draft_path = None;
    aircraft.active_path = None;
    rec.motions
        .entry(aircraft.aircraft_id.clone())
        .or_default()
        .start_takeoff(roll);
    Ok(runway)
}

/// Start an approach to a `TDZ` anchor with a landing option.
///
/// For aircraft currently flying a VFR traffic pattern, landing clearances are only
/// issuable on `BASE-TO-FINAL` for the active pattern runway and keep the aircraft
/// under [`TrafficPatternMotion`](crate::sim::TrafficPatternMotion) control.
pub(super) fn land(
    rec: &mut SessionRecord,
    idx: usize,
    anchor_id: &GroundAnchorId,
    option: LandingOption,
) -> Result<String, AppError> {
    let tdz = anchor_with(&rec.anchors, anchor_id, AnchorCapability::Tdz)?;
    let runway = runway_designator(tdz.id.as_str()).ok_or_else(|| {
        bad_request(format!(
            "TDZ anchor {} does not name a runway (RWY-<designator>-TDZ)",
            tdz.id
        ))
    })?;

    if let Some(tp) = rec.aircraft[idx].physical.traffic_pattern.as_ref() {
        if !tp.can_accept_landing() {
            return Err(bad_request(
                "Landing in a traffic pattern is only available on BASE-TO-FINAL",
            ));
        }
        if !runway.eq_ignore_ascii_case(&tp.runway) {
            return Err(bad_request(format!(
                "Landing runway {runway} must match active traffic pattern runway {}",
                tp.runway
            )));
        }
        let aircraft = &mut rec.aircraft[idx];
        aircraft.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: runway.clone(),
            option,
        });
        aircraft.draft_path = None;
        aircraft.active_path = None;
        return Ok(runway);
    }

    let course_deg = course(rec, &runway)?;
    let aircraft = &mut rec.aircraft[idx];
    let approach = Approach::new(
        AircraftPerformance::for_model(aircraft.model()),
        tdz,
        course_deg,
        option,
    );
    aircraft.physical.runway_clearance = Some(RunwayClearance::Landing {
        runway: runway.clone(),
        option,
    });
    aircraft.physical.airborne_targets = None;
    aircraft.draft_path = None;
    aircraft.active_path = None;
    rec.motions
        .entry(aircraft.aircraft_id.clone())
        .or_default()
        .start_approach(approach);
    Ok(runway)
}

/// Climb out on the landing runway course, or on the current heading without an approach.
/// If the aircraft is in a VFR traffic pattern, it re-enters `UPWIND` in the pattern.
pub(super) fn trigger_go_around(rec: &mut SessionRecord, idx: usize) -> Result<(), AppError> {
    if rec.aircraft[idx].physical.traffic_pattern.is_some() {
        let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
        if let Some(pattern) = rec
            .motions
            .get_mut(&aircraft_id)
            .and_then(crate::sim::AircraftMotion::traffic_pattern_mut)
        {
            let aircraft = &mut rec.aircraft[idx];
            pattern.restart_upwind(&mut aircraft.physical);
            aircraft.draft_path = None;
            aircraft.active_path = None;
            return Ok(());
        }
    }

    let course_deg = match &rec.aircraft[idx].physical.runway_clearance {
        Some(RunwayClearance::Landing { runway, .. }) => course(rec, runway)?,
        _ => f64::from(rec.aircraft[idx].physical.heading_deg),
    };
    let aircraft = &mut rec.aircraft[idx];
    let performance = AircraftPerformance::for_model(aircraft.model());
    let motion = go_around(&mut aircraft.physical, performance, course_deg);
    aircraft.draft_path = None;
    aircraft.active_path = None;
    rec.motions
        .entry(aircraft.aircraft_id.clone())
        .or_default()
        .set_airborne(motion);
    Ok(())
}

/// Brake to a stop on the runway if the aircraft is in a line-up or takeoff roll.
/// Return `false` when no takeoff is active.
pub(super) fn reject_takeoff(rec: &mut SessionRecord, idx: usize) -> bool {
    let aircraft = &mut rec.aircraft[idx];
    let Some(motion) = rec.motions.get_mut(&aircraft.aircraft_id) else {
        return false;
    };
    if !motion.is_takeoff_active() {
        return false;
    }
    aircraft.physical.traffic_pattern = None;
    motion.start_rollout(Rollout::new(
        AircraftPerformance::for_model(aircraft.model()),
        f64::from(aircraft.physical.heading_deg),
        GroundState::TaxiOut,
        false,
    ));
    true
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use atc_shared::aircraft::{LandingOption, MovementMode, RunwayClearance};
    use atc_shared::performance::A320_PERFORMANCE;
    use atc_shared::protocol::{ServerEvent, TrainerCommand};
    use atc_shared::role::StudentPositionType;
    use atc_shared::{AircraftId, AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState};

    use crate::commands::handle_trainer_command;
    use crate::commands::tests::sample_record;
    use crate::error::AppError;
    use crate::sessions::SessionRecord;
    use crate::sim::runway::{distance_m, runway_course_deg, TOWER_LINE_OF_SIGHT};
    use crate::sim::{step_session, PendingSimEmit, SIM_TICK_SECS};

    const TORA_18L: (f64, f64) = (50.358_79, 30.906_316_111_1);
    const TDZ_18L: (f64, f64) = (50.356_783_993_1, 30.906_191_284_7);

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

    /// UKBB runway 18L/36R anchors and one taxi exit east of the runway.
    fn runway_session(
        position: (f64, f64),
        heading_deg: f32,
        ground_state: GroundState,
        altitude_ft: f32,
    ) -> Arc<Mutex<SessionRecord>> {
        use AnchorCapability::{Taxi, Tdz, Tora};
        let arc = sample_record(StudentPositionType::Twr);
        {
            let mut rec = arc.lock().unwrap();
            rec.anchors = vec![
                anchor("RWY-18L-TORA", TORA_18L, &[Taxi, Tora]),
                anchor("RWY-18L-TDZ", TDZ_18L, &[Tdz]),
                anchor(
                    "RWY-36R-TORA",
                    (50.326_466_111_1, 30.903_933_333_3),
                    &[Taxi, Tora],
                ),
                anchor("RWY-36R-TDZ", (50.328_552_152_8, 30.904_116_805_6), &[Tdz]),
                anchor("EXIT", (50.345, 30.912), &[Taxi]),
            ];
            let aircraft = &mut rec.aircraft[0];
            aircraft.aircraft_type = "A320".into();
            aircraft.flight_plan.cruise_altitude_ft = Some(34_000);
            aircraft.student.scratchpad = Some("RWY".into());
            let p = &mut aircraft.physical;
            (p.lat_deg, p.lon_deg) = position;
            p.heading_deg = heading_deg;
            p.ground_state = ground_state;
            p.altitude_ft = altitude_ft;
            p.active_pushback = None;
            if ground_state == GroundState::Flight {
                p.movement_mode = MovementMode::Airborne;
                p.ground_speed_kt = 160.0;
                p.air_speed_kt = Some(160.0);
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

    fn land(option: LandingOption) -> TrainerCommand {
        TrainerCommand::Land {
            aircraft_id: id(),
            anchor_id: "RWY-18L-TDZ".into(),
            option,
        }
    }

    fn tick(arc: &Arc<Mutex<SessionRecord>>) -> Vec<PendingSimEmit> {
        step_session(&mut arc.lock().unwrap(), SIM_TICK_SECS)
    }

    fn physical(arc: &Arc<Mutex<SessionRecord>>) -> atc_shared::aircraft::PhysicalAircraftState {
        arc.lock().unwrap().aircraft[0].physical.clone()
    }

    /// 6 NM north of the 18L `TDZ` and 1 NM east of the centerline, heading south.
    fn approach_session() -> Arc<Mutex<SessionRecord>> {
        runway_session(
            (TDZ_18L.0 + 6.0 * 1_852.0 / 111_195.0, TDZ_18L.1 + 0.026),
            180.0,
            GroundState::Flight,
            2_500.0,
        )
    }

    /// Fly the approach until the aircraft passes the `TDZ`. Return the state at that tick.
    fn fly_to_tdz(arc: &Arc<Mutex<SessionRecord>>) -> atc_shared::aircraft::PhysicalAircraftState {
        let mut previous = physical(arc);
        for _ in 0..600 {
            tick(arc);
            let now = physical(arc);
            assert!(
                now.altitude_ft <= previous.altitude_ft + 1e-3
                    || now.ground_state == GroundState::Flight && now.runway_clearance.is_none(),
                "the approach climbed before the TDZ"
            );
            let passed = now.runway_clearance.is_none() || now.ground_state != GroundState::Flight;
            if passed {
                return now;
            }
            previous = now;
        }
        panic!("the aircraft did not reach the TDZ");
    }

    #[test]
    fn takeoff_lines_up_rolls_to_vr_climbs_out_and_leaves_tower_view() {
        let arc = runway_session(TORA_18L, 90.0, GroundState::TaxiOut, 0.0);
        let student = arc.lock().unwrap().aircraft[0].student.clone();
        let course = runway_course_deg(&arc.lock().unwrap().anchors, "18L").unwrap();
        assert!((course - 180.0).abs() < 3.0, "18L true course {course}");

        send(&arc, TrainerCommand::Takeoff { aircraft_id: id() }).unwrap();
        let start = physical(&arc);
        assert_eq!(start.ground_state, GroundState::DepReady);
        assert_eq!(start.movement_mode, MovementMode::Lineup);
        assert_eq!(
            start.runway_clearance,
            Some(RunwayClearance::Takeoff {
                runway: "18L".into()
            })
        );

        // The line-up turns at a finite rate before the roll starts.
        tick(&arc);
        let turned = physical(&arc);
        assert_eq!(turned.ground_speed_kt, 0.0);
        assert!((f64::from(turned.heading_deg) - 105.0).abs() < 1e-3);

        let mut previous = turned;
        let mut lifted_off = false;
        for _ in 0..200 {
            tick(&arc);
            let now = physical(&arc);
            if now.ground_state != GroundState::Flight {
                assert!(now.ground_speed_kt >= previous.ground_speed_kt);
                assert!(
                    f64::from(now.ground_speed_kt - previous.ground_speed_kt)
                        <= A320_PERFORMANCE.takeoff_accel_kt_per_sec + 1e-4
                );
                assert_eq!(now.altitude_ft, 0.0);
            } else if !lifted_off {
                lifted_off = true;
                assert_eq!(now.movement_mode, MovementMode::Airborne);
                assert!(f64::from(now.ground_speed_kt) >= A320_PERFORMANCE.vr_kt);
                assert_eq!(now.air_speed_kt, Some(now.ground_speed_kt));
                assert!((f64::from(now.heading_deg) - course).abs() < 1e-3);
            } else {
                assert!(
                    now.altitude_ft > previous.altitude_ft,
                    "climb-out is monotonic"
                );
                assert!(now.vertical_speed_fpm > 0.0);
            }
            previous = now;
            if previous.altitude_ft > 1_000.0 {
                break;
            }
        }
        assert!(lifted_off && previous.altitude_ft > 1_000.0);

        // Above 4,000 ft the server removes the departure from the session.
        let mut removed = Vec::new();
        for _ in 0..300 {
            removed = tick(&arc);
            if arc.lock().unwrap().aircraft.is_empty() {
                break;
            }
            assert_eq!(arc.lock().unwrap().aircraft[0].student, student);
        }
        let rec = arc.lock().unwrap();
        assert!(rec.aircraft.is_empty() && rec.motions.is_empty());
        assert!(matches!(
            removed.as_slice(),
            [PendingSimEmit { event, action: "left_tower_view", .. }]
                if matches!(event.as_ref(), ServerEvent::AircraftRemoved(p) if p.revision == rec.revision)
        ));
    }

    #[test]
    fn departure_below_the_altitude_limit_leaves_tower_view_past_ten_nm() {
        let arc = runway_session(TORA_18L, 180.0, GroundState::DepReady, 0.0);
        {
            let mut rec = arc.lock().unwrap();
            let course = runway_course_deg(&rec.anchors, "18L").unwrap();
            rec.aircraft[0].physical.heading_deg = course as f32;
            rec.aircraft[0].flight_plan.cruise_altitude_ft = Some(2_500);
        }
        send(&arc, TrainerCommand::Takeoff { aircraft_id: id() }).unwrap();
        assert_eq!(physical(&arc).movement_mode, MovementMode::TakeoffRoll);

        let mut last = physical(&arc);
        for _ in 0..600 {
            tick(&arc);
            let rec = arc.lock().unwrap();
            let Some(aircraft) = rec.aircraft.first() else {
                break;
            };
            last = aircraft.physical.clone();
        }
        assert!(arc.lock().unwrap().aircraft.is_empty());
        assert!(last.altitude_ft <= 2_500.0);
        let travelled_nm = distance_m(TORA_18L, (last.lat_deg, last.lon_deg)) / 1_852.0;
        assert!(
            travelled_nm > TOWER_LINE_OF_SIGHT.max_distance_nm - 1.0,
            "removed after {travelled_nm} NM"
        );
    }

    #[test]
    fn full_stop_landing_touches_down_at_tdz_stops_and_waits_for_instructor_taxi() {
        let arc = approach_session();
        let student = arc.lock().unwrap().aircraft[0].student.clone();
        send(&arc, land(LandingOption::FullStop)).unwrap();
        assert_eq!(
            physical(&arc).runway_clearance,
            Some(RunwayClearance::Landing {
                runway: "18L".into(),
                option: LandingOption::FullStop
            })
        );

        let touchdown = fly_to_tdz(&arc);
        assert_eq!(touchdown.ground_state, GroundState::Arrived);
        assert_eq!(touchdown.movement_mode, MovementMode::LandingRoll);
        assert_eq!(touchdown.altitude_ft, 0.0);
        assert!(distance_m(TDZ_18L, (touchdown.lat_deg, touchdown.lon_deg)) < 120.0);
        assert!(f64::from(touchdown.ground_speed_kt) <= A320_PERFORMANCE.final_kt + 1e-3);

        // The instructor cannot start a taxi route during the landing roll.
        send(
            &arc,
            TrainerCommand::SetGroundRoute {
                aircraft_id: id(),
                anchor_ids: vec!["EXIT".into()],
            },
        )
        .unwrap();
        assert!(matches!(
            send(
                &arc,
                TrainerCommand::MoveGroundAircraft { aircraft_id: id() }
            ),
            Err(AppError::BadRequest(_))
        ));

        let mut previous = touchdown;
        for _ in 0..120 {
            tick(&arc);
            let now = physical(&arc);
            assert!(now.ground_speed_kt <= previous.ground_speed_kt);
            assert!(
                f64::from(previous.ground_speed_kt - now.ground_speed_kt)
                    <= A320_PERFORMANCE.rollout_decel_kt_per_sec + 1e-4
            );
            previous = now;
            if previous.movement_mode == MovementMode::Holding {
                break;
            }
        }
        assert_eq!(previous.movement_mode, MovementMode::Holding);
        assert_eq!(previous.ground_speed_kt, 0.0);
        assert_eq!(previous.ground_state, GroundState::Arrived);
        assert_eq!(previous.runway_clearance, None);

        // The server does not vacate the runway by itself.
        for _ in 0..5 {
            assert!(tick(&arc).is_empty());
        }
        assert_eq!(physical(&arc), previous);

        send(
            &arc,
            TrainerCommand::MoveGroundAircraft { aircraft_id: id() },
        )
        .unwrap();
        let taxi = physical(&arc);
        assert_eq!(taxi.ground_state, GroundState::TaxiIn);
        assert_eq!(taxi.movement_mode, MovementMode::Taxiing);
        assert_eq!(arc.lock().unwrap().aircraft[0].student, student);
    }

    #[test]
    fn stop_and_go_stops_on_the_runway_and_takes_off_again() {
        let arc = approach_session();
        send(&arc, land(LandingOption::StopAndGo)).unwrap();
        let touchdown = fly_to_tdz(&arc);
        assert_eq!(touchdown.movement_mode, MovementMode::LandingRoll);
        assert_eq!(touchdown.ground_state, GroundState::DepReady);
        assert!(matches!(
            send(&arc, TrainerCommand::Takeoff { aircraft_id: id() }),
            Err(AppError::BadRequest(_))
        ));

        for _ in 0..120 {
            tick(&arc);
            if physical(&arc).movement_mode == MovementMode::Holding {
                break;
            }
        }
        let stopped = physical(&arc);
        assert_eq!(stopped.movement_mode, MovementMode::Holding);
        assert_eq!(stopped.ground_state, GroundState::DepReady);
        assert!(distance_m(TORA_18L, (stopped.lat_deg, stopped.lon_deg)) > 500.0);

        send(&arc, TrainerCommand::Takeoff { aircraft_id: id() }).unwrap();
        assert_eq!(
            physical(&arc).runway_clearance,
            Some(RunwayClearance::Takeoff {
                runway: "18L".into()
            })
        );
        for _ in 0..120 {
            tick(&arc);
            if physical(&arc).ground_state == GroundState::Flight {
                break;
            }
        }
        assert_eq!(physical(&arc).movement_mode, MovementMode::Airborne);
    }

    #[test]
    fn touch_and_go_low_pass_and_go_around_climb_out_on_the_runway_course() {
        let course = 180.0;
        for option in [LandingOption::TouchAndGo, LandingOption::LowPass] {
            let arc = approach_session();
            send(&arc, land(option)).unwrap();
            let climb_out = fly_to_tdz(&arc);
            assert_eq!(climb_out.ground_state, GroundState::Flight, "{option:?}");
            assert_eq!(climb_out.runway_clearance, None);
            assert!(distance_m(TDZ_18L, (climb_out.lat_deg, climb_out.lon_deg)) < 120.0);
            for _ in 0..30 {
                tick(&arc);
            }
            let later = physical(&arc);
            assert!(
                later.altitude_ft > climb_out.altitude_ft + 300.0,
                "{option:?}"
            );
            assert!(
                (f64::from(later.heading_deg) - course).abs() < 3.0,
                "{option:?}"
            );
        }

        let arc = approach_session();
        send(&arc, land(LandingOption::FullStop)).unwrap();
        for _ in 0..60 {
            tick(&arc);
        }
        let before = physical(&arc);
        send(&arc, TrainerCommand::TriggerGoAround { aircraft_id: id() }).unwrap();
        assert_eq!(physical(&arc).runway_clearance, None);
        for _ in 0..90 {
            tick(&arc);
        }
        let after = physical(&arc);
        assert_eq!(after.ground_state, GroundState::Flight);
        assert!((after.altitude_ft - (before.altitude_ft + 1_000.0)).abs() < 1.0);
    }

    #[test]
    fn rejected_takeoff_brakes_to_a_stop_on_the_runway() {
        let arc = runway_session(TORA_18L, 180.0, GroundState::TaxiOut, 0.0);
        send(&arc, TrainerCommand::Takeoff { aircraft_id: id() }).unwrap();
        for _ in 0..10 {
            tick(&arc);
        }
        let rolling = physical(&arc);
        assert!(rolling.ground_speed_kt > 30.0);
        send(
            &arc,
            TrainerCommand::TriggerRejectedTakeoff { aircraft_id: id() },
        )
        .unwrap();
        let mut previous = physical(&arc);
        for _ in 0..60 {
            tick(&arc);
            let now = physical(&arc);
            assert!(now.ground_speed_kt <= previous.ground_speed_kt);
            previous = now;
        }
        assert_eq!(previous.movement_mode, MovementMode::Holding);
        assert_eq!(previous.ground_state, GroundState::TaxiOut);
        assert_eq!(previous.runway_clearance, None);

        // After liftoff, a rejected takeoff is not possible.
        let airborne = approach_session();
        let before = physical(&airborne);
        assert!(matches!(
            send(
                &airborne,
                TrainerCommand::TriggerRejectedTakeoff { aircraft_id: id() }
            ),
            Err(AppError::BadRequest(_))
        ));
        assert_eq!(physical(&airborne), before);
    }

    #[test]
    fn invalid_runway_commands_leave_the_session_unchanged() {
        let away = (TORA_18L.0 + 0.001, TORA_18L.1);
        let cases = [
            // Takeoff away from a TORA anchor.
            (
                runway_session(away, 180.0, GroundState::TaxiOut, 0.0),
                TrainerCommand::Takeoff { aircraft_id: id() },
            ),
            // Takeoff in a state that is not ready for departure.
            (
                runway_session(TORA_18L, 180.0, GroundState::Startup, 0.0),
                TrainerCommand::Takeoff { aircraft_id: id() },
            ),
            // Landing options target only TDZ anchors.
            (
                approach_session(),
                TrainerCommand::Land {
                    aircraft_id: id(),
                    anchor_id: "RWY-18L-TORA".into(),
                    option: LandingOption::StopAndGo,
                },
            ),
            (
                approach_session(),
                TrainerCommand::Land {
                    aircraft_id: id(),
                    anchor_id: "EXIT".into(),
                    option: LandingOption::LowPass,
                },
            ),
            // A landing needs an aircraft in flight.
            (
                runway_session(TORA_18L, 180.0, GroundState::TaxiOut, 0.0),
                land(LandingOption::TouchAndGo),
            ),
        ];
        for (arc, command) in cases {
            let (before, revision) = {
                let rec = arc.lock().unwrap();
                (rec.aircraft.clone(), rec.revision)
            };
            assert!(
                matches!(send(&arc, command.clone()), Err(AppError::BadRequest(_))),
                "{command:?}"
            );
            let rec = arc.lock().unwrap();
            assert_eq!(rec.aircraft, before, "{command:?}");
            assert_eq!(rec.revision, revision);
            assert!(rec.motions.is_empty());
        }
    }
}
