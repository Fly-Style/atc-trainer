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

/// Interactive heading-vectoring intents.
#[derive(Debug, Clone)]
pub enum VectorIntent {
    ControlKeyChanged {
        pressed: bool,
        cursor: Option<Point<Pixels>>,
    },
    UpdateCursor {
        cursor: Option<Point<Pixels>>,
    },
    ClickMap {
        cursor: Point<Pixels>,
        map_bounds: Bounds<Pixels>,
    },
    Cancel,
}

/// Interactive pushback-picking intents.
#[derive(Debug, Clone)]
pub enum PushbackIntent {
    ClickMap {
        hit_anchor: Option<usize>,
    },
    ChooseHeading {
        target_index: usize,
        heading: u16,
    },
    OutsideClick {
        in_map: bool,
        button: OutsideClickButton,
        hit_pushback_anchor: Option<usize>,
    },
    Cancel,
}

/// Interactive ground-route-picking intents.
#[derive(Debug, Clone)]
pub enum RouteIntent {
    TogglePicking,
    UndoAnchor,
    Clear,
    ClickMap {
        hit_taxi_anchor: Option<usize>,
        hit_aircraft: Option<AircraftId>,
    },
}

/// Departure/arrival traffic-list and inline mark-editor intents.
#[derive(Debug, Clone)]
pub enum ListIntent {
    Toggle(TrafficListKind),
    Close(TrafficListKind),
    ToggleCollapsed(TrafficListKind),
    SetFilter {
        kind: TrafficListKind,
        filter: ListFilter,
    },
    OpenCellEditor {
        list: TrafficListKind,
        aircraft_id: AircraftId,
        cell: EditableListCell,
    },
    DismissCellEditor,
    ChooseCellOption(Option<String>),
    ChooseStatusOption(StudentStatus),
    SubmitCellInput(String),
    ClearCellValue,
}

/// Instructor emulated-ATC neighbor popover intents.
#[derive(Debug, Clone)]
pub enum AtcNeighborsIntent {
    Toggle,
    Dismiss,
    SetFilter(String),
    ToggleEmulated(AtcCallsign),
}

/// Semantic user actions directly emittable by views and pointer/key handlers.
#[derive(Debug, Clone)]
pub enum UserIntent {
    OpenSectorRequested,
    LoadScenarioRequested,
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
    ShowJoinForm,
    CloseJoinForm,
    SubmitJoin {
        address_result: Result<String, &'static str>,
        raw_invitation: String,
    },
    SelectLoginPosition(AtcCallsign),
    ConfirmPositionLogin,
    CopyHostAddress,
    CopyHostJoinString,
    SelectAircraft(Option<AircraftId>),
    OpenAircraftMenu {
        aircraft_id: Option<AircraftId>,
        anchor: Point<Pixels>,
    },
    DismissAircraftMenu,
    ChooseAircraftMenuAction(MenuAction),
    ChooseStudentMenuAction(StudentMenuAction),
    ControlPanelAction(ControlPanelAction),
    SubmitAirborneInput(String),
    Pushback(PushbackIntent),
    ClickLandingMap {
        hit_tdz_anchor: Option<usize>,
    },
    CancelLanding,
    Vector(VectorIntent),
    Route(RouteIntent),
    AtcNeighbors(AtcNeighborsIntent),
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
    List(ListIntent),
    ToggleFlightPlan,
    OpenFlightPlan,
    CloseFlightPlan,
    ToggleAirspaceMenu,
    DismissAirspaceMenu,
    ToggleAirspaceLayer(AirspaceLayer),
    Key(KeyCommand, Bounds<Pixels>),
}

/// Asynchronous runtime/IO completions delivered from the imperative shell back into the core.
#[derive(Debug)]
pub enum RuntimeEvent {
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
    HostStarted(Result<Box<HostStartedPayload>, String>),
    JoinCompleted {
        address: String,
        result: Result<Box<JoinStudentResponse>, String>,
    },
    WebSocketConnected,
    ServerEventReceived(Box<ServerEvent>),
    WebSocketDisconnected {
        error: Option<String>,
    },
    CommandSendFailed(String),
}

/// Top-level input accepted by [`super::WorkspaceState::apply`].
#[derive(Debug)]
pub enum WorkspaceIntent {
    User(UserIntent),
    Runtime(RuntimeEvent),
}

impl From<UserIntent> for WorkspaceIntent {
    fn from(intent: UserIntent) -> Self {
        Self::User(intent)
    }
}

impl From<RuntimeEvent> for WorkspaceIntent {
    fn from(event: RuntimeEvent) -> Self {
        Self::Runtime(event)
    }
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
