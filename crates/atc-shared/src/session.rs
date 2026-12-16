use crate::aircraft::AircraftState;
use crate::ground::GroundAnchor;
use crate::ids::{AtcCallsign, PositionId, SectorId, SessionHash, SessionId, TrainerId};
use crate::pattern::{TrafficPatternDefinition, VfrReportingPoint};
use crate::role::StudentPositionType;
use crate::validation::is_valid_atc_callsign;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Transition altitude used when a scenario does not give one (field-relative feet under the
/// current no-weather baseline; MSL with field elevation is planned before Phase 7).
pub const DEFAULT_TRANSITION_ALTITUDE_FT: i32 = 4_000;

#[must_use]
pub const fn default_transition_altitude_ft() -> i32 {
    DEFAULT_TRANSITION_ALTITUDE_FT
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Draft,
    WaitingForStudent,
    Running,
    Paused,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Disconnected,
    Connected,
}

/// ATC station parsed from a sector package `[ATC]` section or synthesized fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtcPosition {
    pub callsign: AtcCallsign,
    pub frequency_mhz: String,
}

/// Static airport/sector catalogs attached to a session at creation time.
#[derive(Debug, Clone, Default)]
pub struct SessionCatalog {
    pub anchors: Vec<GroundAnchor>,
    pub atc_positions: Vec<AtcPosition>,
    pub traffic_patterns: Vec<TrafficPatternDefinition>,
    pub vfr_points: Vec<VfrReportingPoint>,
}

/// Standard airport fallback `[ATC]` positions synthesized when a sector package
/// defines no `[ATC]` entries.
#[must_use]
pub fn fallback_atc_positions(airport_icao: &str) -> Vec<AtcPosition> {
    let icao = airport_icao.trim().to_ascii_uppercase();
    if !is_valid_atc_callsign(&icao) {
        return Vec::new();
    }
    [
        ("DEL", "121.600"),
        ("GND", "121.900"),
        ("TWR", "118.100"),
        ("APP", "119.100"),
    ]
    .into_iter()
    .map(|(suffix, frequency_mhz)| AtcPosition {
        callsign: AtcCallsign::new(format!("{icao}_{suffix}")),
        frequency_mhz: frequency_mhz.to_owned(),
    })
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudentPosition {
    pub position_id: PositionId,
    pub position_type: StudentPositionType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_callsign: Option<AtcCallsign>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_mhz: Option<String>,
    pub occupied: bool,
    pub connection_state: ConnectionState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrainerInfo {
    pub trainer_id: TrainerId,
    pub connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: SessionId,
    pub name: String,
    pub session_hash: SessionHash,
    pub status: SessionStatus,
    pub student_position_type: Option<StudentPositionType>,
    pub student_connected: bool,
    pub connected_trainers: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionState {
    pub session_id: SessionId,
    pub name: String,
    pub session_hash: SessionHash,
    pub status: SessionStatus,
    pub sector_id: SectorId,
    pub sector_name: String,
    #[serde(default)]
    pub airport_icao: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub atc_positions: Vec<AtcPosition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traffic_patterns: Vec<TrafficPatternDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vfr_points: Vec<VfrReportingPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emulated_neighbors: Vec<AtcCallsign>,
    pub student_position: Option<StudentPosition>,
    pub trainers: Vec<TrainerInfo>,
    pub aircraft: Vec<AircraftState>,
    pub active_runway: String,
    pub metar: String,
    /// Altitude (ft) at and above which labels show a flight level.
    #[serde(default = "default_transition_altitude_ft")]
    pub transition_altitude_ft: i32,
    #[serde(with = "time::serde::rfc3339")]
    pub server_time: OffsetDateTime,
    pub revision: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_atc_positions_synthesizes_standard_airport_positions() {
        let positions = fallback_atc_positions(" zzxy ");
        let callsigns: Vec<_> = positions.iter().map(|p| p.callsign.as_str()).collect();
        assert_eq!(callsigns, ["ZZXY_DEL", "ZZXY_GND", "ZZXY_TWR", "ZZXY_APP"]);
        assert!(positions.iter().all(|p| !p.frequency_mhz.is_empty()));
        assert!(fallback_atc_positions("   ").is_empty());
        assert!(fallback_atc_positions("MY AIRPORT").is_empty());
    }
}
