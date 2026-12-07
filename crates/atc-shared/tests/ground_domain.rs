use atc_shared::{
    AnchorCapability, AnchorSpeedClass, CreateSessionRequest, GroundState, PushbackPlan,
    TrainerCommand, bounded_corner_fillet_polyline,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn assert_wire_roundtrip<T: DeserializeOwned + Serialize>(wire: Value) -> T {
    let value: T = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&value).unwrap(), wire);
    let toml = toml::to_string(&value).unwrap();
    let decoded: T = toml::from_str(&toml).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
    value
}

#[test]
fn ground_catalog_is_optional_and_roundtrips_with_heading_capabilities() {
    let without_catalog: CreateSessionRequest =
        serde_json::from_value(json!({"name": "Ground"})).unwrap();
    assert!(without_catalog.ground_anchors.is_empty());

    let request = assert_wire_roundtrip::<CreateSessionRequest>(json!({
        "name": "Ground",
        "sector_id": null,
        "sector_name": null,
        "airport_icao": "UKBB",
        "active_runway": null,
        "metar": null,
        "initial_aircraft": [],
        "ground_anchors": [{
            "id": "PB-101",
            "lat_deg": 50.33,
            "lon_deg": 30.89,
            "speed_class": "main",
            "capabilities": [
                {"kind": "taxi"},
                {"kind": "pushback_facing", "facing_deg": 0},
                {"kind": "pushback_facing", "facing_deg": 359}
            ]
        }]
    }));
    assert_eq!(request.ground_anchors[0].id.as_str(), "PB-101");
    assert_eq!(request.ground_anchors[0].speed_class.speed_kt(), 30.0);
    assert_eq!(AnchorSpeedClass::Standard.speed_kt(), 15.0);
    assert_eq!(
        request.ground_anchors[0].capabilities[2],
        AnchorCapability::PushbackFacing(359)
    );
    assert!(
        serde_json::from_value::<AnchorCapability>(
            json!({"kind": "pushback_facing", "facing_deg": 360})
        )
        .unwrap_err()
        .to_string()
        .contains("0..=359")
    );
}

#[test]
fn tora_and_tdz_capabilities_roundtrip_and_coexist_with_taxi_and_pushback() {
    let request = assert_wire_roundtrip::<CreateSessionRequest>(json!({
        "name": "Tower",
        "sector_id": null,
        "sector_name": null,
        "airport_icao": "UKBB",
        "active_runway": "36R",
        "metar": null,
        "initial_aircraft": [],
        "ground_anchors": [
            {
                "id": "RWY-36R-TORA",
                "lat_deg": 50.3246194444,
                "lon_deg": 30.9038333333,
                "speed_class": "main",
                "capabilities": [
                    {"kind": "taxi"},
                    {"kind": "tora"}
                ]
            },
            {
                "id": "RWY-36R-TDZ",
                "lat_deg": 50.3273144486,
                "lon_deg": 30.9040313268,
                "speed_class": "main",
                "capabilities": [
                    {"kind": "tdz"}
                ]
            },
            {
                "id": "MULTI",
                "lat_deg": 50.33,
                "lon_deg": 30.90,
                "speed_class": "standard",
                "capabilities": [
                    {"kind": "taxi"},
                    {"kind": "pushback_facing", "facing_deg": 180},
                    {"kind": "tora"},
                    {"kind": "tdz"}
                ]
            }
        ]
    }));
    assert_eq!(
        request.ground_anchors[0].capabilities,
        [AnchorCapability::Taxi, AnchorCapability::Tora]
    );
    assert_eq!(
        request.ground_anchors[1].capabilities,
        [AnchorCapability::Tdz]
    );
    assert_eq!(
        request.ground_anchors[2].capabilities,
        [
            AnchorCapability::Taxi,
            AnchorCapability::PushbackFacing(180),
            AnchorCapability::Tora,
            AnchorCapability::Tdz,
        ]
    );
    for invalid in [
        json!({"kind": "TORA"}),
        json!({"kind": "TDZ"}),
        json!({"kind": "tora_36r"}),
        json!({"kind": "tora", "facing_deg": 90}),
        json!({"kind": "tdz", "facing_deg": 90}),
    ] {
        assert!(
            serde_json::from_value::<AnchorCapability>(invalid.clone()).is_err(),
            "expected invalid capability payload to fail: {invalid}"
        );
    }
}

#[test]
fn ground_state_and_routes_roundtrip_as_physical_state() {
    for (state, name) in [
        (GroundState::New, "new"),
        (GroundState::Cleared, "cleared"),
        (GroundState::Pushback, "pushback"),
        (GroundState::Startup, "startup"),
        (GroundState::TaxiOut, "taxi_out"),
        (GroundState::DepReady, "dep_ready"),
        (GroundState::Arrived, "arrived"),
        (GroundState::TaxiIn, "taxi_in"),
        (GroundState::Shutdown, "shutdown"),
        (GroundState::Flight, "flight"),
    ] {
        let physical = assert_wire_roundtrip::<atc_shared::PhysicalAircraftState>(json!({
            "lat_deg": 50.33,
            "lon_deg": 30.89,
            "heading_deg": 180.0,
            "altitude_ft": 0.0,
            "ground_speed_kt": 0.0,
            "air_speed_kt": 0.0,
            "movement_mode": "holding",
            "squawk_mode": "standby",
            "squawk_code": "0421",
            "stand_label": "101",
            "ground_state": name,
            "active_ground_route": ["A", "B"],
            "draft_ground_route": ["C", "D"],
            "active_pushback": {
                "anchor_id": "PB-101",
                "facing_deg": 270,
                "with_startup": true
            },
            "auto_stopped_for_occupancy": true
        }));
        assert_eq!(physical.ground_state, state);
        assert_eq!(physical.active_ground_route[1].as_str(), "B");
        assert!(physical.auto_stopped_for_occupancy);
        assert_eq!(
            physical.active_pushback.unwrap(),
            PushbackPlan {
                anchor_id: "PB-101".into(),
                facing_deg: 270,
                with_startup: true,
            }
        );
    }
}

#[test]
fn ground_trainer_commands_roundtrip_with_flat_snake_case_tags() {
    for kind in [
        "mark_clearance_received",
        "approve_startup",
        "move_ground_aircraft",
        "stop_ground_aircraft",
        "mark_dep_ready",
        "mark_shutdown",
    ] {
        assert_wire_roundtrip::<TrainerCommand>(json!({"kind": kind, "aircraft_id": "ac_001"}));
    }
    assert_wire_roundtrip::<TrainerCommand>(json!({
        "kind": "set_ground_route", "aircraft_id": "ac_001", "anchor_ids": ["A", "B"]
    }));
    assert_wire_roundtrip::<TrainerCommand>(json!({
        "kind": "start_pushback", "aircraft_id": "ac_001", "anchor_id": "PB-101",
        "facing_deg": 359, "with_startup": true
    }));
}

#[test]
fn straight_and_degenerate_corners_keep_original_points() {
    for points in [
        [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]],
        [[0.0, 0.0], [10.0, 0.0], [20.0, 1.0]],
        [[0.0, 0.0], [10.0, 0.0], [0.0, 0.0]],
        [[0.0, 0.0], [0.0, 0.0], [0.0, 10.0]],
    ] {
        assert_eq!(bounded_corner_fillet_polyline(&points), points);
    }
}

#[test]
fn right_angle_fillet_is_tangent_and_respects_radius_and_trim_limits() {
    for (direction, length, radius) in [(1.0, 100.0, 20.0), (-1.0, 4.0, 1.4)] {
        let start = [-100.0, 0.0];
        let end = [0.0, direction * length];
        let rounded = bounded_corner_fillet_polyline(&[start, [0.0, 0.0], end]);
        assert_eq!(rounded.first(), Some(&start));
        assert_eq!(rounded.last(), Some(&end));
        assert!(rounded.len() > 4);
        let arc = &rounded[1..rounded.len() - 1];
        let trim = 0.35 * length;
        assert!((arc[0][0] + radius).abs() < 1e-9);
        assert!((arc[arc.len() - 1][1] - direction * radius).abs() < 1e-9);
        for &[x, y] in arc {
            assert!(x >= -trim - 1e-9 && direction * y <= trim + 1e-9);
            assert!(((x + radius).hypot(y - direction * radius) - radius).abs() < 1e-9);
        }
    }
}
