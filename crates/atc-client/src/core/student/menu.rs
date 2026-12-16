use atc_shared::{
    aircraft::{
        AircraftState, FlightRuleType, LabelControlState, PendingTransfer, StudentAircraftState,
    },
    ids::AtcCallsign,
    protocol::StudentCommand,
    session::AtcPosition,
};
use gpui::{px, Bounds, Pixels, SharedString};

use crate::{
    core::{
        instructor::transfer::short_position_tag,
        lists::{format_climb_altitude, ListBucket},
        menu::{menu_bounds, neighbor_frequency, MenuRow, MenuTone},
        role::StudentInteraction,
        student::{
            marks::{
                can_edit_map_mark, cell_editor_body_props, menu_bucket, status_choices_for_bucket,
                CellEditorBodyProps, EditableListCell, MarkEditorHost,
            },
            runways::ActiveRunways,
        },
    },
    sector::{Airport, SidProcedure},
};

const STUDENT_MENU_WIDTH: Pixels = px(256.0);

/// Non-interactive cue shown in the student context menu when marks cannot be edited yet.
pub const ASSUME_TO_EDIT_CUE: &str = "Assume to edit";

/// Borrowed context for projecting the student aircraft context menu.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StudentMenuContext<'a> {
    pub aircraft: &'a AircraftState,
    pub airport: Option<&'a Airport>,
    pub active_runways: Option<&'a ActiveRunways>,
    pub sid_candidates: &'a [&'a SidProcedure],
    pub emulated_neighbors: &'a [AtcCallsign],
    pub atc_positions: &'a [AtcPosition],
}

/// Semantic action emitted when a student clicks an enabled row in the aircraft context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudentMenuAction {
    Assume,
    Release,
    AcceptTransfer,
    RejectTransfer,
    ToggleTransferSubmenu,
    InitiateTransfer(AtcCallsign),
    CancelTransfer,
    ToggleMarkEditor(EditableListCell),
    ViewFlightPlan,
}

/// Read-only inline mark editor expanded directly beneath its mark row inside the student menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StudentMenuEditorProps {
    pub body: CellEditorBodyProps,
    pub row_index: usize,
    pub cell: EditableListCell,
}

/// Read-only view-model props for the student aircraft context menu.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StudentMenuProps {
    pub bounds: Bounds<Pixels>,
    pub header: SharedString,
    pub rows: Vec<MenuRow<StudentMenuAction>>,
    pub active_editor: Option<StudentMenuEditorProps>,
}

/// Outcome of applying a [`StudentMenuAction`] against the current aircraft and session state.
#[derive(Debug)]
pub enum StudentMenuOutcome {
    Ignored,
    Dismissed,
    SubmenuToggled,
    ToggleMarkEditor(EditableListCell),
    OpenFlightPlan,
    DispatchCommand(StudentCommand),
}

fn mark_detail(value: &str, open: bool) -> SharedString {
    let arrow = if open { "▾" } else { "▸" };
    format!("{value} {arrow}").into()
}

fn append_mark_rows(
    rows: &mut Vec<MenuRow<StudentMenuAction>>,
    aircraft: &AircraftState,
    bucket: ListBucket,
    open_mark: Option<EditableListCell>,
) {
    let student: &StudentAircraftState = &aircraft.student;
    if student.label_control != LabelControlState::Assumed {
        rows.push(
            MenuRow::item("Edit Marks", MenuTone::Muted, None)
                .with_detail(Some(SharedString::new_static(ASSUME_TO_EDIT_CUE)))
                .with_section_break(true),
        );
        return;
    }

    let is_vfr = aircraft.flight_plan.flight_rules == FlightRuleType::Vfr;
    let is_arrival = bucket == ListBucket::Arrival;
    let mark_row =
        |label: &'static str, value: &str, cell: EditableListCell, section_break: bool| {
            let open = open_mark == Some(cell);
            MenuRow::item(
                label,
                if open {
                    MenuTone::AccentGreen
                } else {
                    MenuTone::Normal
                },
                Some(StudentMenuAction::ToggleMarkEditor(cell)),
            )
            .with_detail(Some(mark_detail(value, open)))
            .with_section_break(section_break)
        };

    let status_value = student.status.short_label().unwrap_or("---");
    rows.push(mark_row(
        "Status (STS)",
        status_value,
        EditableListCell::Status,
        true,
    ));

    let rwy_value = student
        .assigned_runway
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("---");
    rows.push(mark_row(
        "Runway (RWY)",
        rwy_value,
        EditableListCell::Runway,
        false,
    ));

    if !is_arrival {
        let sid_value = student
            .assigned_sid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("---");
        if is_vfr {
            rows.push(
                MenuRow::item("SID", MenuTone::Muted, None)
                    .with_detail(Some(SharedString::new_static("VFR"))),
            );
            rows.push(
                MenuRow::item("Climb (CLMB)", MenuTone::Muted, None)
                    .with_detail(Some(SharedString::new_static("VFR"))),
            );
        } else {
            rows.push(mark_row("SID", sid_value, EditableListCell::Sid, false));
            let climb_value = format_climb_altitude(
                student.assigned_altitude_ft,
                aircraft.flight_plan.flight_rules,
            );
            rows.push(mark_row(
                "Climb (CLMB)",
                climb_value.as_deref().unwrap_or("---"),
                EditableListCell::Climb,
                false,
            ));
        }
    }

    let squawk_value = student
        .assigned_squawk
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("----");
    rows.push(mark_row(
        "Squawk (aSSR)",
        squawk_value,
        EditableListCell::Squawk,
        false,
    ));

    let rmk_value = student
        .scratchpad
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("---");
    rows.push(mark_row(
        "Scratchpad (RMK)",
        rmk_value,
        EditableListCell::Remarks,
        false,
    ));
}

/// Builds the student context menu rows for `aircraft` given currently active `emulated_neighbors`.
#[must_use]
pub fn student_menu_rows(
    aircraft: &AircraftState,
    airport: Option<&Airport>,
    emulated_neighbors: &[AtcCallsign],
    atc_positions: &[AtcPosition],
    transfer_submenu_open: bool,
    open_mark: Option<EditableListCell>,
) -> Vec<MenuRow<StudentMenuAction>> {
    let student = &aircraft.student;
    let mut rows = match &student.pending_transfer {
        Some(PendingTransfer::Inbound { from_position }) => vec![
            MenuRow::item(
                format!("Accept Transfer (← {from_position})"),
                MenuTone::AccentGreen,
                Some(StudentMenuAction::AcceptTransfer),
            ),
            MenuRow::item(
                "Reject Transfer",
                MenuTone::Normal,
                Some(StudentMenuAction::RejectTransfer),
            ),
        ],
        Some(PendingTransfer::Outbound { to_position }) => vec![MenuRow::item(
            format!("Cancel Transfer (→ {to_position})"),
            MenuTone::AccentAmber,
            Some(StudentMenuAction::CancelTransfer),
        )],
        None => match student.label_control {
            LabelControlState::Free => vec![MenuRow::item(
                "Assume",
                MenuTone::AccentGreen,
                Some(StudentMenuAction::Assume),
            )],
            LabelControlState::Assumed => {
                let mut rows = Vec::with_capacity(
                    8 + usize::from(transfer_submenu_open) * emulated_neighbors.len(),
                );
                if emulated_neighbors.is_empty() {
                    rows.push(
                        MenuRow::item("Transfer to ▸", MenuTone::Muted, None)
                            .with_detail(Some(SharedString::new_static("No online neighbors"))),
                    );
                } else {
                    rows.push(MenuRow::item(
                        if transfer_submenu_open {
                            "Transfer to ▾"
                        } else {
                            "Transfer to ▸"
                        },
                        MenuTone::AccentCyan,
                        Some(StudentMenuAction::ToggleTransferSubmenu),
                    ));
                    if transfer_submenu_open {
                        for neighbor in emulated_neighbors {
                            rows.push(
                                MenuRow::item(
                                    format!("→ {neighbor}"),
                                    MenuTone::Normal,
                                    Some(StudentMenuAction::InitiateTransfer(neighbor.clone())),
                                )
                                .with_detail(neighbor_frequency(atc_positions, neighbor))
                                .indented(),
                            );
                        }
                    }
                }
                rows.push(MenuRow::item(
                    "Release",
                    MenuTone::Normal,
                    Some(StudentMenuAction::Release),
                ));
                rows
            }
            LabelControlState::Transferred => {
                let label: SharedString = match &student.transferred_to {
                    Some(pos) => format!("Transferred → {pos}").into(),
                    None => SharedString::new_static("Transferred"),
                };
                vec![MenuRow::item(label, MenuTone::Muted, None)]
            }
        },
    };
    append_mark_rows(
        &mut rows,
        aircraft,
        menu_bucket(aircraft, airport),
        open_mark,
    );
    rows.push(
        MenuRow::item(
            "View Flight Plan",
            MenuTone::Normal,
            Some(StudentMenuAction::ViewFlightPlan),
        )
        .with_section_break(true),
    );
    rows
}

fn student_menu_header(aircraft: &AircraftState) -> SharedString {
    match &aircraft.student.pending_transfer {
        Some(PendingTransfer::Inbound { from_position }) => format!(
            "{} · INBOUND ← {}",
            aircraft.callsign,
            short_position_tag(from_position.as_str())
        )
        .into(),
        Some(PendingTransfer::Outbound { to_position }) => format!(
            "{} · OUTBOUND → {}",
            aircraft.callsign,
            short_position_tag(to_position.as_str())
        )
        .into(),
        None => {
            let state = match aircraft.student.label_control {
                LabelControlState::Free => "FREE",
                LabelControlState::Assumed => "ASSUMED",
                LabelControlState::Transferred => "TRANSFERRED",
            };
            format!("{} · {state}", aircraft.callsign).into()
        }
    }
}

fn editor_body_height(body: &CellEditorBodyProps) -> Pixels {
    match body {
        CellEditorBodyProps::Options {
            options,
            empty_notice,
        } => {
            let option_rows = f32::from(u16::try_from(options.len()).unwrap_or(u16::MAX));
            let notice_h = if empty_notice.is_some() { 24.0 } else { 0.0 };
            px((option_rows * 24.0 + notice_h + 10.0).min(220.0))
        }
        CellEditorBodyProps::Status(options) => {
            let status_rows = f32::from(u16::try_from(options.len()).unwrap_or(u16::MAX));
            px(status_rows * 24.0 + 10.0)
        }
        CellEditorBodyProps::TextInput { error } => px(if error.is_some() { 104.0 } else { 84.0 }),
    }
}

/// Projects the student right-click context menu overlay when open for `ctx.aircraft`.
#[must_use]
pub(crate) fn student_menu_props(
    interaction: &StudentInteraction,
    ctx: &StudentMenuContext<'_>,
    map: Bounds<Pixels>,
) -> Option<StudentMenuProps> {
    let menu = interaction.menu.as_ref()?;
    if interaction.selected_aircraft.as_ref() != Some(&ctx.aircraft.aircraft_id) {
        return None;
    }
    let map_editor = interaction.active_cell_editor.as_ref().filter(|editor| {
        editor.host == MarkEditorHost::MapMenu
            && editor.aircraft_id == ctx.aircraft.aircraft_id
            && can_edit_map_mark(ctx.aircraft, ctx.airport, editor.cell)
    });
    let open_mark = map_editor.map(|editor| editor.cell);
    let rows = student_menu_rows(
        ctx.aircraft,
        ctx.airport,
        ctx.emulated_neighbors,
        ctx.atc_positions,
        menu.transfer_submenu_open,
        open_mark,
    );
    let bucket = menu_bucket(ctx.aircraft, ctx.airport);
    let active_editor = map_editor.and_then(|editor| {
        let row_index = rows.iter().position(|row| {
            row.action
                .as_ref()
                .is_some_and(|action| *action == StudentMenuAction::ToggleMarkEditor(editor.cell))
        })?;
        let body = cell_editor_body_props(
            editor.cell,
            editor.error.as_ref(),
            ctx.aircraft,
            ctx.airport,
            ctx.active_runways,
            ctx.sid_candidates,
            status_choices_for_bucket(bucket),
        )?;
        Some(StudentMenuEditorProps {
            cell: editor.cell,
            row_index,
            body,
        })
    });
    let editor_h = active_editor
        .as_ref()
        .map_or(px(0.0), |editor| editor_body_height(&editor.body));
    Some(StudentMenuProps {
        bounds: menu_bounds(
            menu.anchor,
            map,
            STUDENT_MENU_WIDTH,
            rows.len(),
            editor_h + px(4.0),
        ),
        header: student_menu_header(ctx.aircraft),
        rows,
        active_editor,
    })
}

impl StudentInteraction {
    pub(crate) fn choose_menu_action(
        &mut self,
        action: StudentMenuAction,
        aircraft: Option<&AircraftState>,
        airport: Option<&Airport>,
        emulated_neighbors: &[AtcCallsign],
    ) -> StudentMenuOutcome {
        if self.menu.is_none() {
            return StudentMenuOutcome::Ignored;
        }
        let Some(aircraft) =
            aircraft.filter(|entry| self.selected_aircraft.as_ref() == Some(&entry.aircraft_id))
        else {
            self.dismiss_menu();
            return StudentMenuOutcome::Dismissed;
        };

        if let StudentMenuAction::ToggleMarkEditor(cell) = action {
            if can_edit_map_mark(aircraft, airport, cell) {
                if let Some(menu) = self.menu.as_mut() {
                    menu.transfer_submenu_open = false;
                }
                return StudentMenuOutcome::ToggleMarkEditor(cell);
            }
            return StudentMenuOutcome::Ignored;
        }

        if matches!(action, StudentMenuAction::ToggleTransferSubmenu) {
            let can_transfer = atc_shared::rules::initiate_outbound_transfer(&aircraft.student)
                .is_ok()
                && !emulated_neighbors.is_empty();
            if can_transfer {
                if let Some(menu) = self.menu.as_mut() {
                    menu.transfer_submenu_open = !menu.transfer_submenu_open;
                }
                if self.has_map_menu_editor() {
                    self.active_cell_editor = None;
                }
                return StudentMenuOutcome::SubmenuToggled;
            }
            if let Some(menu) = self.menu.as_mut() {
                menu.transfer_submenu_open = false;
            }
            return StudentMenuOutcome::Dismissed;
        }

        self.dismiss_menu();

        if matches!(action, StudentMenuAction::ViewFlightPlan) {
            return StudentMenuOutcome::OpenFlightPlan;
        }

        let aircraft_id = aircraft.aircraft_id.clone();
        let command = match action {
            StudentMenuAction::Assume
                if atc_shared::rules::assume_aircraft(&aircraft.student).is_ok() =>
            {
                StudentCommand::AssumeAircraft { aircraft_id }
            }
            StudentMenuAction::Release
                if atc_shared::rules::release_aircraft(&aircraft.student).is_ok() =>
            {
                StudentCommand::ReleaseAircraft { aircraft_id }
            }
            StudentMenuAction::AcceptTransfer
                if atc_shared::rules::require_pending_inbound(&aircraft.student).is_ok() =>
            {
                StudentCommand::AcceptTransfer { aircraft_id }
            }
            StudentMenuAction::RejectTransfer
                if atc_shared::rules::require_pending_inbound(&aircraft.student).is_ok() =>
            {
                StudentCommand::RejectTransfer { aircraft_id }
            }
            StudentMenuAction::InitiateTransfer(target_position)
                if atc_shared::rules::initiate_outbound_transfer(&aircraft.student).is_ok()
                    && emulated_neighbors.iter().any(|neighbor| {
                        neighbor
                            .as_str()
                            .eq_ignore_ascii_case(target_position.as_str())
                    }) =>
            {
                StudentCommand::InitiateTransfer {
                    aircraft_id,
                    target_position,
                }
            }
            StudentMenuAction::CancelTransfer
                if atc_shared::rules::require_pending_outbound(&aircraft.student).is_ok() =>
            {
                StudentCommand::CancelTransfer { aircraft_id }
            }
            _ => return StudentMenuOutcome::Dismissed,
        };
        StudentMenuOutcome::DispatchCommand(command)
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, FlightPlan, FlightRuleType, PhysicalAircraftState, StudentStatus,
            WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
    };
    use gpui::{point, px, size, Bounds};

    use crate::core::student::marks::ActiveCellEditor;

    use super::*;

    fn sample_aircraft(student: StudentAircraftState) -> AircraftState {
        AircraftState {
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
                altitude_ft: 400.0,
                ..PhysicalAircraftState::parked_at(50.34, 30.89, 180.0)
            },
            student,
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    fn catalog() -> Vec<AtcPosition> {
        vec![
            AtcPosition {
                callsign: AtcCallsign::new("UKBB_DEL"),
                frequency_mhz: "130.275".into(),
            },
            AtcPosition {
                callsign: AtcCallsign::new("UKBB_1_TWR"),
                frequency_mhz: "119.300".into(),
            },
            AtcPosition {
                callsign: AtcCallsign::new("UKBB_2_TWR"),
                frequency_mhz: "119.650".into(),
            },
        ]
    }

    #[test]
    fn pending_inbound_offers_accept_and_reject_and_dispatches_commands() {
        let aircraft = sample_aircraft(StudentAircraftState {
            label_control: LabelControlState::Free,
            pending_transfer: Some(PendingTransfer::Inbound {
                from_position: AtcCallsign::new("UKBB_DEL"),
            }),
            ..Default::default()
        });
        let rows = student_menu_rows(&aircraft, None, &[], &catalog(), false, None);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].label.as_ref(), "Accept Transfer (← UKBB_DEL)");
        assert_eq!(rows[0].action, Some(StudentMenuAction::AcceptTransfer));
        assert_eq!(rows[1].label.as_ref(), "Reject Transfer");
        assert_eq!(rows[1].action, Some(StudentMenuAction::RejectTransfer));
        assert_eq!(rows[2].label.as_ref(), "Edit Marks");
        assert_eq!(
            rows[2].detail.as_ref().map(AsRef::as_ref),
            Some(ASSUME_TO_EDIT_CUE)
        );
        assert!(rows[2].section_break);
        assert!(rows[2].action.is_none());
        assert_eq!(rows[3].label.as_ref(), "View Flight Plan");
        assert_eq!(rows[3].action, Some(StudentMenuAction::ViewFlightPlan));
        assert!(rows[3].section_break);

        let mut interaction = StudentInteraction::default();
        interaction.open_menu(AircraftId::new("ac_1"), point(px(100.0), px(100.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::ToggleMarkEditor(EditableListCell::Status),
                Some(&aircraft),
                None,
                &[],
            ),
            StudentMenuOutcome::Ignored
        ));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::AcceptTransfer,
                Some(&aircraft),
                None,
                &[],
            ),
            StudentMenuOutcome::DispatchCommand(StudentCommand::AcceptTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_1")
        ));
        assert!(interaction.menu.is_none());

        interaction.open_menu(AircraftId::new("ac_1"), point(px(100.0), px(100.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::RejectTransfer,
                Some(&aircraft),
                None,
                &[],
            ),
            StudentMenuOutcome::DispatchCommand(StudentCommand::RejectTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_1")
        ));
    }

    #[test]
    fn assumed_transfer_menu_lists_only_online_emulated_neighbors_or_disabled_cue() {
        let aircraft = sample_aircraft(StudentAircraftState {
            label_control: LabelControlState::Assumed,
            ..Default::default()
        });
        let positions = catalog();

        let empty_rows = student_menu_rows(&aircraft, None, &[], &positions, true, None);
        assert_eq!(empty_rows[0].label.as_ref(), "Transfer to ▸");
        assert_eq!(
            empty_rows[0].detail.as_ref().map(AsRef::as_ref),
            Some("No online neighbors")
        );
        assert!(empty_rows[0].action.is_none());
        assert_eq!(empty_rows[1].label.as_ref(), "Release");
        assert_eq!(empty_rows[1].action, Some(StudentMenuAction::Release));
        assert_eq!(empty_rows.len(), 9);
        assert!(empty_rows[2].section_break);
        assert_eq!(
            empty_rows[2].action,
            Some(StudentMenuAction::ToggleMarkEditor(
                EditableListCell::Status
            ))
        );
        assert_eq!(
            empty_rows[8].action,
            Some(StudentMenuAction::ViewFlightPlan)
        );

        let online = vec![AtcCallsign::new("UKBB_1_TWR")];
        let mut interaction = StudentInteraction::default();
        interaction.open_menu(AircraftId::new("ac_1"), point(px(120.0), px(120.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::ToggleTransferSubmenu,
                Some(&aircraft),
                None,
                &online,
            ),
            StudentMenuOutcome::SubmenuToggled
        ));
        assert!(interaction
            .menu
            .as_ref()
            .is_some_and(|m| m.transfer_submenu_open));

        let ctx = StudentMenuContext {
            aircraft: &aircraft,
            airport: None,
            active_runways: None,
            sid_candidates: &[],
            emulated_neighbors: &online,
            atc_positions: &positions,
        };
        let props = student_menu_props(
            &interaction,
            &ctx,
            Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0))),
        )
        .unwrap();
        let neighbor_rows: Vec<_> = props
            .rows
            .iter()
            .filter(|row| row.indented)
            .map(|row| (row.label.as_ref(), row.detail.as_ref().map(AsRef::as_ref)))
            .collect();
        assert_eq!(neighbor_rows, vec![("→ UKBB_1_TWR", Some("119.300"))]);

        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::InitiateTransfer(AtcCallsign::new("UKBB_2_TWR")),
                Some(&aircraft),
                None,
                &online,
            ),
            StudentMenuOutcome::Dismissed
        ));

        interaction.open_menu(AircraftId::new("ac_1"), point(px(120.0), px(120.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::InitiateTransfer(AtcCallsign::new("UKBB_1_TWR")),
                Some(&aircraft),
                None,
                &online,
            ),
            StudentMenuOutcome::DispatchCommand(StudentCommand::InitiateTransfer {
                aircraft_id,
                target_position,
            }) if aircraft_id == AircraftId::new("ac_1")
                && target_position == AtcCallsign::new("UKBB_1_TWR")
        ));
    }

    #[test]
    fn pending_outbound_offers_cancel_transfer_and_transferred_is_read_only() {
        let outbound = sample_aircraft(StudentAircraftState {
            label_control: LabelControlState::Assumed,
            pending_transfer: Some(PendingTransfer::Outbound {
                to_position: AtcCallsign::new("UKBB_1_TWR"),
            }),
            ..Default::default()
        });
        let rows = student_menu_rows(&outbound, None, &[], &catalog(), false, None);
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[0].label.as_ref(), "Cancel Transfer (→ UKBB_1_TWR)");
        assert_eq!(rows[0].action, Some(StudentMenuAction::CancelTransfer));

        let mut interaction = StudentInteraction::default();
        interaction.open_menu(AircraftId::new("ac_1"), point(px(50.0), px(50.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::CancelTransfer,
                Some(&outbound),
                None,
                &[],
            ),
            StudentMenuOutcome::DispatchCommand(StudentCommand::CancelTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_1")
        ));

        let transferred = sample_aircraft(StudentAircraftState {
            label_control: LabelControlState::Transferred,
            transferred_to: Some(AtcCallsign::new("UKBB_1_TWR")),
            ..Default::default()
        });
        let transferred_rows = student_menu_rows(&transferred, None, &[], &catalog(), false, None);
        assert_eq!(transferred_rows.len(), 3);
        assert_eq!(
            transferred_rows[0].label.as_ref(),
            "Transferred → UKBB_1_TWR"
        );
        assert!(transferred_rows[0].action.is_none());
    }

    #[test]
    fn assumed_menu_projects_mark_editors_for_ifr_vfr_and_arrivals_and_gates_free_state() {
        let free = sample_aircraft(StudentAircraftState::default());
        let free_rows = student_menu_rows(&free, None, &[], &catalog(), false, None);
        assert_eq!(free_rows.len(), 3);
        assert_eq!(free_rows[0].action, Some(StudentMenuAction::Assume));
        assert_eq!(free_rows[2].action, Some(StudentMenuAction::ViewFlightPlan));

        let mut free_interaction = StudentInteraction::default();
        free_interaction.open_menu(free.aircraft_id.clone(), point(px(80.0), px(80.0)));
        assert!(matches!(
            free_interaction.choose_menu_action(
                StudentMenuAction::ViewFlightPlan,
                Some(&free),
                None,
                &[],
            ),
            StudentMenuOutcome::OpenFlightPlan
        ));
        assert!(free_interaction.menu.is_none());

        let mut dep = sample_aircraft(StudentAircraftState {
            label_control: LabelControlState::Assumed,
            status: StudentStatus::DepReady,
            assigned_runway: Some("36R".into()),
            assigned_sid: Some("BASO1R".into()),
            assigned_altitude_ft: Some(5_000),
            assigned_squawk: Some("4123".into()),
            scratchpad: Some("HP B".into()),
            ..Default::default()
        });
        let mut interaction = StudentInteraction::default();
        interaction.open_menu(dep.aircraft_id.clone(), point(px(100.0), px(100.0)));
        interaction.active_cell_editor = Some(ActiveCellEditor {
            aircraft_id: dep.aircraft_id.clone(),
            error: None,
            host: MarkEditorHost::MapMenu,
            cell: EditableListCell::Status,
        });
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0)));
        let positions = catalog();
        let dep_ctx = StudentMenuContext {
            aircraft: &dep,
            airport: None,
            active_runways: None,
            sid_candidates: &[],
            emulated_neighbors: &[],
            atc_positions: &positions,
        };
        let props = student_menu_props(&interaction, &dep_ctx, map).unwrap();
        let editor = props.active_editor.as_ref().expect("inline status editor");
        assert_eq!(editor.cell, EditableListCell::Status);
        assert_eq!(props.rows[editor.row_index].label.as_ref(), "Status (STS)");
        assert_eq!(
            props.rows[editor.row_index]
                .detail
                .as_ref()
                .map(AsRef::as_ref),
            Some("RDY ▾")
        );

        dep.flight_plan.flight_rules = FlightRuleType::Vfr;
        let vfr_rows = student_menu_rows(&dep, None, &[], &positions, false, None);
        let sid_row = vfr_rows.iter().find(|r| r.label.as_ref() == "SID").unwrap();
        assert_eq!(sid_row.detail.as_ref().map(AsRef::as_ref), Some("VFR"));
        assert!(sid_row.action.is_none());
        assert!(!can_edit_map_mark(&dep, None, EditableListCell::Sid));
        assert!(!can_edit_map_mark(&dep, None, EditableListCell::Climb));
        assert!(can_edit_map_mark(&dep, None, EditableListCell::Remarks));

        let mut arr = sample_aircraft(StudentAircraftState {
            label_control: LabelControlState::Assumed,
            status: StudentStatus::Parked,
            ..Default::default()
        });
        arr.physical.ground_state = GroundState::TaxiIn;
        let arr_ctx = StudentMenuContext {
            aircraft: &arr,
            airport: None,
            active_runways: None,
            sid_candidates: &[],
            emulated_neighbors: &[],
            atc_positions: &positions,
        };
        let arr_props = student_menu_props(&interaction, &arr_ctx, map).unwrap();
        assert!(!arr_props.rows.iter().any(|r| r.label.as_ref() == "SID"));
        let arr_editor = arr_props
            .active_editor
            .as_ref()
            .expect("arrival status editor");
        let CellEditorBodyProps::Status(arr_statuses) = &arr_editor.body else {
            panic!("expected arrival status choices");
        };
        assert_eq!(
            arr_statuses
                .iter()
                .map(|opt| (opt.status, opt.label))
                .collect::<Vec<_>>(),
            vec![
                (StudentStatus::None, "— Clear"),
                (StudentStatus::TaxiIn, "TXI"),
                (StudentStatus::Parked, "PRKD"),
            ]
        );
    }
}
