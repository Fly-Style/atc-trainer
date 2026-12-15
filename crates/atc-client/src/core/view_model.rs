use std::sync::Arc;

use atc_shared::ids::AircraftId;
use gpui::{Bounds, Pixels, SharedString};

use crate::sector::{Airport, Sector};

use super::{
    airspace::{
        airspace_menu_props, airspace_paint, AirspaceMenuButtonProps, AirspaceMenuPopoverProps,
        AirspacePaint,
    },
    anchors::{
        supports_pushback, supports_runway_landing, supports_taxi, visible_anchors, AnchorPaintMode,
    },
    approach_gate::{approach_gates, ApproachGate},
    camera::{project_map_point, viewport, MapBounds, SectorCamera},
    context_menu::{context_menu_props_with_patterns, ContextMenuProps},
    control_panel::{control_panel_props_with_patterns, ControlPanelProps},
    flight_plan::{
        flight_plan_overlay_props, FlightPlanButtonProps, FlightPlanOverlayProps,
    },
    lists::{
        build_lists_with_transition, cell_editor_props, list_toggle_buttons,
        traffic_lists_overlay_props, ListToggleButtonProps, TrafficListsOverlayProps,
    },
    pattern_ops::{
        airport_has_traffic_patterns, build_pattern_overlay, PatternCircuitOverlay, PatternContext,
    },
    pushback::{pushback_popover, PushbackPopoverProps},
    role::{ClientRole, HostingState, InteractionMode, StudentRoleState},
    route::{build_route_overlay, RouteOverlayModel},
    runway_ops::landing_picking_prompt,
    runways::{runway_button_props, runway_picker_props, RunwayButtonProps, RunwayPickerProps},
    session::{session_summary, CachedSession, StreamState},
    student_menu::{student_menu_props, StudentMenuProps},
    traffic::TrafficSource,
    transfers::{
        atc_neighbors_button_props, atc_neighbors_popover_props, pending_transfer_count,
        position_login_props, transfers_button_props, transfers_hud_props, AtcNeighborsButtonProps,
        AtcNeighborsPopoverProps, PositionLoginProps, TransfersButtonProps, TransfersHudProps,
    },
    vectoring::{compute_cursor_vector, vectoring_prompt, VectorOverlayModel},
    visibility::AircraftVisibilityPolicy,
    workspace::WorkspaceState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoleBadgeTone {
    Student,
    Instructor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleBadgeProps {
    pub label: &'static str,
    pub tone: RoleBadgeTone,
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

pub(crate) struct ScenarioBarProps<'a> {
    pub summary: Option<&'a SharedString>,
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

pub(crate) struct MapChromeProps<'a> {
    pub airport: Option<&'a Airport>,
    pub allow_aircraft_menu: bool,
    pub picking_pushback: bool,
    pub picking_landing: bool,
    pub vectoring_heading: bool,
}

pub(crate) struct SidebarProps<'a> {
    pub airports: &'a [Airport],
    pub selected: usize,
}

pub(crate) enum AircraftMenuProps {
    Instructor(ContextMenuProps),
    Student(StudentMenuProps),
}

pub(crate) struct MapWorkspaceViewModel<'a> {
    pub toolbar: ToolbarProps<'a>,
    pub scenario: Option<ScenarioBarProps<'a>>,
    pub host: Option<HostBannerProps<'a>>,
    pub student: Option<StudentBannerProps>,
    pub status: Option<StatusBarProps>,
    pub sidebar: Option<SidebarProps<'a>>,
    pub chrome: MapChromeProps<'a>,
    pub sector: Option<&'a Arc<Sector>>,
    pub selected: usize,
    pub airport_bounds: Option<MapBounds>,
    pub camera: SectorCamera,
    pub airspace: AirspacePaint,
    pub pattern_overlays: Vec<PatternCircuitOverlay>,
    pub approach_gates: Vec<ApproachGate>,
    pub anchor_paint: Option<AnchorPaintMode>,
    pub traffic: Option<TrafficSource>,
    pub visibility: AircraftVisibilityPolicy,
    pub selected_aircraft: Option<&'a AircraftId>,
    pub selected_route: Option<RouteOverlayModel>,
    pub vector_overlay: Option<VectorOverlayModel>,
    pub control_panel: Option<ControlPanelProps>,
    pub traffic_lists: Option<TrafficListsOverlayProps>,
    pub transfers_hud: Option<TransfersHudProps>,
    pub flight_plan: Option<FlightPlanOverlayProps>,
    pub menu: Option<AircraftMenuProps>,
    pub has_overlay: bool,
    pub pushback: Option<PushbackPopoverProps<'a>>,
}

#[expect(
    clippy::large_enum_variant,
    reason = "The per-frame projection keeps overlay rows inline and avoids heap allocation."
)]
pub(crate) enum ScreenViewModel<'a> {
    Join(JoinScreenProps),
    PositionLogin(PositionLoginProps),
    Workspace(MapWorkspaceViewModel<'a>),
}

pub(crate) struct WorkspaceViewModel<'a> {
    pub screen: ScreenViewModel<'a>,
    pub error: Option<SharedString>,
}

impl<'a> WorkspaceViewModel<'a> {
    #[expect(
        clippy::too_many_lines,
        reason = "Legacy workspace view-model projection; scheduled for split in post-Phase 5 cleanup (#148)."
    )]
    pub(crate) fn project(state: &'a WorkspaceState, map: Bounds<Pixels>) -> Self {
        let error = state.error().cloned();
        let file_name = state.sector.as_ref().map(|(name, _)| name);
        let admitted = state.admitted_student();
        let student = state.joined_student();
        let busy = state.pending_op().is_some();
        if let Some(screen) = join_screen(state, file_name, admitted.is_some(), busy) {
            return Self {
                screen: ScreenViewModel::Join(screen),
                error,
            };
        }
        if let Some(login) = position_login_screen(state) {
            return Self {
                screen: ScreenViewModel::PositionLogin(login),
                error,
            };
        }
        let instructor = state.role().instructor();
        let interaction = instructor.map(|role| &role.interaction);
        let local = instructor.is_some_and(|role| matches!(role.hosting, HostingState::Local));
        let selected_aircraft = state.selected_aircraft();
        let airport = state.airport();
        let anchors = visible_anchors(airport, state.role());
        let picking_pushback =
            interaction.is_some_and(|interaction| interaction.pushback_selection().is_some());
        let picking_landing = interaction.is_some_and(super::role::InstructorInteraction::picking_landing);
        let picking_route = interaction.is_some_and(super::role::InstructorInteraction::picking_route);
        let vectoring_heading =
            interaction.is_some_and(|interaction| interaction.vector_trigger().is_some());
        let target =
            interaction.and_then(super::role::InstructorInteraction::pushback_target_index);
        let selected_aircraft_state = selected_aircraft.and_then(|id| {
            state
                .aircraft()
                .iter()
                .find(|aircraft| &aircraft.aircraft_id == id)
        });
        let session = state.session.as_deref();
        let in_session = session.is_some();
        let transition_altitude_ft = session
            .map(|session| session.state.transition_altitude_ft)
            .or_else(|| {
                instructor
                    .and_then(|role| role.scenario.as_ref())
                    .map(|scenario| scenario.transition_altitude_ft)
            })
            .unwrap_or(atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT);
        let emulated_neighbors =
            session.map_or(&[][..], |session| session.state.emulated_neighbors.as_slice());
        let atc_positions =
            session.map_or(&[][..], |session| session.state.atc_positions.as_slice());
        let session_patterns = session.map(|session| session.state.traffic_patterns.as_slice());
        let published_patterns = session_patterns
            .filter(|list| !list.is_empty())
            .or_else(|| airport.map(|airport| airport.traffic_patterns.as_slice()))
            .unwrap_or(&[]);
        let active_runway = session
            .map(|session| session.state.active_runway.as_str())
            .filter(|rwy| !rwy.trim().is_empty())
            .or_else(|| {
                state.active_runways().and_then(|active| {
                    active
                        .arr_runways()
                        .first()
                        .or_else(|| active.dep_runways().first())
                        .map(String::as_str)
                })
            });
        let local_vfr_points;
        let vfr_points = match session
            .map(|session| session.state.vfr_points.as_slice())
            .filter(|points| !points.is_empty())
        {
            Some(points) => points,
            None if selected_aircraft_state
                .is_some_and(|ac| ac.physical.ground_state == atc_shared::GroundState::Flight) =>
            {
                local_vfr_points = airport
                    .map(Airport::vfr_reporting_points)
                    .unwrap_or_default();
                local_vfr_points.as_slice()
            }
            None => &[],
        };
        let pattern_ctx = PatternContext {
            published: published_patterns,
            vfr_points,
            active_runway,
        };
        let admitted_student = student.and_then(|_| state.role().student_interaction());
        let picker_airport = state.runway_picker_airport();
        let active_runways = state.active_runways();
        let menu = interaction
            .and_then(|interaction| {
                interaction.menu_anchor?;
                context_menu_props_with_patterns(
                    interaction,
                    selected_aircraft_state?,
                    anchors,
                    pattern_ctx,
                    in_session,
                    emulated_neighbors,
                    atc_positions,
                    transition_altitude_ft,
                    map,
                )
                .map(AircraftMenuProps::Instructor)
            })
            .or_else(|| {
                let student_interaction = admitted_student?;
                student_interaction.menu_anchor?;
                let session = session?;
                let target = selected_aircraft_state?;
                let editor_airport = picker_airport.or(airport);
                let sid_candidates = state.sid_candidates_for_aircraft(target);
                student_menu_props(
                    student_interaction,
                    target,
                    editor_airport,
                    active_runways,
                    &sid_candidates,
                    &session.state.emulated_neighbors,
                    &session.state.atc_positions,
                    map,
                )
                .map(AircraftMenuProps::Student)
            });
        let traffic = state.traffic();
        let visibility = state.visibility_policy();
        let required_airport = traffic.as_ref().and_then(TrafficSource::required_airport);
        let selected_route = interaction.and_then(|interaction| {
            build_route_overlay(
                interaction,
                selected_aircraft_state?,
                airport?,
                required_airport,
            )
        });
        let control_panel = control_panel_props_with_patterns(
            state.role(),
            selected_aircraft_state,
            anchors,
            pattern_ctx,
            map,
            in_session,
            emulated_neighbors,
            transition_altitude_ft,
        );
        let vector_overlay = interaction.and_then(|interaction| {
            interaction.vector_trigger()?;
            compute_cursor_vector(
                selected_aircraft_state?,
                airport?,
                state.camera,
                state.airport_bounds?,
                map,
                interaction.vector_cursor?,
                interaction.vector_turn_direction,
            )
        });
        let (atc_neighbors_button, atc_neighbors_popover, transfers_button, transfers_hud) =
            if let (Some(instructor_role), Some(session)) = (instructor, session) {
                let button = atc_neighbors_button_props(
                    &session.state.emulated_neighbors,
                    instructor_role.atc_neighbors_open,
                );
                let student_callsign = session
                    .state
                    .student_position
                    .as_ref()
                    .and_then(|pos| pos.position_callsign.as_ref());
                let popover = instructor_role.atc_neighbors_open.then(|| {
                    atc_neighbors_popover_props(
                        &session.state.atc_positions,
                        session.state.airport_icao.as_deref(),
                        &session.state.emulated_neighbors,
                        student_callsign,
                        &instructor_role.atc_neighbors_filter,
                    )
                });
                let pending_count = pending_transfer_count(&session.state.aircraft);
                let trf_button =
                    transfers_button_props(pending_count, instructor_role.transfers_hud_open);
                let trf_hud = instructor_role
                    .transfers_hud_open
                    .then(|| transfers_hud_props(&session.state.aircraft, selected_aircraft));
                (Some(button), popover, Some(trf_button), trf_hud)
            } else {
                (None, None, None, None)
            };
        let pushback = interaction.and_then(|interaction| {
            let anchor = anchors.get(target?)?;
            let transform = state.camera.layout(state.airport_bounds?, viewport(map));
            let center = project_map_point(transform, map.origin, anchor.position);
            pushback_popover(interaction, center, map)
        });
        let error = error.or_else(|| {
            instructor?;
            state.anchor_error.clone()
        });
        let can_join = state.can_join();
        let student_interaction = admitted_student.filter(|interaction| interaction.runways_seeded);
        let runway_button = student_interaction
            .zip(active_runways)
            .map(|(interaction, active)| {
                runway_button_props(active, interaction.runway_picker_open)
            });
        let runway_picker = student_interaction
            .filter(|interaction| interaction.runway_picker_open)
            .zip(picker_airport.zip(active_runways))
            .map(|(_, (picker_airport, active))| runway_picker_props(picker_airport, active));
        let (list_buttons, traffic_lists, flight_plan_button, flight_plan) = if let (
            Some(traffic_source),
            Some(viewed_airport),
        ) = (traffic.as_ref(), airport)
        {
            let lists_state = state.lists();
            let projection = build_lists_with_transition(
                required_airport,
                viewed_airport,
                state.aircraft(),
                visibility,
                lists_state.departures.filter,
                lists_state.arrivals.filter,
                selected_aircraft,
                traffic_source.transition_altitude_ft(),
            );
            let show_altitude = matches!(visibility, AircraftVisibilityPolicy::Tower { .. })
                || projection
                    .departures
                    .iter()
                    .any(|row| row.altitude_label.is_some())
                || projection
                    .arrivals
                    .iter()
                    .any(|row| row.altitude_label.is_some());
            let buttons = list_toggle_buttons(lists_state, &projection);
            let read_only = admitted_student.is_none();
            let edit_hint = admitted_student.and_then(|student| student.edit_hint.clone());
            let active_editor = admitted_student
                .and_then(|student| student.active_cell_editor.as_ref())
                .and_then(|editor| {
                    let target = state
                        .aircraft()
                        .iter()
                        .find(|entry| entry.aircraft_id == editor.aircraft_id)?;
                    let editor_airport = picker_airport.unwrap_or(viewed_airport);
                    let sid_candidates = state.sid_candidates_for_aircraft(target);
                    cell_editor_props(editor, target, editor_airport, active_runways, &sid_candidates)
                });
            let overlay = traffic_lists_overlay_props(
                &viewed_airport.id,
                lists_state,
                projection,
                read_only,
                show_altitude,
                edit_hint,
                active_editor,
            );
            let visible_selected =
                selected_aircraft_state.filter(|aircraft| visibility.is_visible(aircraft));
            let fpl_button = FlightPlanButtonProps {
                open: state.flight_plan_open,
            };
            let fpl_overlay = flight_plan_overlay_props(state.flight_plan_open, visible_selected);
            (Some(buttons), overlay, Some(fpl_button), fpl_overlay)
        } else {
            (None, None, None, None)
        };
        let (role_badge, position_label) = if student.is_some() {
            (
                Some(RoleBadgeProps {
                    label: "STUDENT",
                    tone: RoleBadgeTone::Student,
                }),
                student_position_label(session),
            )
        } else if instructor.is_some_and(|role| {
            in_session || matches!(role.hosting, HostingState::Hosting(_))
        }) {
            (
                Some(RoleBadgeProps {
                    label: "INSTRUCTOR",
                    tone: RoleBadgeTone::Instructor,
                }),
                None,
            )
        } else {
            (None, None)
        };
        let (airspace_button, airspace_popover, airspace, pattern_overlays) = state
            .sector
            .as_ref()
            .zip(airport)
            .map_or(
                (None, None, AirspacePaint::default(), Vec::new()),
                |((_, sector), airport)| {
                    let has_patterns =
                        airport_has_traffic_patterns(airport, session_patterns);
                    let (button, popover) = airspace_menu_props(
                        sector,
                        airport,
                        has_patterns,
                        state.airspace,
                        state.airspace_menu_open,
                    )
                    .map_or((None, None), |(b, p)| (Some(b), p));
                    let paint = airspace_paint(sector, airport, has_patterns, state.airspace);
                    let overlays = if paint.traffic_patterns {
                        // Instructor-only active-leg and maneuver highlights are strictly gated by
                        // `instructor.is_some()` so students only ever see neutral published charts.
                        let instructor_selected = instructor.and(selected_aircraft_state);
                        build_pattern_overlay(
                            airport,
                            session_patterns,
                            active_runway,
                            instructor_selected,
                        )
                    } else {
                        Vec::new()
                    };
                    (button, popover, paint, overlays)
                },
            );
        let metar = session_metar(session);
        Self {
            error,
            screen: ScreenViewModel::Workspace(MapWorkspaceViewModel {
                toolbar: ToolbarProps {
                    open: local.then_some(state.can_open()),
                    file_name,
                    role_badge,
                    position_label,
                    runway_button,
                    runway_picker,
                    atc_neighbors_button,
                    atc_neighbors_popover,
                    transfers_button,
                    list_buttons,
                    flight_plan_button,
                    airspace_button,
                    airspace_popover,
                    host: host_button(instructor, file_name.is_some(), can_join),
                    join: can_join,
                },
                scenario: (local && file_name.is_some()).then_some(ScenarioBarProps {
                    enabled: state.can_open(),
                    summary: state.scenario_summary.as_ref(),
                }),
                host: instructor.and_then(|role| {
                    let HostingState::Hosting(host) = &role.hosting else {
                        return None;
                    };
                    Some(HostBannerProps {
                        address: &host.address,
                        join_string: &host.join_string,
                        summary: session_summary(session, state.stream()),
                        student_label: host_student_label(session),
                        metar: metar.clone(),
                    })
                }),
                student: student.map(|_| StudentBannerProps {
                    metar,
                    status_summary: student_status_summary(session, state.stream(), visibility),
                }),
                status: file_name.map(|_| StatusBarProps {
                    hint: status_bar_hint(state.role()),
                    prompt: picking_prompt(
                        state.role(),
                        anchors.iter().any(supports_pushback),
                        anchors.iter().any(supports_taxi),
                        anchors.iter().any(supports_runway_landing),
                    ),
                }),
                sidebar: state
                    .sector
                    .as_ref()
                    .filter(|_| state.can_select_airport())
                    .map(|(_, sector)| SidebarProps {
                        airports: &sector.airports,
                        selected: state.selected,
                    }),
                chrome: MapChromeProps {
                    airport,
                    allow_aircraft_menu: instructor.is_some()
                        || (admitted_student.is_some() && state.session.is_some()),
                    picking_pushback,
                    picking_landing,
                    vectoring_heading,
                },
                sector: state.sector.as_ref().map(|(_, sector)| sector),
                selected: state.selected,
                airport_bounds: state.airport_bounds,
                camera: state.camera,
                airspace,
                pattern_overlays,
                approach_gates: arrival_approach_gates(state),
                anchor_paint: instructor.map(|_| {
                    if picking_pushback {
                        AnchorPaintMode::PickingPushback {
                            selected_target: target,
                        }
                    } else if picking_landing {
                        AnchorPaintMode::PickingLanding
                    } else if picking_route {
                        AnchorPaintMode::PickingRoute
                    } else {
                        AnchorPaintMode::Normal
                    }
                }),
                traffic,
                visibility,
                selected_aircraft,
                selected_route,
                vector_overlay,
                has_overlay: control_panel.is_some()
                    || interaction.is_some_and(|interaction| {
                        interaction.menu_anchor.is_some() || target.is_some()
                    })
                    || admitted_student.is_some_and(|student| student.menu_anchor.is_some()),
                control_panel,
                traffic_lists,
                transfers_hud,
                flight_plan,
                menu,
                pushback,
            }),
        }
    }
}

/// Builds the gates for the tower controller's arrival runways at the airport on the map.
fn arrival_approach_gates(state: &WorkspaceState) -> Vec<ApproachGate> {
    let (Some(active), Some(airport)) = (state.active_runways(), state.airport()) else {
        return Vec::new();
    };
    if state
        .runway_picker_airport()
        .is_none_or(|picker| picker.id != airport.id)
    {
        return Vec::new();
    }
    approach_gates(airport, active.arr_runways())
}

fn host_button(
    instructor: Option<&super::role::InstructorRoleState>,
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

fn position_login_screen(state: &WorkspaceState) -> Option<PositionLoginProps> {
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

fn join_screen(
    state: &WorkspaceState,
    file_name: Option<&SharedString>,
    matching_sector: bool,
    busy: bool,
) -> Option<JoinScreenProps> {
    match state.role() {
        ClientRole::Student(StudentRoleState::JoinForm) => Some(JoinScreenProps::Form { busy }),
        ClientRole::Student(
            StudentRoleState::Admitted { admission, .. }
            | StudentRoleState::SelectPosition { admission, .. },
        ) if !matching_sector => {
            let description = file_name.map_or_else(
                || "Choose the matching sector .isc file to open the session.".into(),
                |name| format!("{name} does not match the host’s sector. Choose the matching sector .isc file.").into(),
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

fn session_metar(session: Option<&CachedSession>) -> Option<SharedString> {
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

const fn status_bar_hint(role: &ClientRole) -> &'static str {
    if matches!(role, ClientRole::Student(_)) {
        "Left-click aircraft or list row to select · Right-click for Assume / Transfer / Marks · Click DEP/ARR cells to edit (Assumed only) · Drag labels to reposition · Drag to pan · Scroll to zoom"
    } else {
        "Left-click aircraft or list row to select · Right-click aircraft for ground/transfer actions · Click anchors to append route · Drag labels to reposition · Drag to pan · Scroll to zoom"
    }
}

#[must_use]
const fn picking_prompt(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{core::role::InstructorInteraction, sector::Anchor};
    use atc_shared::{AnchorCapability, AnchorSpeedClass};
    #[test]
    fn footer_only_shows_instructor_actions_and_picking_prompts_to_instructors() {
        let student = ClientRole::Student(StudentRoleState::JoinForm);
        let mut instructor = ClientRole::Instructor(Box::default());
        assert_eq!(
            status_bar_hint(&student),
            "Left-click aircraft or list row to select · Right-click for Assume / Transfer / Marks · Click DEP/ARR cells to edit (Assumed only) · Drag labels to reposition · Drag to pan · Scroll to zoom"
        );
        assert!(!status_bar_hint(&student).contains("anchor"));
        assert!(!status_bar_hint(&student).contains("route"));
        assert_eq!(
            status_bar_hint(&instructor),
            "Left-click aircraft or list row to select · Right-click aircraft for ground/transfer actions · Click anchors to append route · Drag labels to reposition · Drag to pan · Scroll to zoom"
        );
        assert_eq!(picking_prompt(&student, true, true, true), None);
        assert_eq!(picking_prompt(&instructor, true, true, true), None);
        for (mode, pushback_available, taxi_available, tdz_available, expected) in [
            (
                InteractionMode::PickRoute,
                true,
                true,
                true,
                "Click anchors to append route · Esc to cancel",
            ),
            (
                InteractionMode::PickRoute,
                true,
                false,
                true,
                "No taxi anchors for this airport · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(false),
                true,
                true,
                true,
                "Click a pushback anchor · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(true),
                true,
                true,
                true,
                "Click a pushback anchor for pushback and startup · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(false),
                false,
                true,
                true,
                "No pushback anchors for this airport · Esc to cancel",
            ),
            (
                InteractionMode::PickLanding {
                    option: atc_shared::aircraft::LandingOption::FullStop,
                },
                true,
                true,
                true,
                "Click a TDZ anchor for Full Stop · Esc to cancel",
            ),
            (
                InteractionMode::PickLanding {
                    option: atc_shared::aircraft::LandingOption::TouchAndGo,
                },
                true,
                true,
                false,
                "No TDZ anchors for this airport · Esc to cancel",
            ),
        ] {
            instructor.instructor_mut().unwrap().interaction.mode = mode;
            assert_eq!(
                picking_prompt(
                    &instructor,
                    pushback_available,
                    taxi_available,
                    tdz_available
                ),
                Some(expected)
            );
        }
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(AircraftId::new("ac_1")),
            mode: InteractionMode::pick_pushback(false),
            menu_anchor: None,
            ..Default::default()
        };
        let multi = Anchor {
            id: "PB-100".into(),
            lat_deg: 0.0,
            lon_deg: 0.0,
            position: [0.0; 2],
            speed_class: AnchorSpeedClass::Standard,
            capabilities: vec![
                AnchorCapability::PushbackFacing(90),
                AnchorCapability::PushbackFacing(270),
            ],
        };
        assert!(interaction.pick_pushback_target(0, &multi).is_none());
        instructor.instructor_mut().unwrap().interaction = interaction;
        assert_eq!(
            picking_prompt(&instructor, true, true, true),
            Some("Choose a pushback heading · Esc to cancel")
        );
        assert_eq!(picking_prompt(&student, true, true, true), None);
    }

    #[test]
    fn projects_runway_button_and_popover_only_for_joined_student() {
        use crate::{
            core::{
                runways::RunwayUse,
                workspace::{WorkspaceConfig, WorkspaceIntent, WorkspaceState},
            },
            sector,
        };
        use atc_shared::{
            ids::{PositionId, SessionHash, SessionId, StudentToken},
            protocol::{JoinStudentResponse, ServerEvent},
            role::StudentPositionType,
            session::{SessionState, SessionStatus},
        };
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(
            &manifest,
            "[GEO]\nF;ukbb.geo\n[RUNWAY]\nUKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
        )
        .unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::StartSectorLoad(manifest));
        workspace.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });

        let instructor_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(instructor_ws) = instructor_vm.screen else {
            panic!("expected instructor workspace");
        };
        assert!(instructor_ws.toolbar.runway_button.is_none());
        assert!(instructor_ws.toolbar.runway_picker.is_none());

        workspace.apply(WorkspaceIntent::ShowJoinForm);
        workspace.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        workspace.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id: sector_id.clone(),
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            })),
        });

        // Before the initial WebSocket snapshot seeds active runways, the picker stays hidden
        // and pre-snapshot edits cannot be accepted and then overwritten.
        let pre_seed_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(pre_seed_ws) = pre_seed_vm.screen else {
            panic!("expected student workspace");
        };
        assert!(pre_seed_ws.toolbar.runway_button.is_none());
        assert!(pre_seed_ws.toolbar.runway_picker.is_none());
        assert!(!workspace.apply(WorkspaceIntent::ToggleRunwayPicker).changed);
        assert!(
            !workspace
                .apply(WorkspaceIntent::ToggleActiveRunway {
                    runway: "18L".into(),
                    kind: RunwayUse::Dep,
                })
                .changed
        );

        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(SessionState {
                session_id: SessionId::new("sess_1"),
                name: "Test".into(),
                session_hash: SessionHash::new("join-X"),
                status: SessionStatus::Running,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
                atc_positions: Vec::new(),
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
                emulated_neighbors: Vec::new(),
                student_position: None,
                trainers: Vec::new(),
                aircraft: Vec::new(),
                active_runway: "36R".into(),
                metar: String::new(),
                transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
                server_time: OffsetDateTime::now_utc(),
                revision: 1,
            })),
        )));

        let closed_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(closed_ws) = closed_vm.screen else {
            panic!("expected student workspace");
        };
        let button = closed_ws.toolbar.runway_button.unwrap();
        assert_eq!(button.label.as_ref(), "RWY: 36R ▾");
        assert!(!button.open);
        assert!(button.has_active);
        assert!(closed_ws.toolbar.runway_picker.is_none());

        workspace.apply(WorkspaceIntent::ToggleRunwayPicker);
        workspace.apply(WorkspaceIntent::ToggleActiveRunway {
            runway: "36R".into(),
            kind: RunwayUse::Arr,
        });
        let open_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(open_ws) = open_vm.screen else {
            panic!("expected student workspace");
        };
        let button = open_ws.toolbar.runway_button.unwrap();
        assert_eq!(button.label.as_ref(), "RWY: D 36R ▾");
        assert!(button.open);
        assert!(button.has_active);
        let picker = open_ws.toolbar.runway_picker.unwrap();
        assert_eq!(picker.header.as_ref(), "UKBB · RUNWAYS IN USE");
        assert_eq!(picker.rows.len(), 2);
        assert!(picker.rows[1].dep_active && !picker.rows[1].arr_active);
    }

    #[test]
    fn projects_dep_arr_lists_read_only_for_instructor_and_live_sid_editor_for_student() {
        use crate::{
            core::{
                lists::{CellEditorBodyProps, EditableListCell, TrafficListKind},
                runways::RunwayUse,
                workspace::{WorkspaceConfig, WorkspaceIntent, WorkspaceState},
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
                MovementMode, PhysicalAircraftState, SquawkMode, StudentAircraftState,
                WakeTurbulenceCategory,
            },
            ground::GroundState,
            ids::{PositionId, SessionHash, SessionId, StudentToken},
            protocol::{JoinStudentResponse, ServerEvent},
            role::StudentPositionType,
            session::{SessionState, SessionStatus},
        };
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(
            &manifest,
            concat!(
                "[GEO]\n",
                "F;ukbb.geo\n",
                "[RUNWAY]\n",
                "UKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
                "UKBB;18R;36L;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
            ),
        )
        .unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        std::fs::write(
            include.join("ukbb.sid"),
            "UKBB;36R;BASO1R;BASOR;BASOR;\nUKBB;36L;BASO1S;BASOR;BASOR;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let dep = AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: "BASOR L984".into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg: 50.34,
                lon_deg: 30.89,
                heading_deg: 180.0,
                altitude_ft: 400.0,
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
            },
            student: StudentAircraftState {
                label_control: LabelControlState::Assumed,
                scratchpad: Some("HP B".into()),
                ..StudentAircraftState::default()
            },
            draft_path: None,
            active_path: None,
            revision: 1,
        };
        let snapshot = SessionState {
            session_id: SessionId::new("sess_1"),
            name: "Test".into(),
            session_hash: SessionHash::new("join-X"),
            status: SessionStatus::Running,
            sector_id: sector_id.clone(),
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
            atc_positions: Vec::new(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
            emulated_neighbors: Vec::new(),
            student_position: None,
            trainers: Vec::new(),
            aircraft: vec![dep],
            active_runway: "36R".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            server_time: OffsetDateTime::now_utc(),
            revision: 1,
        };

        // Instructor view: read-only lists with toolbar toggles.
        let mut instructor_ws = WorkspaceState::new(WorkspaceConfig::default());
        instructor_ws.apply(WorkspaceIntent::StartSectorLoad(manifest.clone()));
        instructor_ws.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector::load(&manifest).unwrap())),
        });
        instructor_ws.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot.clone())),
        )));
        instructor_ws.apply(WorkspaceIntent::ToggleTrafficList(
            TrafficListKind::Departures,
        ));
        let inst_vm = WorkspaceViewModel::project(&instructor_ws, Bounds::default());
        let ScreenViewModel::Workspace(inst) = inst_vm.screen else {
            panic!("expected instructor workspace");
        };
        assert_eq!(inst.toolbar.list_buttons.as_ref().unwrap()[0].label, "DEP (1)");
        let inst_lists = inst.traffic_lists.unwrap();
        assert!(inst_lists.read_only);
        assert!(inst_lists.active_editor.is_none());
        assert_eq!(
            inst_lists.departures.unwrap().rows[0].scratchpad.as_deref(),
            Some("HP B")
        );

        // Student view: SID editor live-filters candidates from active DEP runways.
        let mut student_ws = WorkspaceState::new(WorkspaceConfig::default());
        student_ws.apply(WorkspaceIntent::StartSectorLoad(manifest));
        student_ws.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        student_ws.apply(WorkspaceIntent::ShowJoinForm);
        student_ws.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        student_ws.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            })),
        });
        student_ws.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot)),
        )));
        student_ws.apply(WorkspaceIntent::OpenListCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_1"),
            cell: EditableListCell::Sid,
        });

        let stu_vm = WorkspaceViewModel::project(&student_ws, Bounds::default());
        let ScreenViewModel::Workspace(stu) = stu_vm.screen else {
            panic!("expected student workspace");
        };
        let editor = stu.traffic_lists.unwrap().active_editor.unwrap();
        let CellEditorBodyProps::Options { options, .. } = editor.body else {
            panic!("expected SID options");
        };
        assert_eq!(
            options
                .iter()
                .filter_map(|opt| opt.value.as_deref())
                .collect::<Vec<_>>(),
            vec!["BASO1R"]
        );

        // Enabling 36L DEP live-expands the SID picker candidates.
        student_ws.apply(WorkspaceIntent::ToggleActiveRunway {
            runway: "36L".into(),
            kind: RunwayUse::Dep,
        });
        let stu_vm_multi = WorkspaceViewModel::project(&student_ws, Bounds::default());
        let ScreenViewModel::Workspace(stu_multi) = stu_vm_multi.screen else {
            panic!("expected student workspace");
        };
        let editor = stu_multi.traffic_lists.unwrap().active_editor.unwrap();
        let CellEditorBodyProps::Options { options, .. } = editor.body else {
            panic!("expected SID options");
        };
        assert_eq!(
            options
                .iter()
                .filter_map(|opt| opt.value.as_deref())
                .collect::<Vec<_>>(),
            vec!["BASO1R", "BASO1S"]
        );
    }

    #[test]
    fn projects_position_login_then_transitions_to_workspace_with_student_transfer_menu() {
        use crate::{
            core::{
                student_menu::StudentMenuAction,
                visibility::AircraftVisibilityPolicy,
                workspace::{WorkspaceConfig, WorkspaceEffect, WorkspaceIntent, WorkspaceState},
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
                MovementMode, PendingTransfer, PhysicalAircraftState, SquawkMode,
                StudentAircraftState, WakeTurbulenceCategory,
            },
            ground::GroundState,
            ids::{AtcCallsign, PositionId, SessionHash, SessionId, StudentToken},
            protocol::{
                CommandRejectedPayload, JoinStudentResponse, ServerEvent, SessionUpdatedPayload,
                StudentCommand,
            },
            role::StudentPositionType,
            session::{AtcPosition, ConnectionState, SessionState, SessionStatus, StudentPosition},
        };
        use gpui::{point, px, size};
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(
            &manifest,
            concat!(
                "[GEO]\n",
                "F;ukbb.geo\n",
                "[RUNWAY]\n",
                "UKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
            ),
        )
        .unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::StartSectorLoad(manifest));
        workspace.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        workspace.apply(WorkspaceIntent::ShowJoinForm);
        workspace.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        workspace.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id: sector_id.clone(),
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            })),
        });

        let dep = AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: "BASOR".into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg: 50.34,
                lon_deg: 30.89,
                heading_deg: 180.0,
                altitude_ft: 400.0,
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                vertical_speed_fpm: 0.0,
                movement_mode: MovementMode::Parked,
                squawk_mode: SquawkMode::Standby,
                squawk_code: None,
                stand_label: None,
                ground_state: GroundState::Cleared,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
            },
            student: StudentAircraftState {
                label_control: LabelControlState::Free,
                pending_transfer: Some(PendingTransfer::Inbound {
                    from_position: AtcCallsign::new("UKBB_DEL"),
                }),
                ..StudentAircraftState::default()
            },
            draft_path: None,
            active_path: None,
            revision: 1,
        };

        // Snapshot arrives with position_callsign == None -> PositionLogin screen appears.
        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(SessionState {
                session_id: SessionId::new("sess_1"),
                name: "Test".into(),
                session_hash: SessionHash::new("join-X"),
                status: SessionStatus::Running,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
                atc_positions: vec![
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBV_CTR"),
                        frequency_mhz: "135.150".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_DEL"),
                        frequency_mhz: "130.275".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_GND"),
                        frequency_mhz: "118.050".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_1_TWR"),
                        frequency_mhz: "119.300".into(),
                    },
                ],
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
                emulated_neighbors: vec![AtcCallsign::new("UKBB_1_TWR")],
                student_position: Some(StudentPosition {
                    position_id: PositionId::new("pos_1"),
                    position_type: StudentPositionType::Gnd,
                    position_callsign: None,
                    frequency_mhz: None,
                    occupied: true,
                    connection_state: ConnectionState::Connected,
                }),
                trainers: Vec::new(),
                aircraft: vec![dep],
                active_runway: "36R".into(),
                metar: String::new(),
                transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
                server_time: OffsetDateTime::now_utc(),
                revision: 1,
            })),
        )));

        let login_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::PositionLogin(login) = login_vm.screen else {
            panic!("expected PositionLogin screen");
        };
        let ordered: Vec<_> = login
            .options
            .iter()
            .map(|opt| (opt.callsign.as_str(), opt.frequency_mhz.as_ref(), opt.is_airport, opt.selected))
            .collect();
        assert_eq!(
            ordered,
            vec![
                ("UKBB_DEL", "130.275", true, false),
                ("UKBB_GND", "118.050", true, true),
                ("UKBB_1_TWR", "119.300", true, false),
                ("UKBV_CTR", "135.150", false, false),
            ]
        );
        assert_eq!(login.confirm_label.as_ref(), "Log In as UKBB_GND");
        assert!(login.confirm_enabled);

        // Select UKBB_1_TWR instead, confirm -> emits SelectPosition, rejection unlocks retry.
        workspace.apply(WorkspaceIntent::SelectLoginPosition(AtcCallsign::new(
            "UKBB_1_TWR",
        )));
        let submit = workspace.apply(WorkspaceIntent::ConfirmPositionLogin);
        assert!(submit.effects.iter().any(|effect| matches!(
            effect,
            WorkspaceEffect::SendStudentCommand(cmd)
                if matches!(
                    cmd.as_ref(),
                    StudentCommand::SelectPosition { callsign } if callsign.as_str() == "UKBB_1_TWR"
                )
        )));
        let busy_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::PositionLogin(busy) = busy_vm.screen else {
            panic!("expected PositionLogin screen while submitting");
        };
        assert!(!busy.confirm_enabled);
        assert_eq!(busy.confirm_label.as_ref(), "Logging in…");

        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::CommandRejected(CommandRejectedPayload {
                correlation_id: "m1".into(),
                code: "bad_request".into(),
                message: "transient error".into(),
            }),
        )));
        let retry_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::PositionLogin(retry) = retry_vm.screen else {
            panic!("expected PositionLogin screen after rejection");
        };
        assert!(retry.confirm_enabled);

        // Server confirms SelectPosition via SessionUpdated -> smooth transition to Workspace
        // with updated TWR visibility policy, pre-seeded RWY picker, and student banner.
        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionUpdated(Box::new(SessionUpdatedPayload {
                status: None,
                active_runway: None,
                student_position: Some(StudentPosition {
                    position_id: PositionId::new("pos_1"),
                    position_type: StudentPositionType::Twr,
                    position_callsign: Some(AtcCallsign::new("UKBB_1_TWR")),
                    frequency_mhz: Some("119.300".into()),
                    occupied: true,
                    connection_state: ConnectionState::Connected,
                }),
                emulated_neighbors: None,
                revision: 2,
            })),
        )));
        assert!(matches!(
            workspace.visibility_policy(),
            AircraftVisibilityPolicy::Tower {
                aerodrome_lon_lat: Some(_)
            }
        ));
        let ws_vm = WorkspaceViewModel::project(
            &workspace,
            Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0))),
        );
        let ScreenViewModel::Workspace(ws) = ws_vm.screen else {
            panic!("expected live Workspace after SelectPosition acknowledgement");
        };
        assert!(ws.chrome.allow_aircraft_menu);
        assert_eq!(
            ws.toolbar.role_badge,
            Some(RoleBadgeProps {
                label: "STUDENT",
                tone: RoleBadgeTone::Student,
            })
        );
        assert_eq!(
            ws.toolbar.position_label.as_ref().map(AsRef::as_ref),
            Some("UKBB_1_TWR · 119.300")
        );
        assert!(ws.toolbar.runway_button.is_some());
        assert!(ws.toolbar.flight_plan_button.is_some());
        assert!(ws.toolbar.atc_neighbors_button.is_none());
        assert!(ws.toolbar.atc_neighbors_popover.is_none());
        assert!(ws.toolbar.transfers_button.is_none());
        assert!(ws.transfers_hud.is_none());
        assert!(ws
            .student
            .unwrap()
            .status_summary
            .as_ref()
            .ends_with("UKBB · 1 aircraft"));

        // Right-clicking inbound aircraft opens Student context menu with Accept/Reject.
        workspace.apply(WorkspaceIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_1")),
            anchor: point(px(120.0), px(120.0)),
        });
        let menu_vm = WorkspaceViewModel::project(
            &workspace,
            Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0))),
        );
        let ScreenViewModel::Workspace(menu_ws) = menu_vm.screen else {
            panic!("expected workspace");
        };
        let Some(AircraftMenuProps::Student(menu)) = menu_ws.menu else {
            panic!("expected student context menu");
        };
        assert_eq!(menu.rows[0].label.as_ref(), "Accept Transfer (← UKBB_DEL)");
        assert_eq!(menu.rows[0].action, Some(StudentMenuAction::AcceptTransfer));
        assert_eq!(menu.rows[1].label.as_ref(), "Reject Transfer");
        assert_eq!(menu.rows[1].action, Some(StudentMenuAction::RejectTransfer));
    }

    #[test]
    fn projects_instructor_atc_neighbors_popover_and_transfers_hud() {
        use crate::{
            core::{
                transfers::AtcNeighborGroup,
                workspace::{KeyCommand, WorkspaceConfig, WorkspaceEffect, WorkspaceIntent, WorkspaceState},
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
                MovementMode, PendingTransfer, PhysicalAircraftState, SquawkMode,
                StudentAircraftState, WakeTurbulenceCategory,
            },
            ground::GroundState,
            ids::{AtcCallsign, PositionId, SessionHash, SessionId},
            protocol::{ServerEvent, SessionUpdatedPayload, TrainerCommand},
            role::StudentPositionType,
            session::{AtcPosition, ConnectionState, SessionState, SessionStatus, StudentPosition},
        };
        use gpui::{point, px, size};
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::StartSectorLoad(manifest));
        workspace.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });

        // Before a session starts, instructor toolbar omits [ATC] and [TRF] toggles.
        let local_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(local_ws) = local_vm.screen else {
            panic!("expected workspace");
        };
        assert!(local_ws.toolbar.atc_neighbors_button.is_none());
        assert!(local_ws.toolbar.transfers_button.is_none());

        let make_ac = |id: &str, callsign: &str, pending: Option<PendingTransfer>| AircraftState {
            aircraft_id: AircraftId::new(id),
            origin: AircraftOrigin::Scenario,
            callsign: callsign.into(),
            aircraft_type: "A320".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EPWA".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: String::new(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg: 50.34,
                lon_deg: 30.89,
                heading_deg: 0.0,
                altitude_ft: 0.0,
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                vertical_speed_fpm: 0.0,
                movement_mode: MovementMode::Holding,
                squawk_mode: SquawkMode::Standby,
                squawk_code: None,
                stand_label: None,
                ground_state: GroundState::TaxiOut,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
            },
            student: StudentAircraftState {
                label_control: if matches!(pending, Some(PendingTransfer::Outbound { .. })) {
                    LabelControlState::Assumed
                } else {
                    LabelControlState::Free
                },
                pending_transfer: pending,
                ..Default::default()
            },
            draft_path: None,
            active_path: None,
            revision: 1,
        };

        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(SessionState {
                session_id: SessionId::new("sess_1"),
                name: "Test".into(),
                session_hash: SessionHash::new("join-X"),
                status: SessionStatus::Running,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
                atc_positions: vec![
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_GND"),
                        frequency_mhz: "118.050".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_DEL"),
                        frequency_mhz: "130.275".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_1_TWR"),
                        frequency_mhz: "119.300".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBV_CTR"),
                        frequency_mhz: "135.150".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKKK_GND"),
                        frequency_mhz: "119.000".into(),
                    },
                ],
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
                emulated_neighbors: vec![AtcCallsign::new("UKBB_DEL")],
                student_position: Some(StudentPosition {
                    position_id: PositionId::new("pos_1"),
                    position_type: StudentPositionType::Gnd,
                    position_callsign: Some(AtcCallsign::new("UKBB_GND")),
                    frequency_mhz: Some("118.050".into()),
                    occupied: true,
                    connection_state: ConnectionState::Connected,
                }),
                trainers: Vec::new(),
                aircraft: vec![
                    make_ac(
                        "ac_1",
                        "WZZ915",
                        Some(PendingTransfer::Outbound {
                            to_position: AtcCallsign::new("UKBB_1_TWR"),
                        }),
                    ),
                    make_ac(
                        "ac_2",
                        "AUI5101",
                        Some(PendingTransfer::Inbound {
                            from_position: AtcCallsign::new("UKBB_DEL"),
                        }),
                    ),
                ],
                active_runway: "36R".into(),
                metar: String::new(),
                transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
                server_time: OffsetDateTime::now_utc(),
                revision: 1,
            })),
        )));

        // Open ATC neighbors popover -> emits filter effect, shows Airport + FIR, locks student.
        let open_atc = workspace.apply(WorkspaceIntent::ToggleAtcNeighbors);
        assert!(open_atc
            .effects
            .iter()
            .any(|e| matches!(e, WorkspaceEffect::OpenAtcNeighborsFilter { .. })));

        let vm = WorkspaceViewModel::project(
            &workspace,
            Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0))),
        );
        let ScreenViewModel::Workspace(ws) = vm.screen else {
            panic!("expected workspace");
        };
        assert_eq!(
            ws.toolbar.atc_neighbors_button.as_ref().unwrap().label.as_ref(),
            "ATC: DEL ▾"
        );
        let popover = ws.toolbar.atc_neighbors_popover.as_ref().unwrap();
        assert_eq!(popover.header.as_ref(), "EMULATED [ATC] (1)");
        assert_eq!(popover.rows.len(), 4);
        assert!(popover.rows[0].locked_by_student);
        assert_eq!(popover.rows[3].group, AtcNeighborGroup::Fir);
        assert_eq!(
            ws.toolbar.transfers_button.as_ref().unwrap().label.as_ref(),
            "TRF (2)"
        );
        assert!(ws.transfers_hud.is_none());

        // Filter reveals off-airport UKKK_GND; toggling UKBB_1_TWR sends SetEmulatedNeighbors.
        workspace.apply(WorkspaceIntent::SetAtcNeighborsFilter("ukkk".into()));
        let filtered_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(filtered_ws) = filtered_vm.screen else {
            panic!("expected workspace");
        };
        assert_eq!(
            filtered_ws.toolbar.atc_neighbors_popover.unwrap().rows[0]
                .callsign
                .as_str(),
            "UKKK_GND"
        );

        let toggle_twr = workspace.apply(WorkspaceIntent::ToggleEmulatedNeighbor(
            AtcCallsign::new("UKBB_1_TWR"),
        ));
        assert!(toggle_twr.effects.iter().any(|e| matches!(
            e,
            WorkspaceEffect::SendTrainerCommand(cmd)
                if matches!(
                    cmd.as_ref(),
                    TrainerCommand::SetEmulatedNeighbors { positions }
                        if positions == &[AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR")]
                )
        )));

        // Escape dismisses ATC popover without clearing selection.
        let esc = workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default()));
        assert!(esc
            .effects
            .iter()
            .any(|e| matches!(e, WorkspaceEffect::CloseAtcNeighborsFilter)));

        // Server updates emulated_neighbors & instructor opens TRANSFERS HUD.
        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionUpdated(Box::new(SessionUpdatedPayload {
                status: None,
                active_runway: None,
                student_position: None,
                emulated_neighbors: Some(vec![
                    AtcCallsign::new("UKBB_DEL"),
                    AtcCallsign::new("UKBB_1_TWR"),
                ]),
                revision: 2,
            })),
        )));
        workspace.apply(WorkspaceIntent::ToggleTransfersHud);
        let hud_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(hud_ws) = hud_vm.screen else {
            panic!("expected workspace");
        };
        assert_eq!(
            hud_ws.toolbar.atc_neighbors_button.unwrap().label.as_ref(),
            "ATC: DEL, TWR1 ▾"
        );
        let hud = hud_ws.transfers_hud.unwrap();
        assert_eq!(hud.header.as_ref(), "TRANSFERS (2)");
        assert_eq!(hud.from_student[0].callsign.as_ref(), "WZZ915");
        assert_eq!(hud.to_student[0].callsign.as_ref(), "AUI5101");
    }

    #[test]
    fn toolbar_toggles_turn_ctr_boundaries_and_vfr_points_on_and_off_on_the_map() {
        use crate::{
            core::{
                airspace::AirspaceLayer,
                workspace::{WorkspaceConfig, WorkspaceIntent, WorkspaceState},
            },
            sector,
        };

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("TEST.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(
            &manifest,
            "[GEO]\nF;zzbb.geo\n[ARTCC LOW]\nT;ZZBB_CTR;50.4;30.8;\nT;ZZBB_CTR;50.4;31.0;\nT;ZZBB_CTR;50.2;31.0;\nT;ZZBB_CTR;50.4;30.8;\n",
        )
        .unwrap();
        std::fs::write(include.join("zzbb.geo"), "50.34;30.89;50.35;30.90;RUNWAY;\n").unwrap();
        std::fs::write(include.join("zzbb.vfi"), "BRAVO;3000;50.40;30.95;\n").unwrap();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::StartSectorLoad(manifest.clone()));
        workspace.apply(WorkspaceIntent::SectorLoaded {
            file_name: "TEST.isc".into(),
            result: Ok(Box::new(sector::load(&manifest).unwrap())),
        });
        let project = |workspace: &WorkspaceState| {
            let ScreenViewModel::Workspace(map) =
                WorkspaceViewModel::project(workspace, Bounds::default()).screen
            else {
                panic!("expected workspace");
            };
            let rows = map.toolbar.airspace_popover.map(|popover| {
                popover
                    .rows
                    .into_iter()
                    .map(|row| (row.layer, row.active))
                    .collect::<Vec<_>>()
            });
            (map.toolbar.airspace_button, rows, map.airspace)
        };

        let (button, popover, paint) = project(&workspace);
        assert_eq!(button.as_ref().map(|b| b.active_count), Some(2));
        assert!(popover.is_none());
        assert!(paint.ctr_boundaries && paint.vfr_points && !paint.traffic_patterns);

        assert!(workspace.apply(WorkspaceIntent::ToggleAirspaceMenu).changed);
        let (_, popover, _) = project(&workspace);
        assert_eq!(
            popover,
            Some(vec![
                (AirspaceLayer::CtrBoundaries, true),
                (AirspaceLayer::VfrPoints, true),
            ])
        );

        assert!(
            workspace
                .apply(WorkspaceIntent::ToggleAirspaceLayer(AirspaceLayer::CtrBoundaries))
                .changed
        );
        let (_, _, paint) = project(&workspace);
        assert!(!paint.ctr_boundaries && paint.vfr_points);

        workspace.apply(WorkspaceIntent::ToggleAirspaceLayer(AirspaceLayer::VfrPoints));
        let (button, popover, paint) = project(&workspace);
        assert_eq!(button.as_ref().map(|b| b.active_count), Some(0));
        assert_eq!(
            popover,
            Some(vec![
                (AirspaceLayer::CtrBoundaries, false),
                (AirspaceLayer::VfrPoints, false),
            ])
        );
        assert!(!paint.ctr_boundaries && !paint.vfr_points);

        assert!(workspace.apply(WorkspaceIntent::DismissAirspaceMenu).changed);
        let (_, popover, _) = project(&workspace);
        assert!(popover.is_none());
    }

    #[test]
    fn projects_airport_sidebar_only_for_local_instructor() {
        use crate::{
            core::workspace::{
                HostStartedPayload, WorkspaceConfig, WorkspaceIntent, WorkspaceState,
            },
            sector,
        };
        use atc_shared::{
            ids::{PositionId, SessionHash, SessionId, StudentToken},
            protocol::{JoinStudentResponse, ServerEvent},
            role::StudentPositionType,
            session::{SessionState, SessionStatus},
        };
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\nF;ukkk.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        std::fs::write(
            include.join("ukkk.geo"),
            "50.40;30.45;50.41;30.46;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        // Empty local workspace has no sector, so no sidebar.
        let mut instructor = WorkspaceState::new(WorkspaceConfig::default());
        let ScreenViewModel::Workspace(empty_ws) =
            WorkspaceViewModel::project(&instructor, Bounds::default()).screen
        else {
            panic!("expected workspace");
        };
        assert!(empty_ws.sidebar.is_none());

        // Local instructor with a loaded sector sees the AIRPORTS sidebar and can switch airports.
        instructor.apply(WorkspaceIntent::StartSectorLoad(manifest.clone()));
        instructor.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector::load(&manifest).unwrap())),
        });
        let ScreenViewModel::Workspace(local_ws) =
            WorkspaceViewModel::project(&instructor, Bounds::default()).screen
        else {
            panic!("expected workspace");
        };
        let sidebar = local_ws
            .sidebar
            .expect("local instructor should see sidebar");
        assert_eq!(sidebar.airports.len(), 2);
        assert_eq!(sidebar.selected, 0);

        instructor.apply(WorkspaceIntent::NextAirport);
        let ScreenViewModel::Workspace(switched_ws) =
            WorkspaceViewModel::project(&instructor, Bounds::default()).screen
        else {
            panic!("expected workspace");
        };
        assert_eq!(switched_ws.sidebar.unwrap().selected, 1);

        // Starting to host hides the sidebar immediately.
        instructor.apply(WorkspaceIntent::HostSessionRequested);
        let ScreenViewModel::Workspace(starting_ws) =
            WorkspaceViewModel::project(&instructor, Bounds::default()).screen
        else {
            panic!("expected workspace");
        };
        assert!(starting_ws.sidebar.is_none());

        // If host startup fails, returning to Local restores the sidebar.
        instructor.apply(WorkspaceIntent::HostStarted(Err("bind failed".into())));
        let ScreenViewModel::Workspace(recovered_ws) =
            WorkspaceViewModel::project(&instructor, Bounds::default()).screen
        else {
            panic!("expected workspace");
        };
        assert!(recovered_ws.sidebar.is_some());

        // Active hosting keeps the sidebar hidden.
        instructor.apply(WorkspaceIntent::HostSessionRequested);
        instructor.apply(WorkspaceIntent::HostStarted(Ok(Box::new(
            HostStartedPayload {
                address: "http://127.0.0.1:8080".into(),
                join_string: "join-X".into(),
                session_id: SessionId::new("sess_1"),
                trainer_token: "trn_1".into(),
            },
        ))));
        let ScreenViewModel::Workspace(hosting_ws) =
            WorkspaceViewModel::project(&instructor, Bounds::default()).screen
        else {
            panic!("expected workspace");
        };
        assert!(hosting_ws.sidebar.is_none());

        // Joined student in a live session also has no sidebar.
        let mut student = WorkspaceState::new(WorkspaceConfig::default());
        student.apply(WorkspaceIntent::StartSectorLoad(manifest));
        student.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        student.apply(WorkspaceIntent::ShowJoinForm);
        student.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        student.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id: sector_id.clone(),
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            })),
        });
        student.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(SessionState {
                session_id: SessionId::new("sess_1"),
                name: "Test".into(),
                session_hash: SessionHash::new("join-X"),
                status: SessionStatus::Running,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
                atc_positions: Vec::new(),
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
                emulated_neighbors: Vec::new(),
                student_position: None,
                trainers: Vec::new(),
                aircraft: Vec::new(),
                active_runway: "36R".into(),
                metar: String::new(),
                transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
                server_time: OffsetDateTime::now_utc(),
                revision: 1,
            })),
        )));
        let ScreenViewModel::Workspace(student_ws) =
            WorkspaceViewModel::project(&student, Bounds::default()).screen
        else {
            panic!("expected student workspace");
        };
        assert!(student_ws.sidebar.is_none());
    }

    #[test]
    fn projects_flight_plan_strip_and_session_context_chrome_for_both_roles() {
        use crate::{
            core::{
                context_menu::MenuAction,
                student_menu::StudentMenuAction,
                workspace::{
                    HostStartedPayload, WorkspaceConfig, WorkspaceIntent, WorkspaceState,
                },
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, MovementMode,
                PhysicalAircraftState, SquawkMode, StudentAircraftState, WakeTurbulenceCategory,
            },
            ground::GroundState,
            ids::{AtcCallsign, PositionId, SessionHash, SessionId, StudentToken},
            protocol::{JoinStudentResponse, ServerEvent},
            role::StudentPositionType,
            session::{AtcPosition, ConnectionState, SessionState, SessionStatus, StudentPosition},
        };
        use gpui::{point, px, size};
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let ground_dep = AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: Some("EGKK".into()),
                cruise_altitude_ft: Some(36_000),
                route: "KAFEL L984 SUI UN858 ERSIL".into(),
                remarks: "PBN/B1D1O1S1 REG/UR-PSF".into(),
            },
            physical: PhysicalAircraftState {
                lat_deg: 50.34,
                lon_deg: 30.89,
                heading_deg: 180.0,
                altitude_ft: 420.0,
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                vertical_speed_fpm: 0.0,
                movement_mode: MovementMode::Parked,
                squawk_mode: SquawkMode::Standby,
                squawk_code: None,
                stand_label: Some("100".into()),
                ground_state: GroundState::Cleared,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        };
        let airborne = AircraftState {
            aircraft_id: AircraftId::new("ac_2"),
            callsign: "DLH999".into(),
            physical: PhysicalAircraftState {
                ground_state: GroundState::Flight,
                stand_label: None,
                ..ground_dep.physical.clone()
            },
            ..ground_dep.clone()
        };
        let metar = "UKBB 171200Z 02008KT 9999 FEW030 SCT060 18/11 Q1018";
        let snapshot = SessionState {
            session_id: SessionId::new("sess_1"),
            name: "Test".into(),
            session_hash: SessionHash::new("join-X"),
            status: SessionStatus::Running,
            sector_id: sector_id.clone(),
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
            atc_positions: vec![AtcPosition {
                callsign: AtcCallsign::new("UKBB_GND"),
                frequency_mhz: "118.050".into(),
            }],
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
            emulated_neighbors: Vec::new(),
            student_position: Some(StudentPosition {
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                position_callsign: Some(AtcCallsign::new("UKBB_GND")),
                frequency_mhz: Some("118.050".into()),
                occupied: true,
                connection_state: ConnectionState::Connected,
            }),
            trainers: Vec::new(),
            aircraft: vec![ground_dep, airborne],
            active_runway: "36R".into(),
            metar: metar.into(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            server_time: OffsetDateTime::now_utc(),
            revision: 1,
        };
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)));

        // Student role: sees STUDENT badge, UKBB_GND · 118.050, METAR, visible count (1, hiding Flight).
        let mut student = WorkspaceState::new(WorkspaceConfig::default());
        student.apply(WorkspaceIntent::StartSectorLoad(manifest.clone()));
        student.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector::load(&manifest).unwrap())),
        });
        student.apply(WorkspaceIntent::ShowJoinForm);
        student.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        student.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            })),
        });
        student.apply(WorkspaceIntent::WebSocketConnected);
        student.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot.clone())),
        )));

        let ScreenViewModel::Workspace(stu_initial) =
            WorkspaceViewModel::project(&student, map).screen
        else {
            panic!("expected student workspace");
        };
        assert_eq!(
            stu_initial.toolbar.role_badge,
            Some(RoleBadgeProps {
                label: "STUDENT",
                tone: RoleBadgeTone::Student,
            })
        );
        assert_eq!(
            stu_initial
                .toolbar
                .position_label
                .as_ref()
                .map(AsRef::as_ref),
            Some("UKBB_GND · 118.050")
        );
        assert!(stu_initial.toolbar.flight_plan_button.is_some());
        assert!(!stu_initial.toolbar.flight_plan_button.unwrap().open);
        assert!(stu_initial.flight_plan.is_none());
        let banner = stu_initial.student.expect("student session banner");
        assert_eq!(banner.metar.as_ref().map(AsRef::as_ref), Some(metar));
        assert_eq!(
            banner.status_summary.as_ref(),
            "CONNECTED · UKBB · 1 aircraft"
        );

        // Toggle [FPL] with no selection shows empty state; right-click -> View Flight Plan opens with data.
        student.apply(WorkspaceIntent::ToggleFlightPlan);
        let ScreenViewModel::Workspace(stu_empty_fpl) =
            WorkspaceViewModel::project(&student, map).screen
        else {
            panic!("expected student workspace");
        };
        assert!(stu_empty_fpl.flight_plan.unwrap().plan.is_none());

        student.apply(WorkspaceIntent::CloseFlightPlan);
        student.apply(WorkspaceIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_1")),
            anchor: point(px(100.0), px(100.0)),
        });
        student.apply(WorkspaceIntent::ChooseStudentMenuAction(
            StudentMenuAction::ViewFlightPlan,
        ));
        let ScreenViewModel::Workspace(stu_fpl) =
            WorkspaceViewModel::project(&student, map).screen
        else {
            panic!("expected student workspace");
        };
        assert!(stu_fpl.toolbar.flight_plan_button.unwrap().open);
        let plan = stu_fpl
            .flight_plan
            .expect("flight plan overlay")
            .plan
            .expect("selected aircraft flight plan");
        assert_eq!(plan.callsign.as_ref(), "AUI101");
        assert_eq!(plan.type_and_wake.as_ref(), "B738/M");
        assert_eq!(plan.adep.as_ref(), "UKBB");
        assert_eq!(plan.ades.as_ref(), "EGLL");
        assert_eq!(plan.altn.as_ref(), "EGKK");
        assert_eq!(plan.rfl.as_ref(), "FL360");
        assert_eq!(plan.stand.as_ref(), "100");
        assert_eq!(plan.route.as_ref(), "KAFEL L984 SUI UN858 ERSIL");
        assert_eq!(plan.remarks.as_ref(), "PBN/B1D1O1S1 REG/UR-PSF");

        // Instructor role: sees INSTRUCTOR badge, host banner with student callsign + METAR + 2 aircraft,
        // and can open Flight Plan via context menu even for the airborne Flight aircraft.
        let mut instructor = WorkspaceState::new(WorkspaceConfig::default());
        instructor.apply(WorkspaceIntent::StartSectorLoad(manifest));
        instructor.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        instructor.apply(WorkspaceIntent::HostSessionRequested);
        instructor.apply(WorkspaceIntent::HostStarted(Ok(Box::new(
            HostStartedPayload {
                address: "http://127.0.0.1:8080".into(),
                join_string: "join-X".into(),
                session_id: SessionId::new("sess_1"),
                trainer_token: "trn_1".into(),
            },
        ))));
        instructor.apply(WorkspaceIntent::WebSocketConnected);
        instructor.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot)),
        )));
        instructor.apply(WorkspaceIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_2")),
            anchor: point(px(150.0), px(150.0)),
        });
        instructor.apply(WorkspaceIntent::ChooseAircraftMenuAction(
            MenuAction::ViewFlightPlan,
        ));

        let ScreenViewModel::Workspace(inst_ws) =
            WorkspaceViewModel::project(&instructor, map).screen
        else {
            panic!("expected instructor workspace");
        };
        assert_eq!(
            inst_ws.toolbar.role_badge,
            Some(RoleBadgeProps {
                label: "INSTRUCTOR",
                tone: RoleBadgeTone::Instructor,
            })
        );
        assert!(inst_ws.toolbar.position_label.is_none());
        assert!(inst_ws.toolbar.runway_button.is_none());
        assert!(inst_ws.toolbar.atc_neighbors_button.is_some());
        assert!(inst_ws.toolbar.transfers_button.is_some());
        assert!(inst_ws.toolbar.flight_plan_button.unwrap().open);
        let host = inst_ws.host.expect("host banner");
        assert_eq!(host.summary.as_ref(), "UKBB · 2 aircraft");
        assert_eq!(
            host.student_label.as_ref().map(AsRef::as_ref),
            Some("Student: UKBB_GND (118.050)")
        );
        assert_eq!(host.metar.as_ref().map(AsRef::as_ref), Some(metar));
        let inst_plan = inst_ws
            .flight_plan
            .expect("instructor flight plan overlay")
            .plan
            .expect("instructor selected flight plan");
        assert_eq!(inst_plan.callsign.as_ref(), "DLH999");
        assert_eq!(inst_plan.stand.as_ref(), "---");
    }
}
