use atc_shared::AircraftState;
use serde_json::{Value, json};

fn parked_aircraft_wire() -> Value {
    json!({
        "aircraft_id": "ac_001",
        "origin": "scenario",
        "callsign": "AUI101",
        "aircraft_type": "B738",
        "wake_turbulence": "M",
        "flight_plan": {
            "flight_rules": "ifr",
            "departure_airfield": "UKBB",
            "destination_airfield": "EGLL"
        },
        "physical": {
            "lat_deg": 50.33,
            "lon_deg": 30.89,
            "heading_deg": 180.0,
            "altitude_ft": 0.0,
            "ground_speed_kt": 0.0,
            "movement_mode": "parked",
            "squawk_mode": "standby",
            "ground_state": "new"
        },
        "student": {},
        "revision": 1
    })
}

#[test]
fn parked_aircraft_omits_defaults_and_accepts_explicit_legacy_fields() {
    let compact = parked_aircraft_wire();
    let mut legacy = compact.clone();
    for (section, defaults) in [
        (
            "flight_plan",
            json!({
                "alternate_airfield": null, "cruise_altitude_ft": null, "route": "", "remarks": ""
            }),
        ),
        (
            "physical",
            json!({
                "air_speed_kt": null, "squawk_code": null, "stand_label": null,
                "active_ground_route": [], "draft_ground_route": [], "active_pushback": null,
                "auto_stopped_for_occupancy": false
            }),
        ),
        (
            "student",
            json!({
                "label_control": "free", "status": "none", "assigned_runway": null,
                "assigned_sid": null, "assigned_squawk": null, "assigned_altitude_ft": null
            }),
        ),
    ] {
        legacy[section]
            .as_object_mut()
            .unwrap()
            .extend(defaults.as_object().unwrap().clone());
    }
    legacy["draft_path"] = Value::Null;
    legacy["active_path"] = Value::Null;
    legacy["path_run_id"] = json!(0);

    let expected: AircraftState = serde_json::from_value(legacy).unwrap();
    assert_eq!(serde_json::to_value(&expected).unwrap(), compact);
    assert_eq!(
        serde_json::from_value::<AircraftState>(compact).unwrap(),
        expected
    );
}

#[test]
fn populated_aircraft_fields_remain_on_the_wire() {
    let mut wire = parked_aircraft_wire();
    wire["flight_plan"]["alternate_airfield"] = json!("EGKK");
    wire["flight_plan"]["cruise_altitude_ft"] = json!(30_000);
    wire["flight_plan"]["route"] = json!("DCT");
    wire["flight_plan"]["remarks"] = json!("TRAINING");
    wire["student"] = json!({
        "label_control": "assumed",
        "status": "cleared",
        "assigned_runway": "36R",
        "assigned_sid": "NORTH1B",
        "assigned_squawk": "0421",
        "assigned_altitude_ft": 0
    });
    wire["draft_path"] = json!({"points": [], "launched": false});
    wire["active_path"] = json!({"points": [], "launched": true});
    wire["path_run_id"] = json!(7);

    let decoded: AircraftState = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
}
