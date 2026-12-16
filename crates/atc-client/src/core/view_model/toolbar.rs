use gpui::SharedString;

use crate::{
    core::{
        flight_plan::FlightPlanButtonProps,
        instructor::{
            runway::landing_picking_prompt,
            transfer::{AtcNeighborsButtonProps, AtcNeighborsPopoverProps, TransfersButtonProps},
            vectoring::vectoring_prompt,
        },
        lists::ListToggleButtonProps,
        map::{
            airspace::{AirspaceMenuButtonProps, AirspaceMenuPopoverProps},
            anchors::{supports_pushback, supports_runway_landing, supports_taxi},
        },
        role::{ClientRole, HostingState, InstructorRoleState, InteractionMode, StudentRoleState},
        session::{session_summary, CachedSession, StreamState},
        student::{
            login::{position_login_props, PositionLoginProps},
            runways::{RunwayButtonProps, RunwayPickerProps},
        },
        visibility::AircraftVisibilityPolicy,
        workspace::WorkspaceState,
        UiTone,
    },
    sector::{Airport, Anchor},
};

use super::ProjectionContext;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleBadgeProps {
    pub label: &'static str,
    pub tone: UiTone,
}

pub(crate) struct ToolbarProps<'a> {
    pub open: Option<bool>,
    pub file_name: Option<&'a SharedString>,
    pub role_badge: Option<RoleBadgeProps>,
    pub position_label: Option<SharedString>,
    pub runway_button: Option<RunwayButtonProps>,
    pub runway_picker: Option<RunwayPickerProps>,
    pub atc_neighbors_button: Option<AtcNeighborsButtonProps>,
    pub atc_neighbors_popover: Option<AtcNeighborsPopoverProps>,
    pub transfers_button: Option<TransfersButtonProps>,
    pub list_buttons: Option<[ListToggleButtonProps; 2]>,
    pub flight_plan_button: Option<FlightPlanButtonProps>,
    pub airspace_button: Option<AirspaceMenuButtonProps>,
    pub airspace_popover: Option<AirspaceMenuPopoverProps>,
    pub host: Option<HostButtonProps>,
    pub join: bool,
}

pub(crate) struct HostButtonProps {
    pub label: &'static str,
    pub enabled: bool,
}

pub(crate) struct ScenarioBarProps {
    pub summary: Option<SharedString>,
    pub enabled: bool,
}

pub(crate) struct HostBannerProps<'a> {
    pub address: &'a SharedString,
    pub join_string: &'a SharedString,
    pub summary: SharedString,
    pub student_label: Option<SharedString>,
    pub metar: Option<SharedString>,
}

pub(crate) struct StudentBannerProps {
    pub metar: Option<SharedString>,
    pub status_summary: SharedString,
}

pub(crate) struct StatusBarProps {
    pub hint: &'static str,
    pub prompt: Option<&'static str>,
}

pub(crate) enum JoinScreenProps {
    Form {
        busy: bool,
    },
    SectorMismatch {
        title: SharedString,
        id: SharedString,
        description: SharedString,
        busy: bool,
    },
}

pub(crate) struct SidebarProps<'a> {
    pub airports: &'a [Airport],
    pub selected: usize,
}

pub(super) struct ToolbarControls {
    pub runway_button: Option<RunwayButtonProps>,
    pub runway_picker: Option<RunwayPickerProps>,
    pub atc_neighbors_button: Option<AtcNeighborsButtonProps>,
    pub atc_neighbors_popover: Option<AtcNeighborsPopoverProps>,
    pub transfers_button: Option<TransfersButtonProps>,
    pub list_buttons: Option<[ListToggleButtonProps; 2]>,
    pub flight_plan_button: Option<FlightPlanButtonProps>,
    pub airspace_button: Option<AirspaceMenuButtonProps>,
    pub airspace_popover: Option<AirspaceMenuPopoverProps>,
}

pub(super) fn project_toolbar<'a>(
    ctx: &ProjectionContext<'a>,
    file_name: Option<&'a SharedString>,
    controls: ToolbarControls,
) -> ToolbarProps<'a> {
    let can_join = ctx.state.can_join();
    let in_session = ctx.session.is_some();
    let (role_badge, position_label) = if ctx.student.is_some() {
        (
            Some(RoleBadgeProps {
                label: "STUDENT",
                tone: UiTone::Active,
            }),
            student_position_label(ctx.session),
        )
    } else if ctx
        .instructor
        .is_some_and(|role| in_session || matches!(role.hosting, HostingState::Hosting(_)))
    {
        (
            Some(RoleBadgeProps {
                label: "INSTRUCTOR",
                tone: UiTone::Warning,
            }),
            None,
        )
    } else {
        (None, None)
    };

    ToolbarProps {
        open: ctx.local.then_some(ctx.state.can_open()),
        file_name,
        role_badge,
        position_label,
        runway_button: controls.runway_button,
        runway_picker: controls.runway_picker,
        atc_neighbors_button: controls.atc_neighbors_button,
        atc_neighbors_popover: controls.atc_neighbors_popover,
        transfers_button: controls.transfers_button,
        list_buttons: controls.list_buttons,
        flight_plan_button: controls.flight_plan_button,
        airspace_button: controls.airspace_button,
        airspace_popover: controls.airspace_popover,
        host: host_button(ctx.instructor, file_name.is_some(), can_join),
        join: can_join,
    }
}

pub(super) fn project_scenario_bar(
    ctx: &ProjectionContext<'_>,
    has_sector: bool,
) -> Option<ScenarioBarProps> {
    (ctx.local && has_sector).then(|| ScenarioBarProps {
        enabled: ctx.state.can_open(),
        summary: ctx
            .instructor
            .and_then(|role| role.scenario.as_deref())
            .map(|scenario| {
                format!(
                    "{} · {} · {} aircraft",
                    scenario.name,
                    scenario.airport_icao,
                    scenario.aircraft.len()
                )
                .into()
            }),
    })
}

pub(super) fn project_host_banner<'a>(
    ctx: &ProjectionContext<'a>,
    metar: Option<SharedString>,
) -> Option<HostBannerProps<'a>> {
    let instructor = ctx.instructor?;
    let HostingState::Hosting(host) = &instructor.hosting else {
        return None;
    };
    Some(HostBannerProps {
        address: &host.address,
        join_string: &host.join_string,
        summary: session_summary(ctx.session, ctx.state.stream()),
        student_label: host_student_label(ctx.session),
        metar,
    })
}

pub(super) fn project_student_banner(
    ctx: &ProjectionContext<'_>,
    metar: Option<SharedString>,
) -> Option<StudentBannerProps> {
    ctx.student.map(|_| StudentBannerProps {
        metar,
        status_summary: student_status_summary(ctx.session, ctx.state.stream(), ctx.visibility),
    })
}

pub(super) fn project_status_bar(
    state: &WorkspaceState,
    anchors: &[Anchor],
    has_sector: bool,
) -> Option<StatusBarProps> {
    has_sector.then(|| StatusBarProps {
        hint: status_bar_hint(state.role()),
        prompt: picking_prompt(
            state.role(),
            anchors.iter().any(supports_pushback),
            anchors.iter().any(supports_taxi),
            anchors.iter().any(supports_runway_landing),
        ),
    })
}

pub(super) fn project_sidebar(state: &WorkspaceState) -> Option<SidebarProps<'_>> {
    state
        .sector
        .as_ref()
        .filter(|_| state.can_select_airport())
        .map(|(_, sector)| SidebarProps {
            airports: &sector.airports,
            selected: state.selected,
        })
}

fn host_button(
    instructor: Option<&InstructorRoleState>,
    has_sector: bool,
    enabled: bool,
) -> Option<HostButtonProps> {
    let instructor = instructor.filter(|_| has_sector)?;
    let label = match instructor.hosting {
        HostingState::Local => "Host Session",
        HostingState::Starting => "Starting…",
        HostingState::Hosting(_) => "Hosting",
    };
    Some(HostButtonProps { label, enabled })
}

pub(super) fn position_login_screen(state: &WorkspaceState) -> Option<PositionLoginProps> {
    let ClientRole::Student(StudentRoleState::SelectPosition {
        selected_callsign,
        submitting,
        ..
    }) = state.role()
    else {
        return None;
    };
    let session = state.session.as_deref()?;
    Some(position_login_props(
        &session.state.atc_positions,
        session.state.airport_icao.as_deref(),
        selected_callsign.as_ref(),
        *submitting,
    ))
}

pub(super) fn join_screen(
    state: &WorkspaceState,
    file_name: Option<&SharedString>,
    matching_sector: bool,
    busy: bool,
) -> Option<JoinScreenProps> {
    match state.role() {
        ClientRole::Student(StudentRoleState::JoinForm { .. }) => {
            Some(JoinScreenProps::Form { busy })
        }
        ClientRole::Student(
            StudentRoleState::Admitted { admission, .. }
            | StudentRoleState::SelectPosition { admission, .. },
        ) if !matching_sector => {
            let description = file_name.map_or_else(
                || "Choose the matching sector .isc file to open the session.".into(),
                |name| {
                    format!(
                        "{name} does not match the host’s sector. Choose the matching sector .isc file."
                    )
                    .into()
                },
            );
            Some(JoinScreenProps::SectorMismatch {
                title: format!("Required sector · {}", admission.sector_name).into(),
                id: admission.sector_id.to_string().into(),
                description,
                busy,
            })
        }
        _ => None,
    }
}

pub(super) fn session_metar(session: Option<&CachedSession>) -> Option<SharedString> {
    let metar = session?.state.metar.trim();
    (!metar.is_empty()).then(|| SharedString::new(metar))
}

fn student_position_label(session: Option<&CachedSession>) -> Option<SharedString> {
    let pos = session?.state.student_position.as_ref()?;
    let callsign = pos.position_callsign.as_ref()?.as_str().trim();
    if callsign.is_empty() {
        return None;
    }
    match pos
        .frequency_mhz
        .as_deref()
        .map(str::trim)
        .filter(|freq| !freq.is_empty())
    {
        Some(freq) => Some(format!("{callsign} · {freq}").into()),
        None => Some(SharedString::new(callsign)),
    }
}

fn host_student_label(session: Option<&CachedSession>) -> Option<SharedString> {
    let pos = session?.state.student_position.as_ref()?;
    if let Some(callsign) = pos
        .position_callsign
        .as_ref()
        .map(|callsign| callsign.as_str().trim())
        .filter(|callsign| !callsign.is_empty())
    {
        return match pos
            .frequency_mhz
            .as_deref()
            .map(str::trim)
            .filter(|freq| !freq.is_empty())
        {
            Some(freq) => Some(format!("Student: {callsign} ({freq})").into()),
            None => Some(format!("Student: {callsign}").into()),
        };
    }
    pos.occupied
        .then_some(SharedString::new_static("Student: Selecting position…"))
}

fn student_status_summary(
    session: Option<&CachedSession>,
    stream: StreamState,
    visibility: AircraftVisibilityPolicy,
) -> SharedString {
    let status = match stream {
        StreamState::Connected => "CONNECTED",
        StreamState::Connecting => "CONNECTING",
        StreamState::Disconnected => "DISCONNECTED",
    };
    let Some(session) = session else {
        return SharedString::new_static(status);
    };
    let count = session
        .state
        .aircraft
        .iter()
        .filter(|aircraft| visibility.is_visible(aircraft))
        .count();
    match session
        .state
        .airport_icao
        .as_deref()
        .map(str::trim)
        .filter(|icao| !icao.is_empty())
    {
        Some(icao) => format!("{status} · {icao} · {count} aircraft").into(),
        None => format!("{status} · {count} aircraft").into(),
    }
}

pub(super) const fn status_bar_hint(role: &ClientRole) -> &'static str {
    if matches!(role, ClientRole::Student(_)) {
        "Left-click aircraft or list row to select · Right-click for Assume / Transfer / Marks · Click DEP/ARR cells to edit (Assumed only) · Drag labels to reposition · Drag to pan · Scroll to zoom"
    } else {
        "Left-click aircraft or list row to select · Right-click aircraft for ground/transfer actions · Click anchors to append route · Drag labels to reposition · Drag to pan · Scroll to zoom"
    }
}

#[must_use]
pub(super) const fn picking_prompt(
    role: &ClientRole,
    has_pushback_anchors: bool,
    has_taxi_anchors: bool,
    has_tdz_anchors: bool,
) -> Option<&'static str> {
    let ClientRole::Instructor(instructor) = role else {
        return None;
    };
    match &instructor.interaction.mode {
        InteractionMode::Idle => None,
        InteractionMode::PickPushback {
            target: Some(_), ..
        } => Some("Choose a pushback heading · Esc to cancel"),
        InteractionMode::PickPushback { .. } if !has_pushback_anchors => {
            Some("No pushback anchors for this airport · Esc to cancel")
        }
        InteractionMode::PickPushback {
            with_startup: false,
            ..
        } => Some("Click a pushback anchor · Esc to cancel"),
        InteractionMode::PickPushback {
            with_startup: true, ..
        } => Some("Click a pushback anchor for pushback and startup · Esc to cancel"),
        InteractionMode::PickRoute if !has_taxi_anchors => {
            Some("No taxi anchors for this airport · Esc to cancel")
        }
        InteractionMode::PickRoute => Some("Click anchors to append route · Esc to cancel"),
        InteractionMode::PickLanding { option } => {
            Some(landing_picking_prompt(*option, has_tdz_anchors))
        }
        InteractionMode::VectorHeading { trigger } => Some(vectoring_prompt(
            *trigger,
            instructor.interaction.vector_turn_direction,
        )),
    }
}
