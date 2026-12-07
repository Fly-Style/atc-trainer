use atc_shared::{
    aircraft::{AircraftState, LabelControlState, PendingTransfer, StudentAircraftState},
    ids::AtcCallsign,
    protocol::StudentCommand,
    session::AtcPosition,
};
use gpui::{px, size, Bounds, Pixels, SharedString};

use super::{
    context_menu::{popover_offset, HEADER_HEIGHT, ROW_HEIGHT},
    role::StudentInteraction,
    transfers::short_position_tag,
};

const STUDENT_MENU_WIDTH: Pixels = px(244.0);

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
    pub indented: bool,
    pub tone: StudentMenuRowTone,
    pub action: Option<StudentMenuAction>,
}

/// Read-only view-model props for the student aircraft context menu.
#[derive(Debug, Clone, PartialEq)]
pub struct StudentMenuProps {
    pub bounds: Bounds<Pixels>,
    pub header: SharedString,
    pub rows: Vec<StudentMenuRow>,
}

/// Outcome of applying a [`StudentMenuAction`] against the current aircraft and session state.
#[derive(Debug)]
pub enum StudentMenuOutcome {
    Ignored,
    Dismissed,
    SubmenuToggled,
    DispatchCommand(StudentCommand),
}

/// Builds the student context menu rows for `student` given currently active `emulated_neighbors`.
#[must_use]
pub fn student_menu_rows(
    student: &StudentAircraftState,
    emulated_neighbors: &[AtcCallsign],
    atc_positions: &[AtcPosition],
    transfer_submenu_open: bool,
) -> Vec<StudentMenuRow> {
    match &student.pending_transfer {
        Some(PendingTransfer::Inbound { from_position }) => vec![
            StudentMenuRow {
                label: format!("Accept Transfer (← {from_position})").into(),
                detail: None,
                indented: false,
                tone: StudentMenuRowTone::AccentGreen,
                action: Some(StudentMenuAction::AcceptTransfer),
            },
            StudentMenuRow {
                label: SharedString::new_static("Reject Transfer"),
                detail: None,
                indented: false,
                tone: StudentMenuRowTone::Normal,
                action: Some(StudentMenuAction::RejectTransfer),
            },
        ],
        Some(PendingTransfer::Outbound { to_position }) => vec![StudentMenuRow {
            label: format!("Cancel Transfer (→ {to_position})").into(),
            detail: None,
            indented: false,
            tone: StudentMenuRowTone::AccentAmber,
            action: Some(StudentMenuAction::CancelTransfer),
        }],
        None => match student.label_control {
            LabelControlState::Free => vec![StudentMenuRow {
                label: SharedString::new_static("Assume"),
                detail: None,
                indented: false,
                tone: StudentMenuRowTone::AccentGreen,
                action: Some(StudentMenuAction::Assume),
            }],
            LabelControlState::Assumed => {
                let mut rows = Vec::with_capacity(
                    2 + usize::from(transfer_submenu_open) * emulated_neighbors.len(),
                );
                if emulated_neighbors.is_empty() {
                    rows.push(StudentMenuRow {
                        label: SharedString::new_static("Transfer to ▸"),
                        detail: Some(SharedString::new_static("No online neighbors")),
                        indented: false,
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
                    tone: StudentMenuRowTone::Muted,
                    action: None,
                }]
            }
        },
    }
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

/// Projects the student right-click context menu overlay when open for `aircraft`.
#[must_use]
pub fn student_menu_props(
    interaction: &StudentInteraction,
    aircraft: &AircraftState,
    emulated_neighbors: &[AtcCallsign],
    atc_positions: &[AtcPosition],
    map: Bounds<Pixels>,
) -> Option<StudentMenuProps> {
    let cursor = interaction.menu_anchor?;
    if interaction.selected_aircraft.as_ref() != Some(&aircraft.aircraft_id) {
        return None;
    }
    let rows = student_menu_rows(
        &aircraft.student,
        emulated_neighbors,
        atc_positions,
        interaction.transfer_submenu_open,
    );
    let count = f32::from(u16::try_from(rows.len()).unwrap_or(u16::MAX));
    let dimensions = size(
        STUDENT_MENU_WIDTH.min(map.size.width),
        (HEADER_HEIGHT + ROW_HEIGHT * count + px(2.0)).min(map.size.height),
    );
    Some(StudentMenuProps {
        bounds: Bounds::new(popover_offset(cursor, map, dimensions), dimensions),
        header: student_menu_header(aircraft),
        rows,
    })
}

impl StudentInteraction {
    pub(crate) fn choose_menu_action(
        &mut self,
        action: StudentMenuAction,
        aircraft: Option<&AircraftState>,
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

        if matches!(action, StudentMenuAction::ToggleTransferSubmenu) {
            let can_transfer = aircraft.student.label_control == LabelControlState::Assumed
                && aircraft.student.pending_transfer.is_none()
                && !emulated_neighbors.is_empty();
            if can_transfer {
                self.transfer_submenu_open = !self.transfer_submenu_open;
                return StudentMenuOutcome::SubmenuToggled;
            }
            self.transfer_submenu_open = false;
            return StudentMenuOutcome::Dismissed;
        }

        self.dismiss_menu();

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
        let rows = student_menu_rows(&aircraft.student, &[], &catalog(), false);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].label.as_ref(), "Accept Transfer (← UKBB_DEL)");
        assert_eq!(rows[0].action, Some(StudentMenuAction::AcceptTransfer));
        assert_eq!(rows[1].label.as_ref(), "Reject Transfer");
        assert_eq!(rows[1].action, Some(StudentMenuAction::RejectTransfer));

        let mut interaction = StudentInteraction::default();
        interaction.selected_aircraft = Some(AircraftId::new("ac_1"));
        interaction.menu_anchor = Some(point(px(100.0), px(100.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::AcceptTransfer,
                Some(&aircraft),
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
        let empty_rows = student_menu_rows(&aircraft.student, &[], &positions, true);
        assert_eq!(empty_rows[0].label.as_ref(), "Transfer to ▸");
        assert_eq!(
            empty_rows[0].detail.as_ref().map(AsRef::as_ref),
            Some("No online neighbors")
        );
        assert!(empty_rows[0].action.is_none());
        assert_eq!(empty_rows[1].label.as_ref(), "Release");
        assert_eq!(empty_rows[1].action, Some(StudentMenuAction::Release));

        // Only active emulated_neighbors appear in the expanded submenu (UKBB_2_TWR is offline).
        let online = vec![AtcCallsign::new("UKBB_1_TWR")];
        let mut interaction = StudentInteraction::default();
        interaction.selected_aircraft = Some(AircraftId::new("ac_1"));
        interaction.menu_anchor = Some(point(px(120.0), px(120.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::ToggleTransferSubmenu,
                Some(&aircraft),
                &online,
            ),
            StudentMenuOutcome::SubmenuToggled
        ));
        assert!(interaction.transfer_submenu_open);
        assert!(interaction.menu_anchor.is_some());

        let props = student_menu_props(
            &interaction,
            &aircraft,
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
        let rows = student_menu_rows(&outbound.student, &[], &catalog(), false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label.as_ref(), "Cancel Transfer (→ UKBB_1_TWR)");
        assert_eq!(rows[0].action, Some(StudentMenuAction::CancelTransfer));

        let mut interaction = StudentInteraction::default();
        interaction.selected_aircraft = Some(AircraftId::new("ac_1"));
        interaction.menu_anchor = Some(point(px(50.0), px(50.0)));
        assert!(matches!(
            interaction.choose_menu_action(
                StudentMenuAction::CancelTransfer,
                Some(&outbound),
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
        let transferred_rows = student_menu_rows(&transferred.student, &[], &catalog(), false);
        assert_eq!(transferred_rows.len(), 1);
        assert_eq!(
            transferred_rows[0].label.as_ref(),
            "Transferred → UKBB_1_TWR"
        );
        assert!(transferred_rows[0].action.is_none());
    }
}
