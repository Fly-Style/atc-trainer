use atc_server::sim::{AircraftMotion, TrafficSnapshot, SIM_TICK_SECS};
use atc_shared::aircraft::{
    FlightPath, MovementMode, PathPoint, PhysicalAircraftState, SquawkMode, TargetAltitude,
};
use atc_shared::ground::{
    AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState, PushbackPlan,
};
use atc_shared::ids::GroundAnchorId;

const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;

fn anchor(id: &str, east: f64, north: f64, speed_class: AnchorSpeedClass) -> GroundAnchor {
    GroundAnchor {
        id: GroundAnchorId::new(id),
        lat_deg: north / METRES_PER_DEGREE,
        lon_deg: east / METRES_PER_DEGREE,
        speed_class,
        capabilities: vec![AnchorCapability::Taxi],
    }
}

fn aircraft_at(anchor: &GroundAnchor) -> PhysicalAircraftState {
    PhysicalAircraftState {
        lat_deg: anchor.lat_deg,
        lon_deg: anchor.lon_deg,
        heading_deg: 90.0,
        altitude_ft: 0.0,
        ground_speed_kt: 0.0,
        air_speed_kt: None,
        vertical_speed_fpm: 0.0,
        movement_mode: MovementMode::Holding,
        squawk_mode: SquawkMode::Standby,
        squawk_code: None,
        stand_label: None,
        ground_state: GroundState::TaxiOut,
        active_ground_route: Vec::new(),
        draft_ground_route: Vec::new(),
        active_pushback: None,
        active_ground_leg_speed_kt: None,
        auto_stopped_for_occupancy: false,
        runway_clearance: None,
        traffic_pattern: None,
        airborne_targets: None,
    }
}

fn tick(
    motion: &mut AircraftMotion,
    aircraft: &mut PhysicalAircraftState,
    catalog: &[GroundAnchor],
    others: &[PhysicalAircraftState],
) -> bool {
    let before = aircraft.ground_speed_kt;
    let changed = motion.step(
        aircraft,
        catalog,
        others.iter().map(TrafficSnapshot::from),
        SIM_TICK_SECS,
    );
    let speed = aircraft.ground_speed_kt;
    assert!(speed.is_finite() && speed >= 0.0);
    assert!(speed - before <= 2.5001, "{before} → {speed} kt");
    assert!(before - speed <= 3.5001, "{before} → {speed} kt");
    changed
}

fn taxi(aircraft: &mut PhysicalAircraftState, catalog: &[GroundAnchor]) -> AircraftMotion {
    let mut motion = AircraftMotion::default();
    let route: Vec<_> = catalog[1..].iter().collect();
    motion.replace_route(aircraft, &route, catalog);
    assert!(motion.resume(aircraft, std::iter::empty()));
    motion
}

#[test]
fn taxi_reaches_leg_speed_then_brakes_smoothly_to_the_final_anchor() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Main),
        anchor("B", 600.0, 0.0, AnchorSpeedClass::Main),
        anchor("C", 1200.0, 0.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog);
    let mut max_main: f32 = 0.0;
    let mut max_standard: f32 = 0.0;
    for _ in 0..250 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
        if aircraft.active_ground_route.first() == Some(&catalog[1].id) {
            max_main = max_main.max(aircraft.ground_speed_kt);
        } else {
            max_standard = max_standard.max(aircraft.ground_speed_kt);
        }
    }
    assert_eq!(max_main, 30.0);
    assert_eq!(max_standard, 15.0);
    assert_eq!(aircraft.ground_speed_kt, 0.0);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert_eq!(aircraft.lon_deg, catalog[2].lon_deg);
    assert!(aircraft.active_ground_route.is_empty());
}

#[test]
fn taxi_from_a_non_anchor_position_caps_the_first_leg_at_standard_speed() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Main),
        anchor("B", 400.0, 0.0, AnchorSpeedClass::Main),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    aircraft.lon_deg += 2.0 / METRES_PER_DEGREE;
    let mut motion = taxi(&mut aircraft, &catalog);
    for _ in 0..20 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    assert_eq!(aircraft.ground_speed_kt, 15.0);
    assert_eq!(aircraft.active_ground_leg_speed_kt, Some(15));
}

#[test]
fn taxi_preserves_authoritative_active_leg_speed_after_leaving_origin_anchor() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Main),
        anchor("B", 200.0, 0.0, AnchorSpeedClass::Main),
        anchor("C", 350.0, 0.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog);
    assert_eq!(aircraft.active_ground_leg_speed_kt, Some(30));

    // After stepping off origin anchor A, active leg A -> B keeps authoritative 30 kt.
    tick(&mut motion, &mut aircraft, &catalog, &[]);
    assert!(aircraft.lon_deg > catalog[0].lon_deg);
    assert_eq!(aircraft.active_ground_route.len(), 2);
    assert_eq!(aircraft.active_ground_leg_speed_kt, Some(30));

    // Advance until B is reached and drained; next leg B (Main) -> C (Standard) switches to 15 kt.
    for _ in 0..40 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
        if aircraft.active_ground_route.len() == 1 {
            break;
        }
    }
    assert_eq!(aircraft.active_ground_route.len(), 1);
    assert_eq!(aircraft.active_ground_leg_speed_kt, Some(15));

    // Advance to final anchor C; authoritative leg speed clears when route finishes.
    for _ in 0..40 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
        if aircraft.active_ground_route.is_empty() {
            break;
        }
    }
    assert!(aircraft.active_ground_route.is_empty());
    assert_eq!(aircraft.active_ground_leg_speed_kt, None);
}

#[test]
fn taxi_follows_a_tight_fillet_at_ten_knots_without_visiting_the_sharp_vertex() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Main),
        anchor("B", 300.0, 0.0, AnchorSpeedClass::Main),
        anchor("C", 300.0, 300.0, AnchorSpeedClass::Main),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog);
    let mut arc_ticks = 0;
    for _ in 0..100 {
        let heading = aircraft.heading_deg;
        tick(&mut motion, &mut aircraft, &catalog, &[]);
        let x = aircraft.lon_deg * METRES_PER_DEGREE;
        let y = aircraft.lat_deg * METRES_PER_DEGREE;
        assert!((x - 300.0).hypot(y) > 7.0);
        if x > 280.01 && y > 0.01 && y < 19.99 {
            arc_ticks += 1;
            assert!((aircraft.ground_speed_kt - 10.0).abs() < 0.001);
            assert!((aircraft.heading_deg - heading).abs() < 21.0);
            assert!(((x - 280.0).hypot(y - 20.0) - 20.0).abs() < 0.03);
        }
    }
    assert!(arc_ticks >= 5);
    assert_eq!(aircraft.lat_deg, catalog[2].lat_deg);
}

#[test]
fn pushback_tows_tail_first_through_a_rounded_corner_before_completing() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("P", -55.0, -50.0, AnchorSpeedClass::Standard),
    ];
    for with_startup in [false, true] {
        let mut aircraft = aircraft_at(&catalog[0]);
        aircraft.ground_state = GroundState::Pushback;
        aircraft.movement_mode = MovementMode::Pushback;
        aircraft.heading_deg = 0.0;
        aircraft.active_pushback = Some(PushbackPlan {
            anchor_id: GroundAnchorId::new("p"),
            facing_deg: 90,
            with_startup,
        });
        let mut motion = AircraftMotion::default();
        let mut reached_cruise = false;
        let mut saw_stand_leg = false;
        let mut saw_turn = false;
        let mut saw_taxilane_leg = false;
        for _ in 0..80 {
            let previous = aircraft.ground_speed_kt;
            let heading = aircraft.heading_deg;
            let before = (aircraft.lon_deg, aircraft.lat_deg);
            tick(&mut motion, &mut aircraft, &catalog, &[]);
            let east = (aircraft.lon_deg - before.0) * METRES_PER_DEGREE;
            let north = (aircraft.lat_deg - before.1) * METRES_PER_DEGREE;
            let heading_rad = f64::from(aircraft.heading_deg).to_radians();
            let travel = east.hypot(north);
            if travel > 0.0001 {
                assert!(east * heading_rad.sin() + north * heading_rad.cos() < -0.98 * travel);
                assert!(aircraft.lat_deg <= before.1 + 1e-12);
                assert!(aircraft.lon_deg <= before.0 + 1e-12);
            }
            let delta = aircraft.heading_deg - heading;
            assert!((-0.001..=15.0).contains(&delta));
            assert!((previous - aircraft.ground_speed_kt).abs() <= 2.0001);
            assert!(aircraft.ground_speed_kt <= 7.5);
            reached_cruise |= aircraft.ground_speed_kt == 4.0;
            let x = aircraft.lon_deg * METRES_PER_DEGREE;
            let y = aircraft.lat_deg * METRES_PER_DEGREE;
            saw_stand_leg |= x.abs() < 0.001 && y < -10.0;
            saw_turn |= x < -0.1 && y > -49.9 && (1.0..89.0).contains(&aircraft.heading_deg);
            saw_taxilane_leg |= x < -30.0 && (y + 50.0).abs() < 0.001;
        }
        assert!(reached_cruise);
        assert!(saw_stand_leg && saw_turn && saw_taxilane_leg);
        assert_eq!(aircraft.lon_deg, catalog[1].lon_deg);
        assert_eq!(aircraft.lat_deg, catalog[1].lat_deg);
        assert_eq!(aircraft.heading_deg, 90.0);
        assert_eq!(aircraft.ground_speed_kt, 0.0);
        assert_eq!(aircraft.movement_mode, MovementMode::Holding);
        assert!(aircraft.active_pushback.is_none());
        assert_eq!(
            aircraft.ground_state,
            if with_startup {
                GroundState::Startup
            } else {
                GroundState::Pushback
            }
        );
    }
}

#[test]
fn pushback_preserves_the_nose_heading_on_a_straight_reverse_leg() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("P", 0.0, 40.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    aircraft.ground_state = GroundState::Pushback;
    aircraft.movement_mode = MovementMode::Pushback;
    aircraft.heading_deg = 180.0;
    aircraft.active_pushback = Some(PushbackPlan {
        anchor_id: catalog[1].id.clone(),
        facing_deg: 180,
        with_startup: false,
    });
    let mut motion = AircraftMotion::default();
    for _ in 0..40 {
        let previous_lat = aircraft.lat_deg;
        tick(&mut motion, &mut aircraft, &catalog, &[]);
        assert_eq!(aircraft.heading_deg, 180.0);
        assert!(aircraft.lat_deg >= previous_lat);
        assert!(aircraft.lon_deg.abs() < 1e-12);
        assert!(aircraft.ground_speed_kt <= 7.5);
    }
    assert_eq!(aircraft.lat_deg, catalog[1].lat_deg);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
}

#[test]
fn start_pushback_rebuilds_trajectory_when_plan_changes() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("P1", 0.0, 40.0, AnchorSpeedClass::Standard),
        anchor("P2", 0.0, 70.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    aircraft.ground_state = GroundState::Pushback;
    aircraft.heading_deg = 180.0;
    let mut motion = AircraftMotion::default();
    motion.start_pushback(
        &mut aircraft,
        &catalog[1],
        PushbackPlan {
            anchor_id: catalog[1].id.clone(),
            facing_deg: 180,
            with_startup: false,
        },
    );
    for _ in 0..3 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }

    aircraft.active_pushback = Some(PushbackPlan {
        anchor_id: catalog[2].id.clone(),
        facing_deg: 180,
        with_startup: true,
    });
    for _ in 0..60 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    assert_eq!(aircraft.lat_deg, catalog[2].lat_deg);
    assert_eq!(aircraft.lon_deg, catalog[2].lon_deg);
    assert_eq!(aircraft.heading_deg, 180.0);
    assert_eq!(aircraft.ground_state, GroundState::Startup);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert!(aircraft.active_pushback.is_none());
}

#[test]
fn pushback_to_an_anchor_directly_behind_curves_tail_first_for_both_facings() {
    for (facing_deg, side) in [(90, 1.0), (270, -1.0)] {
        let track = reverse_tow_track(180.0, [0.0, 56.0], facing_deg);
        assert!(track.iter().any(|[east, _]| side * east > 2.0));
        let [east_before, north_before] = track[track.len() - 2];
        assert!(east_before * side > 0.0);
        assert!((north_before - 56.0).abs() < east_before.abs() * 0.1);
    }
}

#[test]
fn pushback_to_an_offset_anchor_approaches_tail_first_from_the_requested_side() {
    let track = reverse_tow_track(0.0, [-55.0, -50.0], 270);
    let [east_before, north_before] = track[track.len() - 2];
    assert!(east_before < -55.0);
    assert!((north_before + 50.0).abs() < (-55.0 - east_before) * 0.1);
}

fn reverse_tow_track(
    heading: f32,
    [target_east, target_north]: [f64; 2],
    facing_deg: u16,
) -> Vec<[f64; 2]> {
    let catalog = [
        anchor("STAND-101", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor(
            "PB-101",
            target_east,
            target_north,
            AnchorSpeedClass::Standard,
        ),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    aircraft.ground_state = GroundState::Pushback;
    aircraft.heading_deg = heading;
    let mut motion = AircraftMotion::default();
    motion.start_pushback(
        &mut aircraft,
        &catalog[1],
        PushbackPlan {
            anchor_id: catalog[1].id.clone(),
            facing_deg,
            with_startup: false,
        },
    );
    let mut track = vec![[0.0; 2]];
    let mut previous_heading = heading;
    for _ in 0..100 {
        assert!(tick(&mut motion, &mut aircraft, &catalog, &[]));
        let point = [
            aircraft.lon_deg * METRES_PER_DEGREE,
            aircraft.lat_deg * METRES_PER_DEGREE,
        ];
        let [east, north] = track[track.len() - 1];
        let [dx, dy] = [point[0] - east, point[1] - north];
        let travel = dx.hypot(dy);
        let nose = f64::from(aircraft.heading_deg).to_radians();
        if travel > 0.00001 {
            assert!(
                dx * nose.sin() + dy * nose.cos() < -0.98 * travel,
                "tow track must follow the tail at position {point:?}, heading {}",
                aircraft.heading_deg
            );
            track.push(point);
        }
        let turn = (aircraft.heading_deg - previous_heading + 180.0).rem_euclid(360.0) - 180.0;
        assert!(turn.abs() <= 12.0, "unexpected heading jump of {turn}°");
        assert!(aircraft.ground_speed_kt <= 7.5);
        previous_heading = aircraft.heading_deg;
        if aircraft.movement_mode == MovementMode::Holding {
            break;
        }
    }
    assert_eq!(aircraft.lat_deg, catalog[1].lat_deg);
    assert_eq!(aircraft.lon_deg, catalog[1].lon_deg);
    assert_eq!(aircraft.heading_deg, f32::from(facing_deg));
    assert_eq!(aircraft.ground_speed_kt, 0.0);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert!(aircraft.active_pushback.is_none());
    track
}

#[test]
fn stop_keeps_unvisited_anchors_and_live_replacement_preserves_speed() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("B", 450.0, 0.0, AnchorSpeedClass::Standard),
        anchor("C", 350.0, 100.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog);
    for _ in 0..10 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    motion.request_stop();
    let route = aircraft.active_ground_route.clone();
    for _ in 0..6 {
        let speed = aircraft.ground_speed_kt;
        tick(&mut motion, &mut aircraft, &catalog, &[]);
        assert!(aircraft.ground_speed_kt <= speed);
    }
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert_eq!(aircraft.active_ground_route, route);
    assert!(motion.resume(&mut aircraft, std::iter::empty()));
    assert!(tick(&mut motion, &mut aircraft, &catalog, &[]));
    assert_eq!(aircraft.ground_speed_kt, 2.5);

    let before = (aircraft.lat_deg, aircraft.lon_deg, aircraft.ground_speed_kt);
    motion.replace_route(&mut aircraft, &[&catalog[2]], &catalog);
    assert_eq!(
        (aircraft.lat_deg, aircraft.lon_deg, aircraft.ground_speed_kt),
        before
    );
    for _ in 0..100 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    assert_eq!(aircraft.lat_deg, catalog[2].lat_deg);
    assert_eq!(aircraft.lon_deg, catalog[2].lon_deg);
}

#[test]
fn short_live_route_replacement_stops_immediately_upon_reaching_target() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Main),
        anchor("B", 600.0, 0.0, AnchorSpeedClass::Main),
        anchor("SHORT", 160.0, 0.0, AnchorSpeedClass::Main),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog[..2]);
    for _ in 0..14 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    assert_eq!(aircraft.ground_speed_kt, 30.0);
    let current_x = aircraft.lon_deg * METRES_PER_DEGREE;
    assert!(current_x > 100.0 && current_x < 150.0);

    motion.replace_route(&mut aircraft, &[&catalog[2]], &catalog);
    for _ in 0..10 {
        let before = (aircraft.lat_deg, aircraft.lon_deg);
        if !motion.step(&mut aircraft, &catalog, std::iter::empty(), SIM_TICK_SECS) {
            break;
        }
        if (aircraft.lat_deg, aircraft.lon_deg) == before {
            assert_eq!(aircraft.ground_speed_kt, 0.0);
        }
        if aircraft.lon_deg == catalog[2].lon_deg {
            assert_eq!(aircraft.ground_speed_kt, 0.0);
            assert_eq!(aircraft.movement_mode, MovementMode::Holding);
        }
    }
    assert_eq!(aircraft.lon_deg, catalog[2].lon_deg);
    assert_eq!(aircraft.ground_speed_kt, 0.0);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert!(aircraft.active_ground_route.is_empty());
}

#[test]
fn clearing_a_moving_route_brakes_before_holding() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("B", 200.0, 0.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog);
    for _ in 0..6 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    motion.replace_route(&mut aircraft, &[], &catalog);
    assert!(aircraft.active_ground_route.is_empty());
    let cleared_at = aircraft.lon_deg;
    assert_eq!(aircraft.ground_speed_kt, 15.0);
    tick(&mut motion, &mut aircraft, &catalog, &[]);
    assert_eq!(aircraft.ground_speed_kt, 11.5);
    assert!(aircraft.lon_deg > cleared_at);
    for _ in 0..5 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert_eq!(aircraft.ground_speed_kt, 0.0);
    assert!(!motion.resume(&mut aircraft, std::iter::empty()));
}

#[test]
fn replacing_a_cleared_moving_route_before_stopping_continues_taxiing() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("B", 200.0, 0.0, AnchorSpeedClass::Standard),
        anchor("C", 400.0, 0.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog[..2]);
    for _ in 0..6 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    motion.replace_route(&mut aircraft, &[], &catalog);
    tick(&mut motion, &mut aircraft, &catalog, &[]);
    assert_eq!(aircraft.ground_speed_kt, 11.5);
    assert_eq!(aircraft.movement_mode, MovementMode::Taxiing);

    motion.replace_route(&mut aircraft, &[&catalog[2]], &catalog);
    tick(&mut motion, &mut aircraft, &catalog, &[]);
    assert_eq!(aircraft.ground_speed_kt, 14.0);
    for _ in 0..80 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    assert_eq!(aircraft.lon_deg, catalog[2].lon_deg);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert!(aircraft.active_ground_route.is_empty());
}

#[test]
fn replacing_a_route_clears_occupancy_auto_stop_flag() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("B", 150.0, 0.0, AnchorSpeedClass::Standard),
        anchor("C", 150.0, 100.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog[..2]);
    let blocker = aircraft_at(&catalog[1]);
    for _ in 0..40 {
        tick(
            &mut motion,
            &mut aircraft,
            &catalog,
            std::slice::from_ref(&blocker),
        );
    }
    assert!(aircraft.auto_stopped_for_occupancy);
    motion.replace_route(&mut aircraft, &[&catalog[2]], &catalog);
    assert!(!aircraft.auto_stopped_for_occupancy);
    assert!(motion.resume(
        &mut aircraft,
        std::iter::once(TrafficSnapshot::from(&blocker))
    ));
    for _ in 0..40 {
        tick(
            &mut motion,
            &mut aircraft,
            &catalog,
            std::slice::from_ref(&blocker),
        );
    }
    assert_eq!(aircraft.lat_deg, catalog[2].lat_deg);
    assert_eq!(aircraft.lon_deg, catalog[2].lon_deg);
}

#[test]
fn move_rejects_an_occupied_anchor_within_standoff_before_any_auto_stop() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("B", 25.0, 0.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let blocker = [aircraft_at(&catalog[1])];
    let mut motion = AircraftMotion::default();
    motion.replace_route(&mut aircraft, &[&catalog[1]], &catalog);
    let before = aircraft.clone();
    assert!(!before.auto_stopped_for_occupancy);

    assert!(!motion.resume(&mut aircraft, blocker.iter().map(TrafficSnapshot::from)));
    assert_eq!(aircraft, before);
    assert!(!tick(&mut motion, &mut aircraft, &catalog, &blocker));
    assert_eq!(aircraft, before);
}

#[test]
fn occupied_anchor_holds_thirty_five_metres_short_until_explicit_move() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Main),
        anchor("B", 350.0, 0.0, AnchorSpeedClass::Main),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog);
    let mut blocker = aircraft_at(&catalog[1]);
    blocker.lat_deg += 24.9 / METRES_PER_DEGREE;
    for _ in 0..50 {
        tick(
            &mut motion,
            &mut aircraft,
            &catalog,
            std::slice::from_ref(&blocker),
        );
    }
    let remaining_m = (catalog[1].lon_deg - aircraft.lon_deg) * METRES_PER_DEGREE;
    assert!((remaining_m - 35.0).abs() < 0.01, "{remaining_m} m");
    assert_eq!(aircraft.ground_speed_kt, 0.0);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert!(aircraft.auto_stopped_for_occupancy);
    assert_eq!(aircraft.active_ground_route, [catalog[1].id.clone()]);
    assert!(!motion.resume(
        &mut aircraft,
        std::iter::once(TrafficSnapshot::from(&blocker))
    ));
    assert!(!tick(&mut motion, &mut aircraft, &catalog, &[]));
    assert!(motion.resume(&mut aircraft, std::iter::empty()));
    assert!(!aircraft.auto_stopped_for_occupancy);
    for _ in 0..30 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
    }
    assert_eq!(aircraft.lon_deg, catalog[1].lon_deg);
    assert!(aircraft.active_ground_route.is_empty());
}

#[test]
fn taxi_ignores_airborne_moving_and_out_of_range_aircraft() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("B", 120.0, 0.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog);
    let mut airborne = aircraft_at(&catalog[1]);
    airborne.movement_mode = MovementMode::Airborne;
    let mut moving = aircraft_at(&catalog[1]);
    moving.ground_speed_kt = 0.11;
    let mut distant = aircraft_at(&catalog[1]);
    distant.lat_deg += 25.1 / METRES_PER_DEGREE;
    let others = [airborne, moving, distant];
    for _ in 0..35 {
        tick(&mut motion, &mut aircraft, &catalog, &others);
    }
    assert!(!aircraft.auto_stopped_for_occupancy);
    assert_eq!(aircraft.lon_deg, catalog[1].lon_deg);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
}

#[test]
fn in_place_pushback_alignment_keeps_heading_below_360_across_north() {
    let catalog = [anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard)];
    let mut aircraft = aircraft_at(&catalog[0]);
    aircraft.ground_state = GroundState::Pushback;
    aircraft.heading_deg = 12.0;
    let mut motion = AircraftMotion::default();
    motion.start_pushback(
        &mut aircraft,
        &catalog[0],
        PushbackPlan {
            anchor_id: catalog[0].id.clone(),
            facing_deg: 330,
            with_startup: false,
        },
    );
    for _ in 0..10 {
        tick(&mut motion, &mut aircraft, &catalog, &[]);
        assert!(
            (0.0..360.0).contains(&aircraft.heading_deg),
            "heading out of range: {}",
            aircraft.heading_deg
        );
    }
    assert_eq!(aircraft.heading_deg, 330.0);
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert!(aircraft.active_pushback.is_none());
}

#[test]
fn taxi_sanitizes_invalid_speed_and_shortened_route_without_panicking() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("B", 10.0, 0.0, AnchorSpeedClass::Standard),
        anchor("C", 20.0, 0.0, AnchorSpeedClass::Standard),
    ];
    let mut aircraft = aircraft_at(&catalog[0]);
    let mut motion = taxi(&mut aircraft, &catalog);
    aircraft.ground_speed_kt = -5.0;
    aircraft.active_ground_route.truncate(1);
    for _ in 0..30 {
        motion.step(&mut aircraft, &catalog, std::iter::empty(), SIM_TICK_SECS);
        assert!(aircraft.ground_speed_kt.is_finite() && aircraft.ground_speed_kt >= 0.0);
        assert!(aircraft.lat_deg.is_finite() && aircraft.lon_deg.is_finite());
        assert!(aircraft.heading_deg.is_finite());
    }
    assert_eq!(aircraft.movement_mode, MovementMode::Holding);
    assert_eq!(aircraft.lon_deg, catalog[2].lon_deg);
}

#[test]
fn flight_path_advances_across_legs_interpolating_altitude_and_heading() {
    let origin = anchor("O", 0.0, 0.0, AnchorSpeedClass::Standard);
    let mut aircraft = aircraft_at(&origin);
    aircraft.ground_state = GroundState::Flight;
    aircraft.movement_mode = MovementMode::Airborne;
    aircraft.altitude_ft = 1000.0;
    aircraft.heading_deg = 0.0;

    let wp1_lat = 100.0 / METRES_PER_DEGREE;
    let wp2_lon = 200.0 / METRES_PER_DEGREE;
    let path = FlightPath {
        points: vec![
            PathPoint {
                seq: 1,
                lat_deg: wp1_lat,
                lon_deg: 0.0,
                target_speed_kt: 140.0,
                target_altitude: TargetAltitude::MslFt { value_ft: 2000 },
            },
            PathPoint {
                seq: 2,
                lat_deg: wp1_lat,
                lon_deg: wp2_lon,
                target_speed_kt: 180.0,
                target_altitude: TargetAltitude::MslFt { value_ft: 3000 },
            },
        ],
        launched: true,
    };

    let mut motion = AircraftMotion::default();
    motion.start_flight_path(&aircraft, &path);
    assert!(motion.is_flight_path_active());

    // Tick 1: ~72 m north along leg 1 (heading 0°, climbing toward 2000 ft).
    assert!(motion.step(&mut aircraft, &[], std::iter::empty(), SIM_TICK_SECS));
    assert_eq!(aircraft.movement_mode, MovementMode::Airborne);
    assert_eq!(aircraft.ground_speed_kt, 140.0);
    assert_eq!(aircraft.air_speed_kt, Some(140.0));
    assert!((aircraft.heading_deg - 0.0).abs() < 0.1 || (aircraft.heading_deg - 360.0).abs() < 0.1);
    assert!(aircraft.altitude_ft > 1600.0 && aircraft.altitude_ft < 1900.0);
    assert!(motion.is_flight_path_active());

    // Remaining ticks finish leg 1 and turn east (90°) onto leg 2 until arrival at wp2.
    let mut saw_eastbound = false;
    for _ in 0..10 {
        if !motion.step(&mut aircraft, &[], std::iter::empty(), SIM_TICK_SECS) {
            break;
        }
        if (aircraft.heading_deg - 90.0).abs() < 0.5 {
            saw_eastbound = true;
        }
    }
    assert!(saw_eastbound);
    assert!(motion.is_idle());
    assert!(!motion.is_flight_path_active());
    assert_eq!(aircraft.lat_deg, wp1_lat);
    assert_eq!(aircraft.lon_deg, wp2_lon);
    assert_eq!(aircraft.altitude_ft, 3000.0);
    assert_eq!(aircraft.ground_speed_kt, 180.0);
    assert_eq!(aircraft.air_speed_kt, Some(180.0));

    // Subsequent ticks on idle motion emit no changes.
    assert!(!motion.step(&mut aircraft, &[], std::iter::empty(), SIM_TICK_SECS));
}

#[test]
fn flight_path_takes_the_short_leg_across_the_projection_seam() {
    let origin = anchor("O", 0.0, 0.0, AnchorSpeedClass::Standard);
    let mut aircraft = aircraft_at(&origin);
    let path = FlightPath {
        points: vec![
            PathPoint {
                seq: 1,
                lat_deg: 0.0,
                lon_deg: 179.999,
                target_speed_kt: 360.0,
                target_altitude: TargetAltitude::MslFt { value_ft: 1_000 },
            },
            PathPoint {
                seq: 2,
                lat_deg: 0.0,
                lon_deg: -179.999,
                target_speed_kt: 360.0,
                target_altitude: TargetAltitude::MslFt { value_ft: 1_000 },
            },
        ],
        launched: true,
    };
    let mut motion = AircraftMotion::default();
    motion.start_flight_path(&aircraft, &path);

    let first_leg_secs = path.points[0].lon_deg * METRES_PER_DEGREE / 185.2;
    motion.step(&mut aircraft, &[], std::iter::empty(), first_leg_secs + 0.5);
    assert!(aircraft.lon_deg > 179.999 && aircraft.lon_deg <= 180.0);
    assert_eq!(aircraft.heading_deg, 90.0);

    motion.step(&mut aircraft, &[], std::iter::empty(), SIM_TICK_SECS);
    assert_eq!(aircraft.lon_deg, -179.999);
    assert!(motion.is_idle());
}

#[test]
fn flight_path_handles_ground_altitude_and_empty_points_cleanly() {
    let origin = anchor("O", 0.0, 0.0, AnchorSpeedClass::Standard);
    let mut aircraft = aircraft_at(&origin);
    aircraft.ground_state = GroundState::Flight;
    aircraft.movement_mode = MovementMode::Airborne;
    aircraft.altitude_ft = 500.0;

    let empty = FlightPath {
        points: Vec::new(),
        launched: true,
    };
    let mut motion = AircraftMotion::default();
    motion.start_flight_path(&aircraft, &empty);
    assert!(motion.step(&mut aircraft, &[], std::iter::empty(), SIM_TICK_SECS));
    assert!(motion.is_idle());

    let to_gnd = FlightPath {
        points: vec![PathPoint {
            seq: 1,
            lat_deg: 20.0 / METRES_PER_DEGREE,
            lon_deg: 0.0,
            target_speed_kt: 100.0,
            target_altitude: TargetAltitude::Gnd,
        }],
        launched: true,
    };
    motion.start_flight_path(&aircraft, &to_gnd);
    assert!(motion.step(&mut aircraft, &[], std::iter::empty(), SIM_TICK_SECS));
    assert!(motion.is_idle());
    assert_eq!(aircraft.altitude_ft, 0.0);
    assert_eq!(aircraft.air_speed_kt, None);
    assert_eq!(aircraft.lat_deg, 20.0 / METRES_PER_DEGREE);
}
