use atc_server::ground_sim::{GroundMotion, SIM_TICK_SECS};
use atc_shared::aircraft::{MovementMode, PhysicalAircraftState, SquawkMode};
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
        movement_mode: MovementMode::Holding,
        squawk_mode: SquawkMode::Standby,
        squawk_code: None,
        stand_label: None,
        ground_state: GroundState::TaxiOut,
        active_ground_route: Vec::new(),
        draft_ground_route: Vec::new(),
        active_pushback: None,
        auto_stopped_for_occupancy: false,
    }
}

fn tick(
    motion: &mut GroundMotion,
    aircraft: &mut PhysicalAircraftState,
    catalog: &[GroundAnchor],
    others: &[PhysicalAircraftState],
) -> bool {
    let before = aircraft.ground_speed_kt;
    let changed = motion.step(aircraft, catalog, others.iter(), SIM_TICK_SECS);
    let speed = aircraft.ground_speed_kt;
    assert!(speed.is_finite() && speed >= 0.0);
    assert!(speed - before <= 2.5001, "{before} → {speed} kt");
    assert!(before - speed <= 3.5001, "{before} → {speed} kt");
    changed
}

fn taxi(aircraft: &mut PhysicalAircraftState, catalog: &[GroundAnchor]) -> GroundMotion {
    let mut motion = GroundMotion::default();
    let route: Vec<_> = catalog[1..].iter().collect();
    motion.replace_route(aircraft, &route, catalog);
    assert!(motion.resume(aircraft, [].iter()));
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
fn pushback_brakes_and_turns_to_the_requested_heading_before_completing() {
    let catalog = [
        anchor("A", 0.0, 0.0, AnchorSpeedClass::Standard),
        anchor("P", -55.0, 0.0, AnchorSpeedClass::Standard),
    ];
    for with_startup in [false, true] {
        let mut aircraft = aircraft_at(&catalog[0]);
        aircraft.ground_state = GroundState::Pushback;
        aircraft.movement_mode = MovementMode::Pushback;
        aircraft.heading_deg = 350.0;
        aircraft.active_pushback = Some(PushbackPlan {
            anchor_id: GroundAnchorId::new("p"),
            facing_deg: 30,
            with_startup,
        });
        let mut motion = GroundMotion::default();
        let mut reached_cruise = false;
        for _ in 0..60 {
            let previous = aircraft.ground_speed_kt;
            let heading = aircraft.heading_deg;
            tick(&mut motion, &mut aircraft, &catalog, &[]);
            let delta = (aircraft.heading_deg - heading).rem_euclid(360.0);
            assert!(delta < 40.0);
            assert!((previous - aircraft.ground_speed_kt).abs() <= 2.0001);
            reached_cruise |= aircraft.ground_speed_kt == 4.0;
        }
        assert!(reached_cruise);
        assert_eq!(aircraft.lon_deg, catalog[1].lon_deg);
        assert_eq!(aircraft.heading_deg, 30.0);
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
    assert!(motion.resume(&mut aircraft, [].iter()));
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
    assert!(!motion.resume(&mut aircraft, [].iter()));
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
    assert!(!motion.resume(&mut aircraft, [&blocker].into_iter()));
    assert!(!tick(&mut motion, &mut aircraft, &catalog, &[]));
    assert!(motion.resume(&mut aircraft, [].iter()));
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
