//! Lightweight, runtime-free aircraft and anchor builders for unit and integration tests.

use crate::aircraft::{
    AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, PhysicalAircraftState,
    StudentAircraftState, WakeTurbulenceCategory,
};
use crate::ground::{AnchorCapability, AnchorSpeedClass, GroundAnchor};
use crate::ids::{AircraftId, GroundAnchorId};

/// Baseline parked IFR A320 at `(lat_deg, lon_deg)` facing north (`0.0°`).
///
/// Tests can override only the fields relevant to their scenario with `..base_aircraft(...)`.
#[must_use]
pub fn base_aircraft(id: &str, callsign: &str, lat_deg: f64, lon_deg: f64) -> AircraftState {
    AircraftState {
        aircraft_id: AircraftId::new(id),
        origin: AircraftOrigin::Scenario,
        callsign: callsign.to_owned(),
        aircraft_type: "A320".to_owned(),
        wake_turbulence: WakeTurbulenceCategory::Medium,
        flight_plan: FlightPlan {
            flight_rules: FlightRuleType::Ifr,
            departure_airfield: "UKBB".to_owned(),
            destination_airfield: "UKLL".to_owned(),
            alternate_airfield: None,
            cruise_altitude_ft: Some(36_000),
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState::parked_at(lat_deg, lon_deg, 0.0),
        student: StudentAircraftState::default(),
        draft_path: None,
        active_path: None,
        revision: 1,
    }
}

/// Build a [`GroundAnchor`] with [`AnchorSpeedClass::Main`] and the given capabilities.
#[must_use]
pub fn ground_anchor(
    id: &str,
    lat_deg: f64,
    lon_deg: f64,
    capabilities: Vec<AnchorCapability>,
) -> GroundAnchor {
    GroundAnchor {
        id: GroundAnchorId::new(id),
        lat_deg,
        lon_deg,
        speed_class: AnchorSpeedClass::Main,
        capabilities,
    }
}
