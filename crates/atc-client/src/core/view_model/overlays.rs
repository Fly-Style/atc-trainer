use crate::{
    core::{
        flight_plan::{
            flight_plan_overlay_props, FlightPlanButtonProps, FlightPlanOverlayProps,
        },
        instructor::{
            menu::{context_menu_props, ContextMenuProps},
            panel::{control_panel_props, ControlPanelProps},
            pushback::{pushback_popover, PushbackPopoverProps},
            transfer::{
                atc_neighbors_button_props, atc_neighbors_popover_props, pending_transfer_count,
                transfers_button_props, transfers_hud_props, AtcNeighborsButtonProps,
                AtcNeighborsPopoverProps, TransfersButtonProps, TransfersHudProps,
            },
        },
        lists::{
            build_lists, list_toggle_buttons, traffic_lists_overlay_props, ListQuery,
            ListToggleButtonProps, TrafficListsOverlayProps,
        },
        map::camera::{project_map_point, viewport},
        role::InstructorInteraction,
        student::{
            marks::cell_editor_props,
            menu::{student_menu_props, StudentMenuContext, StudentMenuProps},
            runways::{
                runway_button_props, runway_picker_props, RunwayButtonProps, RunwayPickerProps,
            },
        },
        visibility::AircraftVisibilityPolicy,
    },
    sector::Anchor,
};

use super::ProjectionContext;

pub(crate) enum AircraftMenuProps {
    Instructor(ContextMenuProps),
    Student(StudentMenuProps),
}

pub(super) struct OverlayProjection<'a> {
    pub menu: Option<AircraftMenuProps>,
    pub control_panel: Option<ControlPanelProps>,
    pub pushback: Option<PushbackPopoverProps<'a>>,
    pub runway_button: Option<RunwayButtonProps>,
    pub runway_picker: Option<RunwayPickerProps>,
    pub atc_neighbors_button: Option<AtcNeighborsButtonProps>,
    pub atc_neighbors_popover: Option<AtcNeighborsPopoverProps>,
    pub transfers_button: Option<TransfersButtonProps>,
    pub transfers_hud: Option<TransfersHudProps>,
    pub list_buttons: Option<[ListToggleButtonProps; 2]>,
    pub traffic_lists: Option<TrafficListsOverlayProps>,
    pub flight_plan_button: Option<FlightPlanButtonProps>,
    pub flight_plan: Option<FlightPlanOverlayProps>,
    pub has_overlay: bool,
}

pub(super) fn project_overlays<'a>(
    ctx: &ProjectionContext<'a>,
    anchors: &[Anchor],
) -> OverlayProjection<'a> {
    let target = ctx
        .interaction
        .and_then(InstructorInteraction::pushback_target_index);
    let menu = project_aircraft_menu(ctx);
    let control_panel = ctx.selected_aircraft_state.and_then(|aircraft| {
        ctx.state
            .with_ops_context(aircraft, |ops| control_panel_props(ctx.state.role(), Some(ops), ctx.map))
    });
    let pushback = ctx.interaction.and_then(|interaction| {
        let anchor = anchors.get(target?)?;
        let transform = ctx
            .state
            .camera
            .layout(ctx.state.airport_bounds?, viewport(ctx.map));
        let center = project_map_point(transform, ctx.map.origin, anchor.position);
        pushback_popover(interaction, center, ctx.map)
    });

    let (atc_neighbors_button, atc_neighbors_popover, transfers_button, transfers_hud) =
        project_instructor_transfer_controls(ctx);

    let student_interaction = ctx
        .admitted_student
        .filter(|interaction| interaction.runways_seeded);
    let runway_button = student_interaction
        .zip(ctx.active_runways)
        .map(|(interaction, active)| runway_button_props(active, interaction.runway_picker_open));
    let runway_picker = student_interaction
        .filter(|interaction| interaction.runway_picker_open)
        .zip(ctx.picker_airport.zip(ctx.active_runways))
        .map(|(_, (picker_airport, active))| runway_picker_props(picker_airport, active));

    let (list_buttons, traffic_lists, flight_plan_button, flight_plan) =
        project_traffic_lists_and_fpl(ctx);

    let has_overlay = control_panel.is_some()
        || ctx
            .interaction
            .is_some_and(|interaction| interaction.menu.is_some() || target.is_some())
        || ctx
            .admitted_student
            .is_some_and(|student| student.menu.is_some());

    OverlayProjection {
        menu,
        control_panel,
        pushback,
        runway_button,
        runway_picker,
        atc_neighbors_button,
        atc_neighbors_popover,
        transfers_button,
        transfers_hud,
        list_buttons,
        traffic_lists,
        flight_plan_button,
        flight_plan,
        has_overlay,
    }
}

fn project_aircraft_menu(ctx: &ProjectionContext<'_>) -> Option<AircraftMenuProps> {
    ctx.interaction
        .and_then(|interaction| {
            interaction.menu.as_ref()?;
            let target = ctx.selected_aircraft_state?;
            ctx.state
                .with_ops_context(target, |ops| context_menu_props(interaction, ops, ctx.map))
                .map(AircraftMenuProps::Instructor)
        })
        .or_else(|| {
            let student_interaction = ctx.admitted_student?;
            student_interaction.menu.as_ref()?;
            let session = ctx.session?;
            let target = ctx.selected_aircraft_state?;
            let editor_airport = ctx.picker_airport.or(ctx.airport);
            let sid_candidates = ctx.state.sid_candidates_for_aircraft(target);
            let menu_ctx = StudentMenuContext {
                aircraft: target,
                airport: editor_airport,
                active_runways: ctx.active_runways,
                sid_candidates: &sid_candidates,
                emulated_neighbors: &session.state.emulated_neighbors,
                atc_positions: &session.state.atc_positions,
            };
            student_menu_props(student_interaction, &menu_ctx, ctx.map)
                .map(AircraftMenuProps::Student)
        })
}

fn project_instructor_transfer_controls(
    ctx: &ProjectionContext<'_>,
) -> (
    Option<AtcNeighborsButtonProps>,
    Option<AtcNeighborsPopoverProps>,
    Option<TransfersButtonProps>,
    Option<TransfersHudProps>,
) {
    let (Some(instructor_role), Some(session)) = (ctx.instructor, ctx.session) else {
        return (None, None, None, None);
    };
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
    let trf_button = transfers_button_props(pending_count, instructor_role.transfers_hud_open);
    let trf_hud = instructor_role
        .transfers_hud_open
        .then(|| transfers_hud_props(&session.state.aircraft, ctx.selected_aircraft));
    (Some(button), popover, Some(trf_button), trf_hud)
}

fn project_traffic_lists_and_fpl(
    ctx: &ProjectionContext<'_>,
) -> (
    Option<[ListToggleButtonProps; 2]>,
    Option<TrafficListsOverlayProps>,
    Option<FlightPlanButtonProps>,
    Option<FlightPlanOverlayProps>,
) {
    let (Some(source), Some(viewed_airport)) = (ctx.traffic_source.as_ref(), ctx.airport) else {
        return (None, None, None, None);
    };
    let lists_state = ctx.state.lists();
    let projection = build_lists(&ListQuery {
        required_airport: ctx.required_airport(),
        viewed_airport,
        aircraft: ctx.state.aircraft(),
        visibility: ctx.visibility,
        dep_filter: lists_state.departures.filter,
        arr_filter: lists_state.arrivals.filter,
        selected_aircraft: ctx.selected_aircraft,
        transition_altitude_ft: source.transition_altitude_ft(),
        include_departures: lists_state.departures.open && !lists_state.departures.collapsed,
        include_arrivals: lists_state.arrivals.open && !lists_state.arrivals.collapsed,
    });
    let show_altitude = matches!(ctx.visibility, AircraftVisibilityPolicy::Tower { .. })
        || projection
            .departures
            .iter()
            .any(|row| row.altitude_label.is_some())
        || projection
            .arrivals
            .iter()
            .any(|row| row.altitude_label.is_some());
    let buttons = list_toggle_buttons(lists_state, &projection);
    let read_only = ctx.admitted_student.is_none();
    let edit_hint = ctx
        .admitted_student
        .and_then(|student| student.edit_hint.clone());
    let active_editor = ctx
        .admitted_student
        .and_then(|student| student.active_cell_editor.as_ref())
        .and_then(|editor| {
            let target = ctx
                .state
                .aircraft()
                .iter()
                .find(|entry| entry.aircraft_id == editor.aircraft_id)?;
            let editor_airport = ctx.picker_airport.unwrap_or(viewed_airport);
            let sid_candidates = ctx.state.sid_candidates_for_aircraft(target);
            cell_editor_props(
                editor,
                target,
                editor_airport,
                ctx.active_runways,
                &sid_candidates,
            )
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
    let visible_selected = ctx
        .selected_aircraft_state
        .filter(|aircraft| ctx.visibility.is_visible(aircraft));
    let fpl_button = FlightPlanButtonProps {
        open: ctx.state.flight_plan_open,
    };
    let fpl_overlay = flight_plan_overlay_props(ctx.state.flight_plan_open, visible_selected);
    (Some(buttons), overlay, Some(fpl_button), fpl_overlay)
}
