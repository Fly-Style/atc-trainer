use crate::aircraft::{
    AircraftOrigin, AircraftState, FlightPlan, MovementMode, PhysicalAircraftState, SquawkMode,
    StudentAircraftState, WakeTurbulenceCategory,
};
use crate::ground::GroundState;
use crate::ids::AircraftId;
use crate::role::StudentPositionType;
use crate::session::default_transition_altitude_ft;
use crate::validation::{is_valid_coordinates, is_valid_squawk, validate_scratchpad};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Lowest and highest transition altitude (ft) that a scenario can set.
pub const MIN_TRANSITION_ALTITUDE_FT: i32 = 1_000;
pub const MAX_TRANSITION_ALTITUDE_FT: i32 = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioFile {
    pub scenario_id: String,
    pub name: String,
    /// FIR sector manifest name (e.g., "UKBU"), matched case-insensitively.
    pub sector: String,
    /// Required target airport ICAO (e.g., "UKBB").
    pub airport: String,
    pub student_position_type: StudentPositionType,
    #[serde(default)]
    pub initial_active_runway: String,
    #[serde(default)]
    pub metar: String,
    /// Altitude (ft) at and above which labels show a flight level.
    #[serde(default = "default_transition_altitude_ft")]
    pub transition_altitude_ft: i32,
    #[serde(default)]
    pub aircraft: Vec<ScenarioAircraft>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioAircraft {
    pub aircraft_id: String,
    pub callsign: String,
    pub aircraft_type: String,
    pub wake_turbulence: WakeTurbulenceCategory,
    pub flight_plan: FlightPlan,
    pub physical: ScenarioPhysicalState,
    #[serde(default)]
    pub student: StudentAircraftState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioPhysicalState {
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub stand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    pub heading_deg: f32,
    #[serde(default)]
    pub altitude_ft: f32,
    #[serde(default)]
    pub ground_speed_kt: f32,
    #[serde(default)]
    pub air_speed_kt: Option<f32>,
    #[serde(default)]
    pub movement_mode: MovementMode,
    pub ground_state: GroundState,
    #[serde(default)]
    pub squawk_mode: SquawkMode,
    #[serde(default)]
    pub squawk_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedScenario {
    pub scenario_id: String,
    pub name: String,
    pub sector: String,
    pub airport_icao: String,
    pub student_position_type: StudentPositionType,
    pub initial_active_runway: String,
    pub metar: String,
    pub transition_altitude_ft: i32,
    pub aircraft: Vec<AircraftState>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StandLookupError {
    #[error("stand {stand:?} was not found")]
    NotFound { stand: String },
    #[error("stand {stand:?} is ambiguous ({count} matches); specify explicit lat/lon")]
    Ambiguous { stand: String, count: usize },
    #[error("stand {stand:?} cannot be resolved without local sector stand data; specify explicit lat/lon")]
    Unavailable { stand: String },
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum AnchorLookupError {
    #[error("anchor {anchor:?} was not found in the scenario airport's anchor file")]
    NotFound { anchor: String },
    #[error("anchor {anchor:?} cannot be resolved without local sector anchor data; specify explicit lat/lon")]
    Unavailable { anchor: String },
    #[error("anchor {anchor:?} cannot be resolved: {message}")]
    InvalidFile { anchor: String, message: String },
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ScenarioValidationError {
    #[error("scenario sector must not be empty")]
    EmptySector,
    #[error("scenario airport must not be empty")]
    EmptyAirport,
    #[error(
        "transition_altitude_ft {0} must be between {MIN_TRANSITION_ALTITUDE_FT} and {MAX_TRANSITION_ALTITUDE_FT}"
    )]
    InvalidTransitionAltitude(i32),
    #[error("duplicate aircraft_id {0:?}")]
    DuplicateAircraftId(String),
    #[error("aircraft {aircraft_id:?} has empty {field}")]
    EmptyField {
        aircraft_id: String,
        field: &'static str,
    },
    #[error(
        "aircraft {aircraft_id:?} must specify both lat and lon, a stand name, or an anchor ID"
    )]
    MissingLocation { aircraft_id: String },
    #[error("aircraft {aircraft_id:?} must use anchor without lat, lon, or stand")]
    ConflictingAnchorLocation { aircraft_id: String },
    #[error("aircraft {aircraft_id:?} specifies only one of lat/lon; provide both")]
    PartialCoordinates { aircraft_id: String },
    #[error("aircraft {aircraft_id:?} has invalid coordinates ({lat}, {lon})")]
    InvalidCoordinates {
        aircraft_id: String,
        lat: f64,
        lon: f64,
    },
    #[error("aircraft {aircraft_id:?} has invalid heading_deg {heading_deg}")]
    InvalidHeading {
        aircraft_id: String,
        heading_deg: f32,
    },
    #[error("aircraft {aircraft_id:?} has non-finite {field}")]
    NonFinitePhysicalValue {
        aircraft_id: String,
        field: &'static str,
    },
    #[error("aircraft {aircraft_id:?} has invalid {field} squawk {value:?}")]
    InvalidSquawk {
        aircraft_id: String,
        field: &'static str,
        value: String,
    },
    #[error("aircraft {aircraft_id:?} has invalid student scratchpad: {reason}")]
    InvalidScratchpad {
        aircraft_id: String,
        reason: &'static str,
    },
    #[error("aircraft {aircraft_id:?}: {source}")]
    StandLookup {
        aircraft_id: String,
        #[source]
        source: StandLookupError,
    },
    #[error("aircraft {aircraft_id:?}: {source}")]
    AnchorLookup {
        aircraft_id: String,
        #[source]
        source: AnchorLookupError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ScenarioLoadError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("toml parse error: {0}")]
    Toml(#[from] toml::de::Error),
}

impl ScenarioFile {
    pub fn from_toml_str(s: &str) -> Result<Self, ScenarioLoadError> {
        Ok(toml::from_str(s)?)
    }

    pub fn from_path(path: impl AsRef<std::path::Path>) -> Result<Self, ScenarioLoadError> {
        let s = std::fs::read_to_string(path)?;
        Self::from_toml_str(&s)
    }

    /// Resolve the initial aircraft state using WGS84 coordinates from the file or the supplied stand lookup.
    pub fn resolve(
        &self,
        resolve_stand: impl FnMut(&str) -> Result<(f64, f64), StandLookupError>,
    ) -> Result<ResolvedScenario, ScenarioValidationError> {
        self.resolve_with_anchors(resolve_stand, |anchor| {
            Err(AnchorLookupError::Unavailable {
                anchor: anchor.to_owned(),
            })
        })
    }

    /// Resolve anchor IDs against the instructor's local airport data before hosting.
    pub fn resolve_with_anchors(
        &self,
        mut resolve_stand: impl FnMut(&str) -> Result<(f64, f64), StandLookupError>,
        mut resolve_anchor: impl FnMut(&str) -> Result<(f64, f64), AnchorLookupError>,
    ) -> Result<ResolvedScenario, ScenarioValidationError> {
        let sector = self.sector.trim();
        let airport = self.airport.trim();
        if sector.is_empty() {
            return Err(ScenarioValidationError::EmptySector);
        }
        if airport.is_empty() {
            return Err(ScenarioValidationError::EmptyAirport);
        }
        if !(MIN_TRANSITION_ALTITUDE_FT..=MAX_TRANSITION_ALTITUDE_FT)
            .contains(&self.transition_altitude_ft)
        {
            return Err(ScenarioValidationError::InvalidTransitionAltitude(
                self.transition_altitude_ft,
            ));
        }

        let mut ids = HashSet::with_capacity(self.aircraft.len());
        let mut aircraft = Vec::with_capacity(self.aircraft.len());
        for entry in &self.aircraft {
            let id = entry.aircraft_id.trim();
            for (field, value) in [
                ("aircraft_id", id),
                ("callsign", entry.callsign.trim()),
                ("aircraft_type", entry.aircraft_type.trim()),
            ] {
                if value.is_empty() {
                    return Err(ScenarioValidationError::EmptyField {
                        aircraft_id: id.to_owned(),
                        field,
                    });
                }
            }
            if !ids.insert(id) {
                return Err(ScenarioValidationError::DuplicateAircraftId(id.to_owned()));
            }
            aircraft.push(entry.resolve(&mut resolve_stand, &mut resolve_anchor)?);
        }

        Ok(ResolvedScenario {
            scenario_id: self.scenario_id.clone(),
            name: self.name.clone(),
            sector: sector.to_owned(),
            airport_icao: airport.to_ascii_uppercase(),
            student_position_type: self.student_position_type,
            initial_active_runway: self.initial_active_runway.clone(),
            metar: self.metar.clone(),
            transition_altitude_ft: self.transition_altitude_ft,
            aircraft,
        })
    }
}

impl ScenarioAircraft {
    fn resolve(
        &self,
        resolve_stand: &mut impl FnMut(&str) -> Result<(f64, f64), StandLookupError>,
        resolve_anchor: &mut impl FnMut(&str) -> Result<(f64, f64), AnchorLookupError>,
    ) -> Result<AircraftState, ScenarioValidationError> {
        let aircraft_id = self.aircraft_id.trim();
        let physical = &self.physical;
        let heading = physical.heading_deg;
        if !(0.0..=360.0).contains(&heading) {
            return Err(ScenarioValidationError::InvalidHeading {
                aircraft_id: aircraft_id.to_owned(),
                heading_deg: heading,
            });
        }

        for (field, value) in [
            ("altitude_ft", Some(physical.altitude_ft)),
            ("ground_speed_kt", Some(physical.ground_speed_kt)),
            ("air_speed_kt", physical.air_speed_kt),
        ] {
            if value.is_some_and(|value| !value.is_finite()) {
                return Err(ScenarioValidationError::NonFinitePhysicalValue {
                    aircraft_id: aircraft_id.to_owned(),
                    field,
                });
            }
        }

        for (field, code) in [
            ("physical", &physical.squawk_code),
            ("student", &self.student.assigned_squawk),
        ] {
            if let Some(value) = code.as_ref().filter(|code| !is_valid_squawk(code)) {
                return Err(ScenarioValidationError::InvalidSquawk {
                    aircraft_id: aircraft_id.to_owned(),
                    field,
                    value: value.clone(),
                });
            }
        }

        let mut student = self.student.clone();
        if let Some(raw_scratchpad) = student.scratchpad.as_deref() {
            student.scratchpad = validate_scratchpad(raw_scratchpad).map_err(|reason| {
                ScenarioValidationError::InvalidScratchpad {
                    aircraft_id: aircraft_id.to_owned(),
                    reason,
                }
            })?;
        }

        let stand = physical
            .stand
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let (lat, lon) = match (physical.anchor.as_deref(), physical.lat, physical.lon) {
            (Some(anchor), None, None) if physical.stand.is_none() => {
                let anchor = anchor.trim();
                if anchor.is_empty() {
                    return Err(ScenarioValidationError::EmptyField {
                        aircraft_id: aircraft_id.to_owned(),
                        field: "anchor",
                    });
                }
                resolve_anchor(anchor).map_err(|source| ScenarioValidationError::AnchorLookup {
                    aircraft_id: aircraft_id.to_owned(),
                    source,
                })?
            }
            (Some(_), _, _) => {
                return Err(ScenarioValidationError::ConflictingAnchorLocation {
                    aircraft_id: aircraft_id.to_owned(),
                });
            }
            (None, Some(lat), Some(lon)) => (lat, lon),
            (None, None, None) => {
                let stand = stand.ok_or_else(|| ScenarioValidationError::MissingLocation {
                    aircraft_id: aircraft_id.to_owned(),
                })?;
                resolve_stand(stand).map_err(|source| ScenarioValidationError::StandLookup {
                    aircraft_id: aircraft_id.to_owned(),
                    source,
                })?
            }
            _ => {
                return Err(ScenarioValidationError::PartialCoordinates {
                    aircraft_id: aircraft_id.to_owned(),
                });
            }
        };
        if !is_valid_coordinates(lat, lon) {
            return Err(ScenarioValidationError::InvalidCoordinates {
                aircraft_id: aircraft_id.to_owned(),
                lat,
                lon,
            });
        }

        Ok(AircraftState {
            aircraft_id: AircraftId::new(aircraft_id),
            origin: AircraftOrigin::Scenario,
            callsign: self.callsign.clone(),
            aircraft_type: self.aircraft_type.clone(),
            wake_turbulence: self.wake_turbulence,
            flight_plan: self.flight_plan.clone(),
            physical: PhysicalAircraftState {
                lat_deg: lat,
                lon_deg: lon,
                heading_deg: heading.rem_euclid(360.0),
                altitude_ft: physical.altitude_ft,
                ground_speed_kt: physical.ground_speed_kt,
                air_speed_kt: physical.air_speed_kt,
                vertical_speed_fpm: 0.0,
                movement_mode: physical.movement_mode,
                squawk_mode: physical.squawk_mode,
                squawk_code: physical.squawk_code.clone(),
                stand_label: stand.map(str::to_owned),
                ground_state: physical.ground_state,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
            },
            student,
            draft_path: None,
            active_path: None,
            revision: 1,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aircraft::{LabelControlState, MovementMode, StudentStatus};

    const SAMPLE: &str = r#"
scenario_id = "ground"
name = "Ground"
sector = " UKBU "
airport = " ukbb "
student_position_type = "gnd"

[[aircraft]]
aircraft_id = "ac_001"
callsign = "AUI101"
aircraft_type = "A320"
wake_turbulence = "M"

[aircraft.flight_plan]
flight_rules = "ifr"
departure_airfield = "UKBB"
destination_airfield = "EGLL"

[aircraft.physical]
ground_state = "new"
lat = 50.34
lon = 30.89
stand = "1"
heading_deg = 360.0
squawk_code = "1200"

[aircraft.student]
label_control = "assumed"
status = "taxi_out"
assigned_squawk = "4123"
"#;

    fn parsed_sample() -> ScenarioFile {
        ScenarioFile::from_toml_str(SAMPLE).expect("Sample scenario should parse")
    }

    fn no_stand_lookup(_: &str) -> Result<(f64, f64), StandLookupError> {
        panic!("explicit coordinates should resolve without looking up stands")
    }

    #[test]
    fn scenario_requires_ground_state_and_resolves_it_independently_of_student_marks() {
        let missing = SAMPLE.replacen("ground_state = \"new\"\n", "", 1);
        let err = ScenarioFile::from_toml_str(&missing).unwrap_err();
        assert!(err.to_string().contains("missing field `ground_state`"));

        for (declaration, state) in [
            ("ground_state = \"new\"", GroundState::New),
            (
                "ground_state = \"arrived\"\nmovement_mode = \"holding\"",
                GroundState::Arrived,
            ),
            (
                "ground_state = \"flight\"\nmovement_mode = \"airborne\"\naltitude_ft = 3000",
                GroundState::Flight,
            ),
        ] {
            let scenario =
                ScenarioFile::from_toml_str(&SAMPLE.replacen("ground_state = \"new\"", declaration, 1))
                    .unwrap();
            let resolved = scenario.resolve(no_stand_lookup).unwrap();
            assert_eq!(resolved.aircraft[0].physical.ground_state, state);
            assert_eq!(resolved.aircraft[0].student, scenario.aircraft[0].student);
            assert!(resolved.aircraft[0].physical.active_ground_route.is_empty());
            assert!(resolved.aircraft[0].physical.draft_ground_route.is_empty());
            assert!(resolved.aircraft[0].physical.active_pushback.is_none());
            assert!(!resolved.aircraft[0].physical.auto_stopped_for_occupancy);
        }
    }

    #[test]
    fn resolves_explicit_coordinates_and_unique_stand() {
        let mut file = parsed_sample();
        let mut stand_only = file.aircraft[0].clone();
        stand_only.aircraft_id = "ac_002".into();
        stand_only.physical.lat = None;
        stand_only.physical.lon = None;
        stand_only.physical.stand = Some("100".into());
        file.aircraft.push(stand_only);

        let mut lookups = Vec::new();
        let resolved = file
            .resolve(|stand| {
                lookups.push(stand.to_owned());
                Ok((50.35, 30.90))
            })
            .unwrap();
        assert_eq!(lookups, ["100"]);
        assert_eq!(resolved.sector, "UKBU");
        assert_eq!(resolved.airport_icao, "UKBB");

        let location = |aircraft: &crate::aircraft::AircraftState| {
            let physical = &aircraft.physical;
            (
                physical.lat_deg,
                physical.lon_deg,
                physical.stand_label.clone(),
            )
        };
        assert_eq!(
            location(&resolved.aircraft[0]),
            (50.34, 30.89, Some("1".into()))
        );
        assert_eq!(
            location(&resolved.aircraft[1]),
            (50.35, 30.90, Some("100".into()))
        );
        assert_eq!(resolved.aircraft[0].physical.heading_deg, 0.0);
    }

    #[test]
    fn preserves_independent_physical_and_student_states() {
        let resolved = parsed_sample().resolve(no_stand_lookup).unwrap();
        let aircraft = &resolved.aircraft[0];
        assert_eq!(aircraft.physical.movement_mode, MovementMode::Parked);
        assert_eq!(aircraft.student.status, StudentStatus::TaxiOut);
        assert_eq!(aircraft.student.label_control, LabelControlState::Assumed);
        assert_eq!(aircraft.physical.squawk_code.as_deref(), Some("1200"));
        assert_eq!(aircraft.student.assigned_squawk.as_deref(), Some("4123"));
        assert_eq!(aircraft.flight_plan.destination_airfield, "EGLL");
    }

    #[test]
    fn rejects_empty_sector_airport_and_duplicate_aircraft_id() {
        let mut file = parsed_sample();
        file.sector = "  ".into();
        assert_eq!(
            file.resolve(no_stand_lookup),
            Err(ScenarioValidationError::EmptySector)
        );
        file.sector = "UKBU".into();
        file.airport.clear();
        assert_eq!(
            file.resolve(no_stand_lookup),
            Err(ScenarioValidationError::EmptyAirport)
        );
        file.airport = "UKBB".into();
        file.aircraft.push(file.aircraft[0].clone());
        assert_eq!(
            file.resolve(no_stand_lookup),
            Err(ScenarioValidationError::DuplicateAircraftId(
                "ac_001".into()
            ))
        );
    }

    #[test]
    fn transition_altitude_defaults_resolves_and_rejects_out_of_range_values() {
        let resolved = parsed_sample().resolve(no_stand_lookup).unwrap();
        assert_eq!(resolved.transition_altitude_ft, 4_000);

        let custom = SAMPLE.replacen(
            "student_position_type = \"gnd\"\n",
            "student_position_type = \"gnd\"\ntransition_altitude_ft = 6000\n",
            1,
        );
        let resolved = ScenarioFile::from_toml_str(&custom)
            .unwrap()
            .resolve(no_stand_lookup)
            .unwrap();
        assert_eq!(resolved.transition_altitude_ft, 6_000);

        for invalid in [0, 999, 20_001] {
            let mut file = parsed_sample();
            file.transition_altitude_ft = invalid;
            assert_eq!(
                file.resolve(no_stand_lookup).unwrap_err(),
                ScenarioValidationError::InvalidTransitionAltitude(invalid)
            );
        }
    }

    #[test]
    fn rejects_missing_and_partial_location() {
        for (lat, lon, expected) in [
            (
                None,
                None,
                ScenarioValidationError::MissingLocation {
                    aircraft_id: "ac_001".into(),
                },
            ),
            (
                Some(50.0),
                None,
                ScenarioValidationError::PartialCoordinates {
                    aircraft_id: "ac_001".into(),
                },
            ),
            (
                None,
                Some(30.0),
                ScenarioValidationError::PartialCoordinates {
                    aircraft_id: "ac_001".into(),
                },
            ),
        ] {
            let mut file = parsed_sample();
            file.aircraft[0].physical.lat = lat;
            file.aircraft[0].physical.lon = lon;
            if lat.is_none() && lon.is_none() {
                file.aircraft[0].physical.stand = Some("  ".into());
            }
            assert_eq!(file.resolve(no_stand_lookup), Err(expected));
        }
    }

    #[test]
    fn rejects_anchor_combined_with_coordinates_or_a_stand() {
        for (lat, lon, stand) in [
            (Some(50.34), Some(30.89), None),
            (Some(50.34), None, None),
            (None, None, Some("1")),
        ] {
            let mut file = parsed_sample();
            let physical = &mut file.aircraft[0].physical;
            physical.lat = lat;
            physical.lon = lon;
            physical.stand = stand.map(str::to_owned);
            physical.anchor = Some("HOLD-A".into());
            assert!(matches!(
                file.resolve(no_stand_lookup),
                Err(ScenarioValidationError::ConflictingAnchorLocation { .. })
            ));
        }
    }

    #[test]
    fn reports_unavailable_anchor_when_no_local_lookup_is_supplied() {
        let mut file = parsed_sample();
        let physical = &mut file.aircraft[0].physical;
        physical.lat = None;
        physical.lon = None;
        physical.stand = None;
        physical.anchor = Some("HOLD-A".into());
        assert_eq!(
            file.resolve(no_stand_lookup),
            Err(ScenarioValidationError::AnchorLookup {
                aircraft_id: "ac_001".into(),
                source: AnchorLookupError::Unavailable {
                    anchor: "HOLD-A".into(),
                },
            })
        );
    }

    #[test]
    fn reports_stand_lookup_failures_for_the_aircraft() {
        let mut file = parsed_sample();
        file.aircraft[0].physical.lat = None;
        file.aircraft[0].physical.lon = None;

        for error in [
            StandLookupError::NotFound { stand: "1".into() },
            StandLookupError::Ambiguous {
                stand: "1".into(),
                count: 2,
            },
        ] {
            assert_eq!(
                file.resolve(|_| Err(error.clone())),
                Err(ScenarioValidationError::StandLookup {
                    aircraft_id: "ac_001".into(),
                    source: error,
                })
            );
        }
        assert!(matches!(
            file.resolve(|_| Ok((90.1, 0.0))),
            Err(ScenarioValidationError::InvalidCoordinates { .. })
        ));
    }

    #[test]
    fn rejects_invalid_coordinates_and_heading() {
        for (lat, lon) in [
            (90.1, 0.0),
            (0.0, -180.1),
            (f64::NAN, 0.0),
            (0.0, f64::INFINITY),
        ] {
            let mut file = parsed_sample();
            let physical = &mut file.aircraft[0].physical;
            physical.lat = Some(lat);
            physical.lon = Some(lon);
            assert!(matches!(
                file.resolve(no_stand_lookup),
                Err(ScenarioValidationError::InvalidCoordinates { .. })
            ));
        }
        for heading in [-1.0, 360.1, f32::NAN, f32::INFINITY] {
            let mut file = parsed_sample();
            file.aircraft[0].physical.heading_deg = heading;
            assert!(matches!(
                file.resolve(no_stand_lookup),
                Err(ScenarioValidationError::InvalidHeading { .. })
            ));
        }
        assert!(ScenarioFile::from_toml_str(&SAMPLE.replace("heading_deg = 360.0", "")).is_err());
    }

    #[test]
    fn rejects_non_finite_values_that_cannot_be_sent_in_a_snapshot() {
        let file = ScenarioFile::from_toml_str(&SAMPLE.replace(
            "heading_deg = 360.0",
            "heading_deg = 360.0\nground_speed_kt = nan",
        ))
        .unwrap();
        assert!(matches!(
            file.resolve(no_stand_lookup),
            Err(ScenarioValidationError::NonFinitePhysicalValue {
                field: "ground_speed_kt",
                ..
            })
        ));
    }

    #[test]
    fn rejects_invalid_physical_and_assigned_squawks() {
        let mut file = parsed_sample();
        file.aircraft[0].physical.squawk_code = Some("1289".into());
        assert!(matches!(
            file.resolve(no_stand_lookup),
            Err(ScenarioValidationError::InvalidSquawk {
                field: "physical",
                ..
            })
        ));
        file.aircraft[0].physical.squawk_code = None;
        file.aircraft[0].student.assigned_squawk = Some("12A4".into());
        assert!(matches!(
            file.resolve(no_stand_lookup),
            Err(ScenarioValidationError::InvalidSquawk {
                field: "student",
                ..
            })
        ));
    }

    #[test]
    fn parses_and_resolves_checked_in_ground_scenarios() {
        let medium =
            ScenarioFile::from_toml_str(include_str!("../../../docs/scenario-gnd-36-medium.toml"))
                .unwrap()
                .resolve(no_stand_lookup)
                .unwrap();
        assert_eq!(medium.initial_active_runway, "36");
        assert_eq!(medium.aircraft.len(), 6);
        assert_eq!(medium.aircraft[1].callsign, "BTI201");

        let sample = ScenarioFile::from_toml_str(include_str!(
            "../../../docs/scenarios/ukbb-ground-sample.toml"
        ))
        .unwrap()
        .resolve(|stand| match stand {
            "100" => Ok((50.349, 30.906)),
            "102" => Ok((50.348, 30.906)),
            "104" => Ok((50.347, 30.906)),
            _ => Err(StandLookupError::NotFound {
                stand: stand.into(),
            }),
        })
        .unwrap();
        assert_eq!(sample.airport_icao, "UKBB");
        assert_eq!(sample.aircraft.len(), 6);
        assert_eq!(
            sample.aircraft[2].student.scratchpad.as_deref(),
            Some("HP B 36R")
        );
        assert_eq!(
            sample.aircraft[3].physical.stand_label.as_deref(),
            Some("1")
        );
        assert_eq!(
            sample.aircraft[4].physical.ground_state,
            GroundState::Arrived
        );
        assert_eq!(
            sample.aircraft[4].student.scratchpad.as_deref(),
            Some("STND 106")
        );
        assert_eq!(
            sample.aircraft[5].physical.ground_state,
            GroundState::Flight
        );

        let full =
            ScenarioFile::from_toml_str(include_str!("../../../docs/scenario-ukbb-gnd-36r.toml"))
                .unwrap()
                .resolve(no_stand_lookup)
                .unwrap();
        assert_eq!(full.airport_icao, "UKBB");
        assert_eq!(full.initial_active_runway, "36R");
        assert_eq!(full.aircraft.len(), 20);
        assert_eq!(full.aircraft[0].physical.stand_label.as_deref(), Some("1"));

        let minsk = ScenarioFile::from_toml_str(include_str!(
            "../../../docs/scenarios/umms-ground-sample.toml"
        ))
        .unwrap()
        .resolve(no_stand_lookup)
        .unwrap();
        assert_eq!(minsk.airport_icao, "UMMS");
    }

    #[test]
    fn parses_and_resolves_the_checked_in_tower_scenario() {
        let demo = ScenarioFile::from_toml_str(include_str!(
            "../../../docs/scenarios/ukbb-tower-sample.toml"
        ))
        .unwrap()
        .resolve_with_anchors(no_stand_lookup, |anchor| match anchor {
            "RWY-36R-TORA" => Ok((50.326_466, 30.903_933)),
            _ => Err(AnchorLookupError::NotFound {
                anchor: anchor.into(),
            }),
        })
        .unwrap();
        assert_eq!(demo.initial_active_runway, "36R");
        let states: Vec<_> = demo
            .aircraft
            .iter()
            .map(|aircraft| aircraft.physical.ground_state)
            .collect();
        assert_eq!(
            states,
            [
                GroundState::DepReady,
                GroundState::Flight,
                GroundState::Flight
            ]
        );

        let vfr_pattern = ScenarioFile::from_toml_str(include_str!(
            "../../../docs/scenarios/ukbb-vfr-pattern-sample.toml"
        ))
        .unwrap()
        .resolve_with_anchors(no_stand_lookup, |anchor| match anchor {
            "RWY-36L-TORA" => Ok((50.321_247_5, 30.879_337_5)),
            _ => Err(AnchorLookupError::NotFound {
                anchor: anchor.into(),
            }),
        })
        .unwrap();
        assert_eq!(vfr_pattern.initial_active_runway, "36L");
        assert_eq!(vfr_pattern.aircraft.len(), 3);
        assert_eq!(vfr_pattern.aircraft[0].flight_plan.cruise_altitude_ft, Some(1500));
        assert_eq!(vfr_pattern.aircraft[1].physical.altitude_ft, 1500.0);
        assert_eq!(vfr_pattern.aircraft[2].physical.altitude_ft, 2000.0);
    }
}
