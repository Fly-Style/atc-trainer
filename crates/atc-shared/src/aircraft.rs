use crate::ground::{GroundState, PushbackPlan};
use crate::ids::{AircraftId, GroundAnchorId};
use serde::{Deserialize, Serialize};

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
    TaxiIn,
    Lineup,
    Takeoff,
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
            Self::TaxiIn => Some("TXI"),
            Self::Lineup => Some("LNUP"),
            Self::Takeoff => Some("TKOF"),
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
    #[serde(default)]
    pub alternate_airfield: Option<String>,
    #[serde(default)]
    pub cruise_altitude_ft: Option<i32>,
    #[serde(default)]
    pub route: String,
    #[serde(default)]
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
    #[serde(default)]
    pub air_speed_kt: Option<f32>,
    pub movement_mode: MovementMode,
    pub squawk_mode: SquawkMode,
    #[serde(default)]
    pub squawk_code: Option<String>,
    #[serde(default)]
    pub stand_label: Option<String>,
    pub ground_state: GroundState,
    /// Ordered anchor IDs still to be traversed on the active route.
    #[serde(default)]
    pub active_ground_route: Vec<GroundAnchorId>,
    #[serde(default)]
    pub draft_ground_route: Vec<GroundAnchorId>,
    #[serde(default)]
    pub active_pushback: Option<PushbackPlan>,
    #[serde(default)]
    pub auto_stopped_for_occupancy: bool,
}

/// Student-maintained informational marks and label control state (read-only to instructors).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StudentAircraftState {
    #[serde(default)]
    pub label_control: LabelControlState,
    #[serde(default)]
    pub status: StudentStatus,
    #[serde(default)]
    pub assigned_runway: Option<String>,
    #[serde(default)]
    pub assigned_sid: Option<String>,
    #[serde(default)]
    pub assigned_squawk: Option<String>,
    #[serde(default)]
    pub assigned_altitude_ft: Option<i32>,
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
    #[serde(default)]
    pub draft_path: Option<FlightPath>,
    #[serde(default)]
    pub active_path: Option<FlightPath>,
    #[serde(default)]
    pub path_run_id: u64,
    pub revision: u64,
}
