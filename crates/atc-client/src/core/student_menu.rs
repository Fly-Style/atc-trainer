use atc_shared::{
    aircraft::{
        AircraftState, FlightRuleType, LabelControlState, PendingTransfer, StudentAircraftState,
    },
    ids::AtcCallsign,
    protocol::StudentCommand,
    session::AtcPosition,
};
use gpui::{px, size, Bounds, Pixels, SharedString};

use crate::sector::{Airport, SidProcedure};

use super::{
    context_menu::{popover_offset, HEADER_HEIGHT, ROW_HEIGHT},
    lists::{
        cell_editor_body_props, classify_list_bucket, format_climb_altitude,
        status_choices_for_bucket, CellEditorBodyProps, EditableListCell, ListBucket,
        MarkEditorHost,
    },
    role::StudentInteraction,
    runways::ActiveRunways,
    transfers::short_position_tag,
};

const STUDENT_MENU_WIDTH: Pixels = px(256.0);

/// Non-interactive cue shown in the student context menu when marks cannot be edited yet.
pub const ASSUME_TO_EDIT_CUE: &str = "Assume to edit";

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

/// Visual tone hint for a student context menu row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudentMenuRowTone {
    Normal,
    AccentGreen,
    AccentAmber,
    AccentCyan,
    Muted,
}

/// Read-only row in the student aircraft context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentMenuRow {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub action: Option<StudentMenuAction>,
    pub tone: StudentMenuRowTone,
    pub indented: bool,
    pub section_break: bool,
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
    pub rows: Vec<StudentMenuRow>,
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

fn menu_bucket(aircraft: &AircraftState, airport: Option<&Airport>) -> ListBucket {
    match airport {
        Some(airport) => classify_list_bucket(aircraft, airport),
        None => match aircraft.physical.ground_state {
            atc_shared::ground::GroundState::Arrived
            | atc_shared::ground::GroundState::TaxiIn
            | atc_shared::ground::GroundState::Shutdown => ListBucket::Arrival,
            _ => ListBucket::Departure,
        },
    }
}

/// Returns whether `cell` is editable from the map context menu for `aircraft` at `airport`.
#[must_use]
pub fn can_edit_map_mark(
    aircraft: &AircraftState,
    airport: Option<&Airport>,
    cell: EditableListCell,
) -> bool {
    if aircraft.student.label_control != LabelControlState::Assumed {
        return false;
    }
    if matches!(cell, EditableListCell::Sid | EditableListCell::Climb) {
        if aircraft.flight_plan.flight_rules == FlightRuleType::Vfr {
            return false;
        }
        if menu_bucket(aircraft, airport) == ListBucket::Arrival {
            return false;
        }
    }
    true
}

fn mark_detail(value: &str, open: bool) -> SharedString {
    let arrow = if open { "▾" } else { "▸" };
    format!("{value} {arrow}").into()
}

fn append_mark_rows(
    rows: &mut Vec<StudentMenuRow>,
    aircraft: &AircraftState,
    bucket: ListBucket,
    open_mark: Option<EditableListCell>,
) {
    let student: &StudentAircraftState = &aircraft.student;
    if student.label_control != LabelControlState::Assumed {
        rows.push(StudentMenuRow {
            label: SharedString::new_static("Edit Marks"),
            detail: Some(SharedString::new_static(ASSUME_TO_EDIT_CUE)),
            indented: false,
            section_break: true,
            tone: StudentMenuRowTone::Muted,
            action: None,
        });
        return;
    }

    let is_vfr = aircraft.flight_plan.flight_rules == FlightRuleType::Vfr;
    let is_arrival = bucket == ListBucket::Arrival;

    let status_open = open_mark == Some(EditableListCell::Status);
    let status_value = student.status.short_label().unwrap_or("---");
    rows.push(StudentMenuRow {
        label: SharedString::new_static("Status (STS)"),
        detail: Some(mark_detail(status_value, status_open)),
        indented: false,
        section_break: true,
        tone: if status_open {
            StudentMenuRowTone::AccentGreen
        } else {
            StudentMenuRowTone::Normal
        },
        action: Some(StudentMenuAction::ToggleMarkEditor(
            EditableListCell::Status,
        )),
    });

    let rwy_open = open_mark == Some(EditableListCell::Runway);
    let rwy_value = student
        .assigned_runway
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("---");
    rows.push(StudentMenuRow {
        label: SharedString::new_static("Runway (RWY)"),
        detail: Some(mark_detail(rwy_value, rwy_open)),
        indented: false,
        section_break: false,
        tone: if rwy_open {
            StudentMenuRowTone::AccentGreen
        } else {
            StudentMenuRowTone::Normal
        },
        action: Some(StudentMenuAction::ToggleMarkEditor(
            EditableListCell::Runway,
        )),
    });

    if !is_arrival {
        let sid_open = !is_vfr && open_mark == Some(EditableListCell::Sid);
        let sid_value = student
            .assigned_sid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("---");
        rows.push(StudentMenuRow {
            label: SharedString::new_static("SID"),
            detail: Some(if is_vfr {
                SharedString::new_static("VFR")
            } else {
                mark_detail(sid_value, sid_open)
            }),
            indented: false,
            section_break: false,
            tone: if is_vfr {
                StudentMenuRowTone::Muted
            } else if sid_open {
                StudentMenuRowTone::AccentGreen
            } else {
                StudentMenuRowTone::Normal
            },
            action: (!is_vfr).then_some(StudentMenuAction::ToggleMarkEditor(EditableListCell::Sid)),
        });

        let climb_open = !is_vfr && open_mark == Some(EditableListCell::Climb);
        let climb_value =
            format_climb_altitude(student.assigned_altitude_ft, aircraft.flight_plan.flight_rules);
        rows.push(StudentMenuRow {
            label: SharedString::new_static("Climb (CLMB)"),
            detail: Some(if is_vfr {
                SharedString::new_static("VFR")
            } else {
                mark_detail(&climb_value, climb_open)
            }),
            indented: false,
            section_break: false,
            tone: if is_vfr {
                StudentMenuRowTone::Muted
            } else if climb_open {
                StudentMenuRowTone::AccentGreen
            } else {
                StudentMenuRowTone::Normal
            },
            action: (!is_vfr)
                .then_some(StudentMenuAction::ToggleMarkEditor(EditableListCell::Climb)),
        });
    }

    let squawk_open = open_mark == Some(EditableListCell::Squawk);
    let squawk_value = student
        .assigned_squawk
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("----");
    rows.push(StudentMenuRow {
        label: SharedString::new_static("Squawk (aSSR)"),
        detail: Some(mark_detail(squawk_value, squawk_open)),
        indented: false,
        section_break: false,
        tone: if squawk_open {
            StudentMenuRowTone::AccentGreen
        } else {
            StudentMenuRowTone::Normal
        },
        action: Some(StudentMenuAction::ToggleMarkEditor(
            EditableListCell::Squawk,
        )),
    });

    let rmk_open = open_mark == Some(EditableListCell::Remarks);
    let rmk_value = student
        .scratchpad
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("---");
    rows.push(StudentMenuRow {
        label: SharedString::new_static("Scratchpad (RMK)"),
        detail: Some(mark_detail(rmk_value, rmk_open)),
        indented: false,
        section_break: false,
        tone: if rmk_open {
            StudentMenuRowTone::AccentGreen
        } else {
            StudentMenuRowTone::Normal
        },
        action: Some(StudentMenuAction::ToggleMarkEditor(
            EditableListCell::Remarks,
        )),
    });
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
) -> Vec<StudentMenuRow> {
    let student = &aircraft.student;
    let mut rows = match &student.pending_transfer {
        Some(PendingTransfer::Inbound { from_position }) => vec![
            StudentMenuRow {
                label: format!("Accept Transfer (← {from_position})").into(),
                detail: None,
                indented: false,
                section_break: false,
                tone: StudentMenuRowTone::AccentGreen,
                action: Some(StudentMenuAction::AcceptTransfer),
            },
            StudentMenuRow {
                label: SharedString::new_static("Reject Transfer"),
                detail: None,
                indented: false,
                section_break: false,
                tone: StudentMenuRowTone::Normal,
                action: Some(StudentMenuAction::RejectTransfer),
            },
        ],
        Some(PendingTransfer::Outbound { to_position }) => vec![StudentMenuRow {
            label: format!("Cancel Transfer (→ {to_position})").into(),
            detail: None,
            indented: false,
            section_break: false,
            tone: StudentMenuRowTone::AccentAmber,
            action: Some(StudentMenuAction::CancelTransfer),
        }],
        None => match student.label_control {
            LabelControlState::Free => vec![StudentMenuRow {
                label: SharedString::new_static("Assume"),
                detail: None,
                indented: false,
                section_break: false,
                tone: StudentMenuRowTone::AccentGreen,
                action: Some(StudentMenuAction::Assume),
            }],
            LabelControlState::Assumed => {
                let mut rows = Vec::with_capacity(
                    8 + usize::from(transfer_submenu_open) * emulated_neighbors.len(),
                );
                if emulated_neighbors.is_empty() {
                    rows.push(StudentMenuRow {
                        label: SharedString::new_static("Transfer to ▸"),
                        detail: Some(SharedString::new_static("No online neighbors")),
                        indented: false,
                        section_break: false,
                        tone: StudentMenuRowTone::Muted,
                        action: None,
                    });
                } else {
                    rows.push(StudentMenuRow {
                        label: SharedString::new_static(if transfer_submenu_open {
                            "Transfer to ▾"
                        } else {
                            "Transfer to ▸"
                        }),
                        detail: None,
                        indented: false,
                        section_break: false,
                        tone: StudentMenuRowTone::AccentCyan,
                        action: Some(StudentMenuAction::ToggleTransferSubmenu),
                    });
                    if transfer_submenu_open {
                        for neighbor in emulated_neighbors {
                            let freq = atc_positions
                                .iter()
                                .find(|pos| {
                                    pos.callsign
                                        .as_str()
                                        .eq_ignore_ascii_case(neighbor.as_str())
                                })
                                .map(|pos| SharedString::from(pos.frequency_mhz.clone()));
                            rows.push(StudentMenuRow {
                                label: format!("→ {neighbor}").into(),
                                detail: freq,
                                indented: true,
                                section_break: false,
                                tone: StudentMenuRowTone::Normal,
                                action: Some(StudentMenuAction::InitiateTransfer(neighbor.clone())),
                            });
                        }
                    }
                }
                rows.push(StudentMenuRow {
                    label: SharedString::new_static("Release"),
                    detail: None,
                    indented: false,
                    section_break: false,
                    tone: StudentMenuRowTone::Normal,
                    action: Some(StudentMenuAction::Release),
                });
                rows
            }
            LabelControlState::Transferred => {
                let label: SharedString = match &student.transferred_to {
                    Some(pos) => format!("Transferred → {pos}").into(),
                    None => SharedString::new_static("Transferred"),
                };
                vec![StudentMenuRow {
                    label,
                    detail: None,
                    indented: false,
                    section_break: false,
                    tone: StudentMenuRowTone::Muted,
                    action: None,
                }]
            }
        },
    };
    append_mark_rows(&mut rows, aircraft, menu_bucket(aircraft, airport), open_mark);
    rows.push(StudentMenuRow {
        label: SharedString::new_static("View Flight Plan"),
        detail: None,
        indented: false,
        section_break: true,
        tone: StudentMenuRowTone::Normal,
        action: Some(StudentMenuAction::ViewFlightPlan),
    });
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
        CellEditorBodyProps::TextInput { error } => {
            px(if error.is_some() { 104.0 } else { 84.0 })
        }
    }
}

/// Projects the student right-click context menu overlay when open for `aircraft`.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "Pure view-model projection aggregates read-only session, airport, and runway slices."
)]
pub(crate) fn student_menu_props(
    interaction: &StudentInteraction,
    aircraft: &AircraftState,
    airport: Option<&Airport>,
    active_runways: Option<&ActiveRunways>,
    sid_candidates: &[&SidProcedure],
    emulated_neighbors: &[AtcCallsign],
    atc_positions: &[AtcPosition],
    map: Bounds<Pixels>,
) -> Option<StudentMenuProps> {
    let cursor = interaction.menu_anchor?;
    if interaction.selected_aircraft.as_ref() != Some(&aircraft.aircraft_id) {
        return None;
    }
    let map_editor = interaction.active_cell_editor.as_ref().filter(|editor| {
        editor.host == MarkEditorHost::MapMenu
            && editor.aircraft_id == aircraft.aircraft_id
            && can_edit_map_mark(aircraft, airport, editor.cell)
    });
    let open_mark = map_editor.map(|editor| editor.cell);
    let rows = student_menu_rows(
        aircraft,
        airport,
        emulated_neighbors,
        atc_positions,
        interaction.transfer_submenu_open,
        open_mark,
    );
    let bucket = menu_bucket(aircraft, airport);
    let active_editor = map_editor.and_then(|editor| {
        let row_index = rows.iter().position(|row| {
            row.action
                .as_ref()
                .is_some_and(|action| *action == StudentMenuAction::ToggleMarkEditor(editor.cell))
        })?;
        let body = cell_editor_body_props(
            editor.cell,
            editor.error.as_ref(),
            aircraft,
            airport,
            active_runways,
            sid_candidates,
            status_choices_for_bucket(bucket),
        )?;
        Some(StudentMenuEditorProps {
            cell: editor.cell,
            row_index,
            body,
        })
    });
    let count = f32::from(u16::try_from(rows.len()).unwrap_or(u16::MAX));
    let editor_h = active_editor
        .as_ref()
        .map_or(px(0.0), |editor| editor_body_height(&editor.body));
    let dimensions = size(
        STUDENT_MENU_WIDTH.min(map.size.width),
        (HEADER_HEIGHT + ROW_HEIGHT * count + editor_h + px(4.0)).min(map.size.height),
    );
    Some(StudentMenuProps {
        bounds: Bounds::new(popover_offset(cursor, map, dimensions), dimensions),
        header: student_menu_header(aircraft),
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
        if self.menu_anchor.is_none() {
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
                self.transfer_submenu_open = false;
                return StudentMenuOutcome::ToggleMarkEditor(cell);
            }
            return StudentMenuOutcome::Ignored;
        }

        if matches!(action, StudentMenuAction::ToggleTransferSubmenu) {
            let can_transfer = aircraft.student.label_control == LabelControlState::Assumed
                && aircraft.student.pending_transfer.is_none()
                && !emulated_neighbors.is_empty();
            if can_transfer {
                self.transfer_submenu_open = !self.transfer_submenu_open;
                if self.has_map_menu_editor() {
                    self.active_cell_editor = None;
                }
                return StudentMenuOutcome::SubmenuToggled;
            }
            self.transfer_submenu_open = false;
            return StudentMenuOutcome::Dismissed;
        }

        self.dismiss_menu();

        if matches!(action, StudentMenuAction::ViewFlightPlan) {
            return StudentMenuOutcome::OpenFlightPlan;
        }

        let aircraft_id = aircraft.aircraft_id.clone();
        let command = match action {
            StudentMenuAction::Assume
                if aircraft.student.label_control == LabelControlState::Free
                    && aircraft.student.pending_transfer.is_none() =>
            {
                StudentCommand::AssumeAircraft { aircraft_id }
            }
            StudentMenuAction::Release
                if aircraft.student.label_control == LabelControlState::Assumed
                    && aircraft.student.pending_transfer.is_none() =>
            {
                StudentCommand::ReleaseAircraft { aircraft_id }
            }
            StudentMenuAction::AcceptTransfer
                if matches!(
                    aircraft.student.pending_transfer,
                    Some(PendingTransfer::Inbound { .. })
                ) =>
            {
                StudentCommand::AcceptTransfer { aircraft_id }
            }
            StudentMenuAction::RejectTransfer
                if matches!(
                    aircraft.student.pending_transfer,
                    Some(PendingTransfer::Inbound { .. })
                ) =>
            {
                StudentCommand::RejectTransfer { aircraft_id }
            }
            StudentMenuAction::InitiateTransfer(target_position)
                if aircraft.student.label_control == LabelControlState::Assumed
                    && aircraft.student.pending_transfer.is_none()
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
                if matches!(
                    aircraft.student.pending_transfer,
                    Some(PendingTransfer::Outbound { .. })
                ) =>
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
            AircraftOrigin, FlightPlan, FlightRuleType, MovementMode, PhysicalAircraftState,
            SquawkMode, WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
    };
    use gpui::{point, px, size, Bounds};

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
        interaction.selected_aircraft = Some(AircraftId::new("ac_1"));
        interaction.menu_anchor = Some(point(px(100.0), px(100.0)));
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
        assert!(interaction.menu_anchor.is_none());

        interaction.menu_anchor = Some(point(px(100.0), px(100.0)));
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

        // Empty emulated_neighbors shows disabled cue "No online neighbors".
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
            Some(StudentMenuAction::ToggleMarkEditor(EditableListCell::Status))
        );
        assert_eq!(empty_rows[8].action, Some(StudentMenuAction::ViewFlightPlan));

        // Only active emulated_neighbors appear in the expanded submenu (UKBB_2_TWR is offline).
        let online = vec![AtcCallsign::new("UKBB_1_TWR")];
        let mut interaction = StudentInteraction::default();
        interaction.selected_aircraft = Some(AircraftId::new("ac_1"));
        interaction.menu_anchor = Some(point(px(120.0), px(120.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::ToggleTransferSubmenu,
                Some(&aircraft),
                None,
                &online,
            ),
            StudentMenuOutcome::SubmenuToggled
        ));
        assert!(interaction.transfer_submenu_open);
        assert!(interaction.menu_anchor.is_some());

        let props = student_menu_props(
            &interaction,
            &aircraft,
            None,
            None,
            &[],
            &online,
            &positions,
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

        // Attempting to initiate transfer to an offline station is rejected cleanly.
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::InitiateTransfer(AtcCallsign::new("UKBB_2_TWR")),
                Some(&aircraft),
                None,
                &online,
            ),
            StudentMenuOutcome::Dismissed
        ));

        // Initiating transfer to an online neighbor dispatches InitiateTransfer.
        interaction.menu_anchor = Some(point(px(120.0), px(120.0)));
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
        // Cancel Transfer + 6 mark rows (still Assumed while outbound pending) + View Flight Plan.
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[0].label.as_ref(), "Cancel Transfer (→ UKBB_1_TWR)");
        assert_eq!(rows[0].action, Some(StudentMenuAction::CancelTransfer));
        assert!(rows[1].section_break);
        assert_eq!(
            rows[1].action,
            Some(StudentMenuAction::ToggleMarkEditor(EditableListCell::Status))
        );
        assert_eq!(rows[7].action, Some(StudentMenuAction::ViewFlightPlan));

        let mut interaction = StudentInteraction::default();
        interaction.selected_aircraft = Some(AircraftId::new("ac_1"));
        interaction.menu_anchor = Some(point(px(50.0), px(50.0)));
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
        assert_eq!(
            transferred_rows[1].detail.as_ref().map(AsRef::as_ref),
            Some(ASSUME_TO_EDIT_CUE)
        );
        assert!(transferred_rows[1].action.is_none());
        assert_eq!(
            transferred_rows[2].action,
            Some(StudentMenuAction::ViewFlightPlan)
        );
    }

    #[test]
    fn assumed_menu_projects_mark_editors_for_ifr_vfr_and_arrivals_and_gates_free_state() {
        use atc_shared::aircraft::StudentStatus;

        use crate::core::lists::{ActiveCellEditor, CellEditorBodyProps};

        // Free aircraft shows Assume + disabled "Assume to edit" cue + View Flight Plan.
        let free = sample_aircraft(StudentAircraftState::default());
        let free_rows = student_menu_rows(&free, None, &[], &catalog(), false, None);
        assert_eq!(free_rows.len(), 3);
        assert_eq!(free_rows[0].action, Some(StudentMenuAction::Assume));
        assert_eq!(
            free_rows[1].detail.as_ref().map(AsRef::as_ref),
            Some(ASSUME_TO_EDIT_CUE)
        );
        assert!(free_rows[1].action.is_none());
        assert_eq!(free_rows[2].label.as_ref(), "View Flight Plan");
        assert_eq!(free_rows[2].action, Some(StudentMenuAction::ViewFlightPlan));

        let mut free_interaction = StudentInteraction::default();
        free_interaction.selected_aircraft = Some(free.aircraft_id.clone());
        free_interaction.menu_anchor = Some(point(px(80.0), px(80.0)));
        assert!(matches!(
            free_interaction.choose_menu_action(
                StudentMenuAction::ViewFlightPlan,
                Some(&free),
                None,
                &[],
            ),
            StudentMenuOutcome::OpenFlightPlan
        ));
        assert!(free_interaction.menu_anchor.is_none());

        // Assumed IFR departure exposes all 6 mark rows and expands inline status choices with RDY.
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
        interaction.selected_aircraft = Some(dep.aircraft_id.clone());
        interaction.menu_anchor = Some(point(px(100.0), px(100.0)));
        interaction.active_cell_editor = Some(ActiveCellEditor {
            aircraft_id: dep.aircraft_id.clone(),
            error: None,
            host: MarkEditorHost::MapMenu,
            cell: EditableListCell::Status,
        });
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0)));
        let props =
            student_menu_props(&interaction, &dep, None, None, &[], &[], &catalog(), map).unwrap();
        let editor = props.active_editor.as_ref().expect("inline status editor");
        assert_eq!(editor.cell, EditableListCell::Status);
        assert_eq!(props.rows[editor.row_index].label.as_ref(), "Status (STS)");
        assert_eq!(
            props.rows[editor.row_index].detail.as_ref().map(AsRef::as_ref),
            Some("RDY ▾")
        );
        let CellEditorBodyProps::Status(status_options) = &editor.body else {
            panic!("expected status choices");
        };
        assert!(status_options
            .iter()
            .any(|opt| opt.status == StudentStatus::DepReady && opt.label == "RDY" && opt.active));
        assert!(!status_options
            .iter()
            .any(|opt| opt.status == StudentStatus::Parked));

        // VFR departure disables SID and Climb with a "VFR" detail.
        dep.flight_plan.flight_rules = FlightRuleType::Vfr;
        let vfr_rows = student_menu_rows(&dep, None, &[], &catalog(), false, None);
        let sid_row = vfr_rows.iter().find(|r| r.label.as_ref() == "SID").unwrap();
        assert_eq!(sid_row.detail.as_ref().map(AsRef::as_ref), Some("VFR"));
        assert!(sid_row.action.is_none());
        let clmb_row = vfr_rows
            .iter()
            .find(|r| r.label.as_ref() == "Climb (CLMB)")
            .unwrap();
        assert_eq!(clmb_row.detail.as_ref().map(AsRef::as_ref), Some("VFR"));
        assert!(clmb_row.action.is_none());
        assert!(!can_edit_map_mark(&dep, None, EditableListCell::Sid));
        assert!(!can_edit_map_mark(&dep, None, EditableListCell::Climb));
        assert!(can_edit_map_mark(&dep, None, EditableListCell::Remarks));

        // Assumed arrival omits SID/Climb and exposes TXI / PRKD status choices.
        let mut arr = sample_aircraft(StudentAircraftState {
            label_control: LabelControlState::Assumed,
            status: StudentStatus::Parked,
            ..Default::default()
        });
        arr.physical.ground_state = GroundState::TaxiIn;
        let arr_props =
            student_menu_props(&interaction, &arr, None, None, &[], &[], &catalog(), map).unwrap();
        assert!(!arr_props.rows.iter().any(|r| r.label.as_ref() == "SID"));
        assert!(!arr_props
            .rows
            .iter()
            .any(|r| r.label.as_ref() == "Climb (CLMB)"));
        let arr_editor = arr_props.active_editor.as_ref().expect("arrival status editor");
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
