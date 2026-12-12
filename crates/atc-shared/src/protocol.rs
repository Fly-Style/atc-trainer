use crate::aircraft::{
    AircraftState, FlightPath, FlightPlan, LandingOption, MovementMode, SquawkMode, StudentStatus,
    TurnDirection, WakeTurbulenceCategory,
};
use crate::ground::{deserialize_facing_deg, GroundAnchor};
use crate::ids::{
    AircraftId, AtcCallsign, ConnectionId, GroundAnchorId, PositionId, SectorId, SessionHash,
    SessionId, StudentToken, TrainerId, TrainerToken,
};
use crate::pattern::{
    PatternDeparture, PatternDirection, PatternJoinMode, TrafficPatternDefinition,
    VfrReportingPoint,
};
use crate::role::{Role, StudentPositionType};
use crate::session::{AtcPosition, SessionState, SessionStatus, SessionSummary, StudentPosition};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

// ------------- HTTP DTOs -------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrainerLoginRequest {
    pub trainer_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrainerLoginResponse {
    pub trainer_token: TrainerToken,
    pub trainer_id: TrainerId,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSessionRequest {
    pub name: String,
    #[serde(default)]
    pub sector_id: Option<SectorId>,
    #[serde(default)]
    pub sector_name: Option<String>,
    #[serde(default)]
    pub airport_icao: Option<String>,
    #[serde(default)]
    pub active_runway: Option<String>,
    #[serde(default)]
    pub metar: Option<String>,
    #[serde(default)]
    pub initial_aircraft: Vec<AircraftState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ground_anchors: Vec<GroundAnchor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub atc_positions: Vec<AtcPosition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traffic_patterns: Vec<TrafficPatternDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vfr_points: Vec<VfrReportingPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSessionResponse {
    pub session: SessionSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateStudentPositionRequest {
    pub position_type: StudentPositionType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateStudentPositionResponse {
    pub position_id: PositionId,
    pub position_type: StudentPositionType,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinStudentRequest {
    pub session_hash: SessionHash,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinStudentResponse {
    pub student_token: StudentToken,
    pub session_id: SessionId,
    pub position_id: PositionId,
    pub position_type: StudentPositionType,
    pub sector_id: SectorId,
    pub sector_name: String,
    #[serde(default)]
    pub airport_icao: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartSessionRequest {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartSessionResponse {
    pub status: SessionStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: ApiErrorBody,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub code: String,
    pub message: String,
}

// ------------- WebSocket envelope -------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsEnvelope<T> {
    #[serde(rename = "type")]
    pub type_: String,
    pub message_id: String,
    pub session_id: SessionId,
    #[serde(with = "time::serde::rfc3339")]
    pub sent_at: OffsetDateTime,
    pub payload: T,
}

/// Borrowed WebSocket envelope for zero-allocation outbound serialization.
#[derive(Debug, Serialize)]
pub struct OutgoingWsEnvelope<'a, T: Serialize> {
    #[serde(rename = "type")]
    pub type_: &'static str,
    pub message_id: &'a str,
    pub session_id: &'a SessionId,
    #[serde(with = "time::serde::rfc3339")]
    pub sent_at: OffsetDateTime,
    pub payload: &'a T,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    Hello(HelloPayload),
    SessionState(Box<SessionState>),
    SessionUpdated(Box<SessionUpdatedPayload>),
    AircraftCreated(Box<AircraftEventPayload>),
    AircraftUpdated(Box<AircraftEventPayload>),
    AircraftRemoved(AircraftRemovedPayload),
    CommandRejected(CommandRejectedPayload),
    SystemNotice(SystemNoticePayload),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloPayload {
    pub connection_id: ConnectionId,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionUpdatedPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<SessionStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_runway: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub student_position: Option<StudentPosition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emulated_neighbors: Option<Vec<AtcCallsign>>,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AircraftEventPayload {
    pub aircraft: AircraftState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AircraftRemovedPayload {
    pub aircraft_id: AircraftId,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandRejectedPayload {
    pub correlation_id: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemNoticePayload {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientEvent {
    TrainerCommand(TrainerCommandEnvelope),
    StudentCommand(StudentCommandEnvelope),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrainerCommandEnvelope {
    pub correlation_id: String,
    pub command: TrainerCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnAircraftPayload {
    pub callsign: String,
    pub aircraft_type: String,
    pub wake_turbulence: WakeTurbulenceCategory,
    pub flight_plan: FlightPlan,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub heading_deg: f32,
    pub movement_mode: MovementMode,
    pub squawk_mode: SquawkMode,
    pub initial_path: Option<FlightPath>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrainerCommand {
    SpawnAircraft(Box<SpawnAircraftPayload>),
    RemoveAircraft {
        aircraft_id: AircraftId,
    },
    SetActiveRunway {
        runway: String,
    },
    SetSpeed {
        aircraft_id: AircraftId,
        target_speed_kt: f32,
    },
    SetPath {
        aircraft_id: AircraftId,
        path: FlightPath,
    },
    LaunchPath {
        aircraft_id: AircraftId,
    },
    MarkClearanceReceived {
        aircraft_id: AircraftId,
    },
    StartPushback {
        aircraft_id: AircraftId,
        anchor_id: GroundAnchorId,
        #[serde(deserialize_with = "deserialize_facing_deg")]
        facing_deg: u16,
        with_startup: bool,
    },
    ApproveStartup {
        aircraft_id: AircraftId,
    },
    SetGroundRoute {
        aircraft_id: AircraftId,
        anchor_ids: Vec<GroundAnchorId>,
    },
    MoveGroundAircraft {
        aircraft_id: AircraftId,
    },
    MarkDepReady {
        aircraft_id: AircraftId,
    },
    MarkShutdown {
        aircraft_id: AircraftId,
    },
    StopGroundAircraft {
        aircraft_id: AircraftId,
    },
    /// Line up and take off from a `TORA` anchor, or after a stop-and-go on the runway.
    Takeoff {
        aircraft_id: AircraftId,
    },
    /// Line up, take off from a `TORA` anchor (or after a stop-and-go), and automatically enter
    /// the runway's VFR traffic pattern (turning crosswind/downwind after 500 ft and far threshold).
    TakeoffIntoPattern {
        aircraft_id: AircraftId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<PatternDirection>,
    },
    /// Join a runway's VFR traffic pattern while airborne (direct to leg, overhead, or via VFR point).
    JoinTrafficPattern {
        aircraft_id: AircraftId,
        runway: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<PatternDirection>,
        join: PatternJoinMode,
    },
    /// Continue flying the upwind course while on `UPWIND` until resumed.
    ExtendUpwind {
        aircraft_id: AircraftId,
    },
    /// Continue flying the downwind course while on `DOWNWIND` until resumed.
    ExtendDownwind {
        aircraft_id: AircraftId,
    },
    /// Execute continuous 360° left or right orbits on any pattern leg until resumed.
    OrbitPattern {
        aircraft_id: AircraftId,
        direction: PatternDirection,
    },
    /// Resume normal pattern sequencing from an orbit, extended upwind (`→ CROSSWIND`), or
    /// extended downwind (`→ BASE-TO-FINAL`).
    ResumePattern {
        aircraft_id: AircraftId,
    },
    /// Depart the active VFR traffic pattern on a commanded heading or toward a VFR reporting point.
    DepartTrafficPattern {
        aircraft_id: AircraftId,
        departure: PatternDeparture,
    },
    /// Fly an approach to a `TDZ` anchor and do the selected landing option there.
    Land {
        aircraft_id: AircraftId,
        anchor_id: GroundAnchorId,
        option: LandingOption,
    },
    TriggerGoAround {
        aircraft_id: AircraftId,
    },
    TriggerRejectedTakeoff {
        aircraft_id: AircraftId,
    },
    /// Assign a target heading (`1..=360`, with `0` normalized to `360`) and turn direction to an
    /// airborne IFR aircraft.
    AssignHeading {
        aircraft_id: AircraftId,
        heading_deg: u16,
        #[serde(default)]
        turn_direction: TurnDirection,
    },
    /// Assign a target MSL altitude in feet to an airborne IFR aircraft.
    AssignAltitude {
        aircraft_id: AircraftId,
        altitude_ft: i32,
    },
    /// Assign a target True Airspeed in knots to an airborne IFR aircraft, or resume normal phase
    /// speed when `speed_kt` is `None`.
    AssignSpeed {
        aircraft_id: AircraftId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speed_kt: Option<u16>,
    },
    PauseSession,
    ResumeSession,
    SetEmulatedNeighbors {
        positions: Vec<AtcCallsign>,
    },
    InitiateInboundTransfer {
        aircraft_id: AircraftId,
        from_position: AtcCallsign,
    },
    CancelInboundTransfer {
        aircraft_id: AircraftId,
    },
    AcceptOutboundTransfer {
        aircraft_id: AircraftId,
    },
    RejectOutboundTransfer {
        aircraft_id: AircraftId,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudentCommandEnvelope {
    pub correlation_id: String,
    pub command: StudentCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudentCommand {
    SelectPosition {
        callsign: AtcCallsign,
    },
    AssumeAircraft {
        aircraft_id: AircraftId,
    },
    ReleaseAircraft {
        aircraft_id: AircraftId,
    },
    UpdateAircraft {
        aircraft_id: AircraftId,
        changes: StudentAircraftChanges,
    },
    HandoffAircraft {
        aircraft_id: AircraftId,
    },
    AcceptTransfer {
        aircraft_id: AircraftId,
    },
    RejectTransfer {
        aircraft_id: AircraftId,
    },
    InitiateTransfer {
        aircraft_id: AircraftId,
        target_position: AtcCallsign,
    },
    CancelTransfer {
        aircraft_id: AircraftId,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StudentAircraftChanges {
    #[serde(default)]
    pub status: Option<StudentStatus>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_value"
    )]
    pub assigned_runway: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_value"
    )]
    pub assigned_sid: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_value"
    )]
    pub assigned_squawk: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_value"
    )]
    pub assigned_altitude_ft: Option<Option<i32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_value"
    )]
    pub scratchpad: Option<Option<String>>,
}

// A missing field leaves the value alone. A present null clears it.
#[expect(
    clippy::option_option,
    reason = "JSON patch distinguishes omitted fields (None) from explicit nulls (Some(None))"
)]
fn present_value<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aircraft::FlightRuleType;

    #[test]
    fn student_changes_distinguish_clearing_from_leaving_a_field_alone() {
        let changes: StudentAircraftChanges = serde_json::from_value(serde_json::json!({
            "assigned_runway": null,
            "assigned_squawk": "0421",
            "scratchpad": null,
        }))
        .unwrap();
        assert_eq!(changes.assigned_runway, Some(None));
        assert_eq!(changes.assigned_sid, None);
        assert_eq!(changes.assigned_squawk, Some(Some("0421".into())));
        assert_eq!(changes.scratchpad, Some(None));
        let wire = serde_json::to_value(changes).unwrap();
        assert_eq!(wire.get("assigned_runway"), Some(&serde_json::Value::Null));
        assert_eq!(wire.get("assigned_sid"), None);
        assert_eq!(wire.get("scratchpad"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn boxed_spawn_aircraft_preserves_flat_internally_tagged_wire_format() {
        let cmd = TrainerCommand::SpawnAircraft(Box::new(SpawnAircraftPayload {
            callsign: "AUI101".into(),
            aircraft_type: "A320".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: None,
                route: String::new(),
                remarks: String::new(),
            },
            lat_deg: 50.34,
            lon_deg: 30.89,
            heading_deg: 180.0,
            movement_mode: MovementMode::Parked,
            squawk_mode: SquawkMode::Standby,
            initial_path: None,
        }));
        let value = serde_json::to_value(&cmd).unwrap();
        assert_eq!(value["kind"], "spawn_aircraft");
        assert_eq!(value["callsign"], "AUI101");
        let roundtrip: TrainerCommand = serde_json::from_value(value).unwrap();
        assert!(matches!(roundtrip, TrainerCommand::SpawnAircraft(p) if p.callsign == "AUI101"));
    }

    #[test]
    fn transfer_and_position_commands_roundtrip_on_wire() {
        let student_cases = [
            (
                StudentCommand::SelectPosition {
                    callsign: "UKBB_GND".into(),
                },
                serde_json::json!({ "kind": "select_position", "callsign": "UKBB_GND" }),
            ),
            (
                StudentCommand::ReleaseAircraft {
                    aircraft_id: AircraftId::new("ac_1"),
                },
                serde_json::json!({ "kind": "release_aircraft", "aircraft_id": "ac_1" }),
            ),
            (
                StudentCommand::AcceptTransfer {
                    aircraft_id: AircraftId::new("ac_1"),
                },
                serde_json::json!({ "kind": "accept_transfer", "aircraft_id": "ac_1" }),
            ),
            (
                StudentCommand::RejectTransfer {
                    aircraft_id: AircraftId::new("ac_1"),
                },
                serde_json::json!({ "kind": "reject_transfer", "aircraft_id": "ac_1" }),
            ),
            (
                StudentCommand::InitiateTransfer {
                    aircraft_id: AircraftId::new("ac_1"),
                    target_position: "UKBB_1_TWR".into(),
                },
                serde_json::json!({
                    "kind": "initiate_transfer",
                    "aircraft_id": "ac_1",
                    "target_position": "UKBB_1_TWR",
                }),
            ),
            (
                StudentCommand::CancelTransfer {
                    aircraft_id: AircraftId::new("ac_1"),
                },
                serde_json::json!({ "kind": "cancel_transfer", "aircraft_id": "ac_1" }),
            ),
        ];
        for (cmd, expected_wire) in student_cases {
            let wire = serde_json::to_value(&cmd).unwrap();
            assert_eq!(wire, expected_wire);
            let decoded: StudentCommand = serde_json::from_value(wire).unwrap();
            assert_eq!(serde_json::to_value(&decoded).unwrap(), expected_wire);
        }

        let trainer_cases = [
            (
                TrainerCommand::SetEmulatedNeighbors {
                    positions: vec!["UKBB_DEL".into(), "UKBB_1_TWR".into()],
                },
                serde_json::json!({
                    "kind": "set_emulated_neighbors",
                    "positions": ["UKBB_DEL", "UKBB_1_TWR"],
                }),
            ),
            (
                TrainerCommand::InitiateInboundTransfer {
                    aircraft_id: AircraftId::new("ac_1"),
                    from_position: "UKBB_DEL".into(),
                },
                serde_json::json!({
                    "kind": "initiate_inbound_transfer",
                    "aircraft_id": "ac_1",
                    "from_position": "UKBB_DEL",
                }),
            ),
            (
                TrainerCommand::CancelInboundTransfer {
                    aircraft_id: AircraftId::new("ac_1"),
                },
                serde_json::json!({ "kind": "cancel_inbound_transfer", "aircraft_id": "ac_1" }),
            ),
            (
                TrainerCommand::AcceptOutboundTransfer {
                    aircraft_id: AircraftId::new("ac_1"),
                },
                serde_json::json!({ "kind": "accept_outbound_transfer", "aircraft_id": "ac_1" }),
            ),
            (
                TrainerCommand::RejectOutboundTransfer {
                    aircraft_id: AircraftId::new("ac_1"),
                },
                serde_json::json!({ "kind": "reject_outbound_transfer", "aircraft_id": "ac_1" }),
            ),
        ];
        for (cmd, expected_wire) in trainer_cases {
            let wire = serde_json::to_value(&cmd).unwrap();
            assert_eq!(wire, expected_wire);
            let decoded: TrainerCommand = serde_json::from_value(wire).unwrap();
            assert_eq!(serde_json::to_value(&decoded).unwrap(), expected_wire);
        }
    }

    #[test]
    fn session_updated_payload_omits_unset_deltas_and_preserves_empty_neighbors() {
        let payload = SessionUpdatedPayload {
            status: None,
            active_runway: None,
            student_position: None,
            emulated_neighbors: Some(Vec::new()),
            revision: 7,
        };
        let wire = serde_json::to_value(&payload).unwrap();
        assert_eq!(wire.get("status"), None);
        assert_eq!(wire.get("active_runway"), None);
        assert_eq!(wire.get("student_position"), None);
        assert_eq!(wire.get("emulated_neighbors"), Some(&serde_json::json!([])));
        let decoded: SessionUpdatedPayload = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded.emulated_neighbors, Some(Vec::new()));
        assert_eq!(decoded.revision, 7);
    }

    #[test]
    fn vfr_traffic_pattern_commands_roundtrip_on_wire() {
        use crate::pattern::{PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg};

        let cases = [
            TrainerCommand::TakeoffIntoPattern {
                aircraft_id: AircraftId::new("ac_1"),
                direction: None,
            },
            TrainerCommand::TakeoffIntoPattern {
                aircraft_id: AircraftId::new("ac_1"),
                direction: Some(PatternDirection::Right),
            },
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: AircraftId::new("ac_1"),
                runway: "36L".into(),
                direction: Some(PatternDirection::Left),
                join: PatternJoinMode::ViaVfrPoint {
                    point_name: "BRAVO".into(),
                    target_leg: PatternLeg::Downwind,
                },
            },
            TrainerCommand::JoinTrafficPattern {
                aircraft_id: AircraftId::new("ac_1"),
                runway: "18R".into(),
                direction: None,
                join: PatternJoinMode::Overhead,
            },
            TrainerCommand::ExtendUpwind {
                aircraft_id: AircraftId::new("ac_1"),
            },
            TrainerCommand::ExtendDownwind {
                aircraft_id: AircraftId::new("ac_1"),
            },
            TrainerCommand::OrbitPattern {
                aircraft_id: AircraftId::new("ac_1"),
                direction: PatternDirection::Left,
            },
            TrainerCommand::ResumePattern {
                aircraft_id: AircraftId::new("ac_1"),
            },
            TrainerCommand::DepartTrafficPattern {
                aircraft_id: AircraftId::new("ac_1"),
                departure: PatternDeparture::Heading { heading_deg: 270.0 },
            },
            TrainerCommand::DepartTrafficPattern {
                aircraft_id: AircraftId::new("ac_1"),
                departure: PatternDeparture::ViaVfrPoint {
                    point_name: "ALPHA".into(),
                },
            },
        ];

        for cmd in cases {
            let wire = serde_json::to_value(&cmd).unwrap();
            let decoded: TrainerCommand = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);
        }
    }

    #[test]
    fn airborne_vectoring_commands_roundtrip_on_wire() {
        let cases = [
            TrainerCommand::AssignHeading {
                aircraft_id: AircraftId::new("ac_1"),
                heading_deg: 275,
                turn_direction: TurnDirection::Left,
            },
            TrainerCommand::AssignHeading {
                aircraft_id: AircraftId::new("ac_1"),
                heading_deg: 360,
                turn_direction: TurnDirection::Shortest,
            },
            TrainerCommand::AssignAltitude {
                aircraft_id: AircraftId::new("ac_1"),
                altitude_ft: 3_000,
            },
            TrainerCommand::AssignSpeed {
                aircraft_id: AircraftId::new("ac_1"),
                speed_kt: Some(180),
            },
            TrainerCommand::AssignSpeed {
                aircraft_id: AircraftId::new("ac_1"),
                speed_kt: None,
            },
        ];

        for cmd in cases {
            let wire = serde_json::to_value(&cmd).unwrap();
            let decoded: TrainerCommand = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);
        }
    }
}
