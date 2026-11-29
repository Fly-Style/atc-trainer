use crate::aircraft::{
    AircraftState, FlightPath, FlightPlan, LabelControlState, MovementMode, SquawkMode,
    StudentStatus, WakeTurbulenceCategory,
};
use crate::ids::*;
use crate::role::{Role, StudentPositionType};
use crate::session::{SessionState, SessionStatus, SessionSummary};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    Hello(HelloPayload),
    SessionState(Box<SessionState>),
    SessionUpdated(SessionUpdatedPayload),
    AircraftCreated(AircraftEventPayload),
    AircraftUpdated(AircraftEventPayload),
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
    pub status: Option<SessionStatus>,
    pub active_runway: Option<String>,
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
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrainerCommand {
    SpawnAircraft {
        callsign: String,
        aircraft_type: String,
        wake_turbulence: WakeTurbulenceCategory,
        flight_plan: FlightPlan,
        lat_deg: f64,
        lon_deg: f64,
        heading_deg: f32,
        movement_mode: MovementMode,
        squawk_mode: SquawkMode,
        initial_path: Option<FlightPath>,
    },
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
    StopGroundAircraft {
        aircraft_id: AircraftId,
    },
    TriggerGoAround {
        aircraft_id: AircraftId,
    },
    TriggerRejectedTakeoff {
        aircraft_id: AircraftId,
    },
    PauseSession,
    ResumeSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudentCommandEnvelope {
    pub correlation_id: String,
    pub command: StudentCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudentCommand {
    AssumeAircraft {
        aircraft_id: AircraftId,
    },
    UpdateAircraft {
        aircraft_id: AircraftId,
        changes: StudentAircraftChanges,
    },
    HandoffAircraft {
        aircraft_id: AircraftId,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StudentAircraftChanges {
    #[serde(default)]
    pub status: Option<StudentStatus>,
    #[serde(default)]
    pub label_control: Option<LabelControlState>,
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
}

// A missing field leaves the value alone. A present null clears it.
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

    #[test]
    fn student_changes_distinguish_clearing_from_leaving_a_field_alone() {
        let changes: StudentAircraftChanges = serde_json::from_value(serde_json::json!({
            "assigned_runway": null,
            "assigned_squawk": "0421",
        }))
        .unwrap();
        assert_eq!(changes.assigned_runway, Some(None));
        assert_eq!(changes.assigned_sid, None);
        assert_eq!(changes.assigned_squawk, Some(Some("0421".into())));
        let wire = serde_json::to_value(changes).unwrap();
        assert_eq!(wire.get("assigned_runway"), Some(&serde_json::Value::Null));
        assert_eq!(wire.get("assigned_sid"), None);
    }
}
