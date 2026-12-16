use std::{path::PathBuf, sync::Arc};

use atc_shared::{
    aircraft::{StudentStatus, TurnDirection},
    ids::{AircraftId, AtcCallsign, SessionId},
    protocol::{JoinStudentResponse, ServerEvent, StudentCommand, TrainerCommand},
    scenario::ResolvedScenario,
    sector::SectorIdentity,
    session::SessionCatalog,
};
use gpui::{Bounds, Pixels, Point, SharedString};

use crate::{
    core::{
        instructor::{
            action::AircraftAction, menu::MenuAction, panel::ControlPanelAction,
            pushback::OutsideClickButton,
        },
        lists::{ListFilter, TrafficListKind},
        map::airspace::AirspaceLayer,
        student::{marks::EditableListCell, menu::StudentMenuAction, runways::RunwayUse},
    },
    sector::Sector,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Sector,
    Scenario,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KeyCommand {
    Enter,
    Escape,
    Pan([f64; 2]),
    Zoom(f64),
    VectorTurn(TurnDirection),
}

#[derive(Debug)]
pub struct HostStartedPayload {
    pub address: String,
    pub join_string: String,
    pub session_id: SessionId,
    pub trainer_token: String,
}

#[derive(Debug)]
pub struct StartHostEffect {
    pub identity: SectorIdentity,
    pub scenario: Option<Arc<ResolvedScenario>>,
    pub catalog: SessionCatalog,
    pub session_log_dir: Option<PathBuf>,
}

#[derive(Debug)]
pub struct ConnectWebSocketEffect {
    pub address: String,
    pub token: String,
    pub session_id: SessionId,
}

#[derive(Debug)]
pub enum WorkspaceIntent {
    OpenSectorRequested,
    LoadScenarioRequested,
    StartSectorLoad(PathBuf),
    FilePickerFinished {
        kind: FileKind,
        result: Result<Option<PathBuf>, String>,
    },
    SectorLoaded {
        file_name: SharedString,
        result: Result<Box<Sector>, String>,
    },
    ScenarioLoaded(Result<(usize, Box<ResolvedScenario>), String>),
    ClearScenario,
    SelectAirport(usize),
    NextAirport,
    PreviousAirport,
    FitAirport(Bounds<Pixels>),
    PanCamera {
        delta: [f64; 2],
        map_bounds: Bounds<Pixels>,
    },
    ZoomCamera {
        factor: f64,
        cursor: [f64; 2],
        map_bounds: Bounds<Pixels>,
    },
    HostSessionRequested,
    HostStarted(Result<Box<HostStartedPayload>, String>),
    ShowJoinForm,
    CloseJoinForm,
    SubmitJoin {
        address_result: Result<String, &'static str>,
        raw_invitation: String,
    },
    JoinCompleted {
        address: String,
        result: Result<Box<JoinStudentResponse>, String>,
    },
    SelectLoginPosition(AtcCallsign),
    ConfirmPositionLogin,
    CopyHostAddress,
    CopyHostJoinString,
    WebSocketConnected,
    ServerEventReceived(Box<ServerEvent>),
    WebSocketDisconnected {
        error: Option<String>,
    },
    CommandSendFailed(String),
    SelectAircraft(Option<AircraftId>),
    ClickPushbackMap {
        hit_anchor: Option<usize>,
    },
    ChoosePushbackHeading {
        target_index: usize,
        heading: u16,
    },
    PushbackPopoverOutsideClick {
        in_map: bool,
        button: OutsideClickButton,
        hit_pushback_anchor: Option<usize>,
    },
    CancelPushback,
    ClickLandingMap {
        hit_tdz_anchor: Option<usize>,
    },
    CancelLanding,
    ControlKeyChanged {
        pressed: bool,
        cursor: Option<Point<Pixels>>,
    },
    UpdateVectorCursor {
        cursor: Option<Point<Pixels>>,
    },
    ClickVectorMap {
        cursor: Point<Pixels>,
        map_bounds: Bounds<Pixels>,
    },
    CancelVectoring,
    SubmitAirborneInput(String),
    ToggleRoutePicking,
    UndoRouteAnchor,
    ClearRoute,
    ClickRouteMap {
        hit_taxi_anchor: Option<usize>,
        hit_aircraft: Option<AircraftId>,
    },
    OpenAircraftMenu {
        aircraft_id: Option<AircraftId>,
        anchor: Point<Pixels>,
    },
    DismissAircraftMenu,
    ChooseAircraftMenuAction(MenuAction),
    ChooseStudentMenuAction(StudentMenuAction),
    ControlPanelAction(ControlPanelAction),
    ToggleAtcNeighbors,
    DismissAtcNeighbors,
    SetAtcNeighborsFilter(String),
    ToggleEmulatedNeighbor(AtcCallsign),
    ToggleTransfersHud,
    CloseTransfersHud,
    TransferHudAction {
        aircraft_id: AircraftId,
        action: AircraftAction,
    },
    ToggleRunwayPicker,
    DismissRunwayPicker,
    ToggleActiveRunway {
        runway: SharedString,
        kind: RunwayUse,
    },
    ToggleTrafficList(TrafficListKind),
    CloseTrafficList(TrafficListKind),
    ToggleTrafficListCollapsed(TrafficListKind),
    ToggleFlightPlan,
    OpenFlightPlan,
    CloseFlightPlan,
    ToggleAirspaceMenu,
    DismissAirspaceMenu,
    ToggleAirspaceLayer(AirspaceLayer),
    SetTrafficListFilter {
        kind: TrafficListKind,
        filter: ListFilter,
    },
    OpenListCellEditor {
        list: TrafficListKind,
        aircraft_id: AircraftId,
        cell: EditableListCell,
    },
    DismissListCellEditor,
    ChooseListCellOption(Option<String>),
    ChooseListStatusOption(StudentStatus),
    SubmitListCellInput(String),
    ClearListCellValue,
    Key(KeyCommand, Bounds<Pixels>),
}

#[derive(Debug)]
pub enum WorkspaceEffect {
    PromptSectorFile,
    PromptScenarioFile,
    LoadSector { path: PathBuf },
    LoadScenario { path: PathBuf, sector: Arc<Sector> },
    StartHost(Box<StartHostEffect>),
    JoinStudent { address: String, invitation: String },
    ConnectWebSocket(Box<ConnectWebSocketEffect>),
    SendTrainerCommand(Box<TrainerCommand>),
    SendStudentCommand(Box<StudentCommand>),
    CopyToClipboard(SharedString),
    ScrollAirportIntoView(usize),
    ResetTrafficLayout,
    CancelPointerGesture,
    OpenJoinFormInputs,
    SubmitJoinForm,
    CloseJoinFormInputs,
    OpenListCellInput {
        initial_value: String,
        placeholder: &'static str,
    },
    SubmitListCellInput,
    CloseListCellInput,
    OpenAtcNeighborsFilter {
        placeholder: SharedString,
    },
    CloseAtcNeighborsFilter,
    OpenAirborneInput {
        initial_value: String,
        placeholder: &'static str,
    },
    SubmitAirborneInput,
    CloseAirborneInput,
    FocusWorkspace,
}
