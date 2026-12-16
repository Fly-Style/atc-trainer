use std::str::FromStr;

use crate::ground::{GroundState, PushbackPlan};
use crate::ids::{AircraftId, AtcCallsign, GroundAnchorId};
use crate::pattern::TrafficPatternState;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Error returned when an ICAO aircraft code does not match a built-in [`AircraftModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("unknown aircraft model")]
pub struct UnknownAircraftModel;

/// Real-world metric planform dimensions of a supported aircraft.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AircraftDimensions {
    pub length_m: f64,
    pub wingspan_m: f64,
}

impl AircraftDimensions {
    #[must_use]
    pub const fn max_extent_m(self) -> f64 {
        if self.length_m >= self.wingspan_m {
            self.length_m
        } else {
            self.wingspan_m
        }
    }
}

/// Supported aircraft models across the trainer domain.
///
/// Unlisted ICAO type codes map cleanly via [`From<WakeTurbulenceCategory>`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AircraftModel {
    /// Cessna 172 (`L`, 8.3 m × 11.0 m).
    C172,
    /// Boeing 737 family (`M`, 39.5 m × 35.8 m).
    B737,
    /// Airbus A320 family (`M`, 37.6 m × 35.8 m).
    A320,
    /// Boeing 777-300ER (`H`, 73.9 m × 64.8 m).
    B77W,
}

const ICAO_ALIASES: &[(&str, AircraftModel)] = &[
    ("C172", AircraftModel::C172),
    ("B737", AircraftModel::B737),
    ("B738", AircraftModel::B737),
    ("B38M", AircraftModel::B737),
    ("A320", AircraftModel::A320),
    ("A20N", AircraftModel::A320),
    ("B77W", AircraftModel::B77W),
];

impl FromStr for AircraftModel {
    type Err = UnknownAircraftModel;

    fn from_str(code: &str) -> Result<Self, Self::Err> {
        let trimmed = code.trim();
        ICAO_ALIASES
            .iter()
            .find_map(|&(alias, model)| trimmed.eq_ignore_ascii_case(alias).then_some(model))
            .ok_or(UnknownAircraftModel)
    }
}

impl From<WakeTurbulenceCategory> for AircraftModel {
    fn from(wake: WakeTurbulenceCategory) -> Self {
        match wake {
            WakeTurbulenceCategory::Light => Self::C172,
            WakeTurbulenceCategory::Medium => Self::A320,
            WakeTurbulenceCategory::Heavy | WakeTurbulenceCategory::Super => Self::B77W,
        }
    }
}

impl AircraftModel {
    /// Resolve an ICAO aircraft code into a supported model, falling back to its wake category.
    #[must_use]
    pub fn resolve(aircraft_type: &str, wake_turbulence: WakeTurbulenceCategory) -> Self {
        aircraft_type
            .parse()
            .unwrap_or_else(|_| Self::from(wake_turbulence))
    }

    /// Real-world length and wingspan in metres.
    #[must_use]
    pub const fn dimensions(self) -> AircraftDimensions {
        match self {
            Self::C172 => AircraftDimensions {
                length_m: 8.3,
                wingspan_m: 11.0,
            },
            Self::B737 => AircraftDimensions {
                length_m: 39.5,
                wingspan_m: 35.8,
            },
            Self::A320 => AircraftDimensions {
                length_m: 37.6,
                wingspan_m: 35.8,
            },
            Self::B77W => AircraftDimensions {
                length_m: 73.9,
                wingspan_m: 64.8,
            },
        }
    }

    /// Representative wake turbulence category for this aircraft model.
    #[must_use]
    pub const fn wake_category(self) -> WakeTurbulenceCategory {
        match self {
            Self::C172 => WakeTurbulenceCategory::Light,
            Self::B737 | Self::A320 => WakeTurbulenceCategory::Medium,
            Self::B77W => WakeTurbulenceCategory::Heavy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WakeTurbulenceCategory {
    #[serde(rename = "L", alias = "light", alias = "l")]
    Light,
    #[serde(rename = "M", alias = "medium", alias = "m")]
    Medium,
    #[serde(rename = "H", alias = "heavy", alias = "h")]
    Heavy,
    #[serde(rename = "J", alias = "super", alias = "j")]
    Super,
}

impl WakeTurbulenceCategory {
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::Light => "L",
            Self::Medium => "M",
            Self::Heavy => "H",
            Self::Super => "J",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlightRuleType {
    Vfr,
    Ifr,
}

/// Student-managed label control state (independent of physical movement).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelControlState {
    #[default]
    Free,
    Assumed,
    Transferred,
}

/// Student's single current informational status mark (independent of physical movement).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudentStatus {
    #[default]
    None,
    Cleared,
    Pushback,
    Startup,
    TaxiOut,
    DepReady,
    Lineup,
    Takeoff,
    TaxiIn,
    Parked,
}

impl StudentStatus {
    #[must_use]
    pub const fn short_label(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Cleared => Some("CLR"),
            Self::Pushback => Some("PUSH"),
            Self::Startup => Some("STUP"),
            Self::TaxiOut => Some("TXO"),
            Self::DepReady => Some("RDY"),
            Self::Lineup => Some("LNUP"),
            Self::Takeoff => Some("TKOF"),
            Self::TaxiIn => Some("TXI"),
            Self::Parked => Some("PRKD"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovementMode {
    #[default]
    Parked,
    Pushback,
    Taxiing,
    Holding,
    Lineup,
    TakeoffRoll,
    Airborne,
    LandingRoll,
    Vacating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SquawkMode {
    Off,
    #[default]
    Standby,
    Charlie,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AircraftOrigin {
    Scenario,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlightPlan {
    pub flight_rules: FlightRuleType,
    pub departure_airfield: String,
    pub destination_airfield: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate_airfield: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cruise_altitude_ft: Option<i32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub route: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remarks: String,
}

/// Authoritative physical/simulator state owned by the server and instructor controls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhysicalAircraftState {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub heading_deg: f32,
    pub altitude_ft: f32,
    pub ground_speed_kt: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_speed_kt: Option<f32>,
    /// Vertical speed in feet per minute: positive in a climb, negative in a descent.
    #[serde(default, skip_serializing_if = "is_default")]
    pub vertical_speed_fpm: f32,
    pub movement_mode: MovementMode,
    pub squawk_mode: SquawkMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub squawk_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stand_label: Option<String>,
    pub ground_state: GroundState,
    /// Ordered anchor IDs still to be traversed on the active route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_ground_route: Vec<GroundAnchorId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub draft_ground_route: Vec<GroundAnchorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_pushback: Option<PushbackPlan>,
    /// Authoritative target speed (kt) of the current active ground-route leg.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_ground_leg_speed_kt: Option<u8>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub auto_stopped_for_occupancy: bool,
    /// Instructor runway clearance that the server is flying, independent of student marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runway_clearance: Option<RunwayClearance>,
    /// Active VFR aerodrome traffic pattern state tracked by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic_pattern: Option<TrafficPatternState>,
    /// Active instructor airborne vectoring targets for IFR traffic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airborne_targets: Option<AirborneTargets>,
}

impl PhysicalAircraftState {
    /// Baseline stationary, parked aircraft state at the given position and true heading.
    #[must_use]
    pub fn parked_at(lat_deg: f64, lon_deg: f64, heading_deg: f32) -> Self {
        Self {
            lat_deg,
            lon_deg,
            heading_deg: heading_deg.rem_euclid(360.0),
            altitude_ft: 0.0,
            ground_speed_kt: 0.0,
            air_speed_kt: None,
            vertical_speed_fpm: 0.0,
            movement_mode: MovementMode::Parked,
            squawk_mode: SquawkMode::Standby,
            squawk_code: None,
            stand_label: None,
            ground_state: GroundState::New,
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

    /// On `BASE-TO-FINAL` without a landing clearance, the aircraft goes around at the `TDZ`.
    #[must_use]
    pub fn awaits_landing_clearance(&self) -> bool {
        self.runway_clearance.is_none()
            && self
                .traffic_pattern
                .as_ref()
                .is_some_and(TrafficPatternState::can_accept_landing)
    }
}

/// Turn direction preference when maneuvering toward a target heading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnDirection {
    /// Turn along the shortest angular arc (`(-180°, 180°]`).
    #[default]
    Shortest,
    /// Force a counter-clockwise (left) turn toward the target heading.
    Left,
    /// Force a clockwise (right) turn toward the target heading.
    Right,
}

/// Active instructor airborne vectoring targets on an IFR aircraft.
///
/// Owned exclusively by authoritative server/instructor state and kept independent of student marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AirborneTargets {
    /// Commanded heading in degrees (`1..=360`, where `360` is north), if vectored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading_deg: Option<u16>,
    /// Turn direction preference for `heading_deg`.
    #[serde(default, skip_serializing_if = "is_default")]
    pub turn_direction: TurnDirection,
    /// Commanded MSL altitude in feet, if assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub altitude_ft: Option<i32>,
    /// Commanded True Airspeed in knots, or `None` when flying normal phase speed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_kt: Option<u16>,
}

/// Normalizes an aviation heading (`0..=360`) into `1..=360` (mapping `0` to `360`).
/// Returns `None` for values greater than `360`.
#[must_use]
pub const fn normalize_aviation_heading(heading_deg: u16) -> Option<u16> {
    if heading_deg > 360 {
        None
    } else if heading_deg == 0 {
        Some(360)
    } else {
        Some(heading_deg)
    }
}

/// Action that an aircraft on approach does at the `TDZ` anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandingOption {
    /// Touch down, stop on the runway and wait for an instructor taxi route.
    FullStop,
    /// Touch down and stop on the runway, ready for a new takeoff.
    StopAndGo,
    /// Touch down and climb out again.
    TouchAndGo,
    /// Fly over the runway without a touchdown and climb out again.
    LowPass,
}

/// Active instructor runway clearance on a runway designator such as `18L`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunwayClearance {
    /// Line-up, takeoff roll and departure climb until the aircraft leaves the tower view.
    Takeoff { runway: String },
    /// Approach to the runway `TDZ` anchor, then the selected landing option.
    Landing {
        runway: String,
        option: LandingOption,
    },
}

/// Maximum length of a student controller scratchpad (`RMK`), in Unicode scalar values.
pub const MAX_SCRATCHPAD_CHARS: usize = 8;

/// Pending artificial-neighbor transfer handshake on an aircraft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "direction", rename_all = "snake_case")]
pub enum PendingTransfer {
    /// Instructor (emulating an artificial neighbor) offered this aircraft to the student.
    Inbound { from_position: AtcCallsign },
    /// Student offered this assumed aircraft to an active artificial neighbor.
    Outbound { to_position: AtcCallsign },
}

/// Student-maintained informational marks and label control state (read-only to instructors).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StudentAircraftState {
    #[serde(default, skip_serializing_if = "is_default")]
    pub label_control: LabelControlState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_transfer: Option<PendingTransfer>,
    /// Artificial neighbor holding the aircraft after an accepted outbound transfer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transferred_to: Option<AtcCallsign>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub status: StudentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_runway: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_sid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_squawk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_altitude_ft: Option<i32>,
    /// Short free-text controller scratchpad (trimmed, max 8 Unicode scalar values, no control chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratchpad: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PathPoint {
    pub seq: u32,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub target_speed_kt: f32,
    pub target_altitude: TargetAltitude,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TargetAltitude {
    Gnd,
    MslFt { value_ft: i32 },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FlightPath {
    pub points: Vec<PathPoint>,
    pub launched: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AircraftState {
    pub aircraft_id: AircraftId,
    pub origin: AircraftOrigin,
    pub callsign: String,
    pub aircraft_type: String,
    pub wake_turbulence: WakeTurbulenceCategory,
    pub flight_plan: FlightPlan,
    pub physical: PhysicalAircraftState,
    pub student: StudentAircraftState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_path: Option<FlightPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_path: Option<FlightPath>,
    pub revision: u64,
}

impl AircraftState {
    #[must_use]
    pub fn model(&self) -> AircraftModel {
        AircraftModel::resolve(&self.aircraft_type, self.wake_turbulence)
    }

    /// The traffic pattern circuit is sized for light VFR aircraft only.
    #[must_use]
    pub fn can_fly_traffic_pattern(&self) -> bool {
        self.flight_plan.flight_rules == FlightRuleType::Vfr && self.model() == AircraftModel::C172
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_supported_icao_codes_case_insensitively() {
        let cases = [
            ("C172", WakeTurbulenceCategory::Light, AircraftModel::C172),
            ("c172", WakeTurbulenceCategory::Light, AircraftModel::C172),
            ("B737", WakeTurbulenceCategory::Medium, AircraftModel::B737),
            ("B738", WakeTurbulenceCategory::Medium, AircraftModel::B737),
            (
                " b38m ",
                WakeTurbulenceCategory::Medium,
                AircraftModel::B737,
            ),
            ("A320", WakeTurbulenceCategory::Medium, AircraftModel::A320),
            ("a20n", WakeTurbulenceCategory::Medium, AircraftModel::A320),
            ("B77W", WakeTurbulenceCategory::Heavy, AircraftModel::B77W),
        ];
        for (icao, wake, expected) in cases {
            assert_eq!(
                AircraftModel::resolve(icao, wake),
                expected,
                "unexpected model for {icao}"
            );
        }
    }

    #[test]
    fn resolves_unlisted_icao_codes_by_wake_turbulence_category() {
        assert_eq!(
            AircraftModel::resolve("PA28", WakeTurbulenceCategory::Light),
            AircraftModel::C172
        );
        assert_eq!(
            AircraftModel::resolve("E190", WakeTurbulenceCategory::Medium),
            AircraftModel::A320
        );
        assert_eq!(
            AircraftModel::resolve("A333", WakeTurbulenceCategory::Heavy),
            AircraftModel::B77W
        );
        assert_eq!(
            AircraftModel::resolve("A388", WakeTurbulenceCategory::Super),
            AircraftModel::B77W
        );
        assert!("UNKNOWN".parse::<AircraftModel>().is_err());
    }

    #[test]
    fn reports_exact_metric_dimensions_for_each_aircraft_model() {
        assert_eq!(
            AircraftModel::C172.dimensions(),
            AircraftDimensions {
                length_m: 8.3,
                wingspan_m: 11.0,
            }
        );
        assert_eq!(
            AircraftModel::B737.dimensions(),
            AircraftDimensions {
                length_m: 39.5,
                wingspan_m: 35.8,
            }
        );
        assert_eq!(
            AircraftModel::A320.dimensions(),
            AircraftDimensions {
                length_m: 37.6,
                wingspan_m: 35.8,
            }
        );
        assert_eq!(
            AircraftModel::B77W.dimensions(),
            AircraftDimensions {
                length_m: 73.9,
                wingspan_m: 64.8,
            }
        );
    }

    #[test]
    fn pending_transfer_and_transferred_to_roundtrip_and_default_cleanly() {
        let default_state: StudentAircraftState = serde_json::from_str("{}").unwrap();
        assert_eq!(default_state.pending_transfer, None);
        assert_eq!(default_state.transferred_to, None);
        assert_eq!(serde_json::to_string(&default_state).unwrap(), "{}");

        let inbound = PendingTransfer::Inbound {
            from_position: "UKBB_DEL".into(),
        };
        let wire = serde_json::to_value(&inbound).unwrap();
        assert_eq!(wire["direction"], "inbound");
        assert_eq!(wire["from_position"], "UKBB_DEL");
        assert_eq!(
            serde_json::from_value::<PendingTransfer>(wire).unwrap(),
            inbound
        );

        let outbound = PendingTransfer::Outbound {
            to_position: "UKBB_1_TWR".into(),
        };
        let wire = serde_json::to_value(&outbound).unwrap();
        assert_eq!(wire["direction"], "outbound");
        assert_eq!(wire["to_position"], "UKBB_1_TWR");
        assert_eq!(
            serde_json::from_value::<PendingTransfer>(wire).unwrap(),
            outbound
        );
    }

    #[test]
    fn student_status_roundtrips_on_wire_with_expected_short_labels() {
        let cases = [
            (StudentStatus::None, "none", None),
            (StudentStatus::Cleared, "cleared", Some("CLR")),
            (StudentStatus::Pushback, "pushback", Some("PUSH")),
            (StudentStatus::Startup, "startup", Some("STUP")),
            (StudentStatus::TaxiOut, "taxi_out", Some("TXO")),
            (StudentStatus::DepReady, "dep_ready", Some("RDY")),
            (StudentStatus::Lineup, "lineup", Some("LNUP")),
            (StudentStatus::Takeoff, "takeoff", Some("TKOF")),
            (StudentStatus::TaxiIn, "taxi_in", Some("TXI")),
            (StudentStatus::Parked, "parked", Some("PRKD")),
        ];
        for (status, expected_wire, expected_short) in cases {
            assert_eq!(status.short_label(), expected_short);
            let wire = serde_json::to_value(status).unwrap();
            assert_eq!(wire, serde_json::Value::String(expected_wire.into()));
            let decoded: StudentStatus = serde_json::from_value(wire).unwrap();
            assert_eq!(decoded, status);
        }
    }

    #[test]
    fn airborne_targets_and_heading_normalization_roundtrip_cleanly() {
        assert_eq!(normalize_aviation_heading(0), Some(360));
        assert_eq!(normalize_aviation_heading(1), Some(1));
        assert_eq!(normalize_aviation_heading(275), Some(275));
        assert_eq!(normalize_aviation_heading(360), Some(360));
        assert_eq!(normalize_aviation_heading(361), None);

        let default_targets: AirborneTargets = serde_json::from_str("{}").unwrap();
        assert_eq!(default_targets, AirborneTargets::default());
        assert_eq!(serde_json::to_string(&default_targets).unwrap(), "{}");

        let targets = AirborneTargets {
            heading_deg: Some(275),
            turn_direction: TurnDirection::Left,
            altitude_ft: Some(3_000),
            speed_kt: Some(180),
        };
        let wire = serde_json::to_value(targets).unwrap();
        assert_eq!(wire["heading_deg"], 275);
        assert_eq!(wire["turn_direction"], "left");
        assert_eq!(wire["altitude_ft"], 3_000);
        assert_eq!(wire["speed_kt"], 180);
        let decoded: AirborneTargets = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded, targets);
    }
}
