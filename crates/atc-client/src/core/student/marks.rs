use atc_shared::{
    aircraft::{AircraftState, FlightRuleType, LabelControlState, StudentStatus},
    ids::AircraftId,
    protocol::{StudentAircraftChanges, StudentCommand},
    validation::{
        is_valid_assigned_altitude, is_valid_squawk, validate_assigned_identifier,
        validate_scratchpad,
    },
};
use gpui::SharedString;

use crate::{
    core::{
        lists::{classify_list_bucket, format_climb_altitude, ListBucket, TrafficListKind},
        role::StudentInteraction,
        student::runways::{ActiveRunways, RunwayUse},
    },
    sector::{Airport, SidProcedure},
};

/// Non-blocking cue surfaced when a student clicks an editable cell on a non-`Assumed` row.
pub const ASSUME_TO_EDIT_HINT: &str = "Assume aircraft to edit";

/// Student-editable columns inside the Departures and Arrivals lists and map context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditableListCell {
    Runway,
    Sid,
    Climb,
    Squawk,
    Status,
    Remarks,
}

impl EditableListCell {
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Runway => "RUNWAY",
            Self::Sid => "SID",
            Self::Climb => "CLIMB",
            Self::Squawk => "SQUAWK",
            Self::Status => "STATUS",
            Self::Remarks => "REMARKS",
        }
    }

    #[must_use]
    pub const fn placeholder(self) -> &'static str {
        match self {
            Self::Runway => "e.g. 36R",
            Self::Sid => "e.g. BASO1R",
            Self::Climb => "A50 / FL100 / 5000",
            Self::Squawk => "0000–7777",
            Self::Status => "",
            Self::Remarks => "Max 8 chars",
        }
    }

    #[must_use]
    pub const fn allowed_in_list(self, list: TrafficListKind) -> bool {
        match list {
            TrafficListKind::Departures => true,
            TrafficListKind::Arrivals => !matches!(self, Self::Sid | Self::Climb),
        }
    }
}

/// Where an active inline student mark editor is anchored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkEditorHost {
    List(TrafficListKind),
    MapMenu,
}

/// Active inline mark editor state owned by [`StudentInteraction`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCellEditor {
    pub aircraft_id: AircraftId,
    pub error: Option<SharedString>,
    pub host: MarkEditorHost,
    pub cell: EditableListCell,
}

/// Unified value submitted into an active student mark editor.
#[derive(Debug)]
pub(crate) enum MarkValue<'a> {
    Option(Option<String>),
    Status(StudentStatus),
    Text(&'a str),
}

/// Outcome of submitting a student mark edit.
#[derive(Debug)]
pub(crate) enum MarkEditorOutcome {
    Ignored,
    Changed,
    DispatchCommand(StudentCommand),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CellOptionProps {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub value: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StatusOptionProps {
    pub label: &'static str,
    pub status: StudentStatus,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CellEditorBodyProps {
    Options {
        options: Vec<CellOptionProps>,
        empty_notice: Option<&'static str>,
    },
    Status(Vec<StatusOptionProps>),
    TextInput {
        error: Option<SharedString>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CellEditorProps {
    pub list: TrafficListKind,
    pub aircraft_id: AircraftId,
    pub callsign: SharedString,
    pub cell: EditableListCell,
    pub title: &'static str,
    pub body: CellEditorBodyProps,
}

fn trimmed_non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

/// Returns `true` when `cell` is blocked because `aircraft` is a VFR flight (no SID / climb).
#[must_use]
pub const fn is_vfr_blocked(cell: EditableListCell, aircraft: &AircraftState) -> bool {
    matches!(aircraft.flight_plan.flight_rules, FlightRuleType::Vfr)
        && matches!(cell, EditableListCell::Sid | EditableListCell::Climb)
}

/// Returns the traffic list bucket used by the student map context menu.
#[must_use]
pub fn menu_bucket(aircraft: &AircraftState, airport: Option<&Airport>) -> ListBucket {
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
    if is_vfr_blocked(cell, aircraft) {
        return false;
    }
    if matches!(cell, EditableListCell::Sid | EditableListCell::Climb)
        && menu_bucket(aircraft, airport) == ListBucket::Arrival
    {
        return false;
    }
    true
}

/// Returns whether editing `cell` at `airport` opens a single-line text input instead of a dropdown.
#[must_use]
pub fn cell_uses_text_input(cell: EditableListCell, airport: Option<&Airport>) -> bool {
    match cell {
        EditableListCell::Climb | EditableListCell::Squawk | EditableListCell::Remarks => true,
        EditableListCell::Runway => airport.is_none_or(|airport| airport.runways.is_empty()),
        EditableListCell::Sid => airport.is_none_or(|airport| airport.sids.is_empty()),
        EditableListCell::Status => false,
    }
}

/// Returns the pre-filled text value when opening a text-based inline editor for `aircraft`.
#[must_use]
pub fn cell_initial_text(cell: EditableListCell, aircraft: &AircraftState) -> String {
    match cell {
        EditableListCell::Runway => aircraft
            .student
            .assigned_runway
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        EditableListCell::Sid => aircraft
            .student
            .assigned_sid
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        EditableListCell::Climb => format_climb_altitude(
            aircraft.student.assigned_altitude_ft,
            aircraft.flight_plan.flight_rules,
        )
        .unwrap_or_default(),
        EditableListCell::Squawk => aircraft
            .student
            .assigned_squawk
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        EditableListCell::Remarks => aircraft
            .student
            .scratchpad
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        EditableListCell::Status => String::new(),
    }
}

/// Normalizes a `CLMB` entry (`A50` -> `5000`, `FL100` -> `10000`, `5000` -> `5000`, empty/`---` -> `None`).
///
/// # Errors
///
/// Returns a concise inline validation error if the input is not a valid altitude in `1..=60_000` ft.
pub fn parse_climb_altitude(raw: &str) -> Result<Option<i32>, &'static str> {
    const ERR: &str = "Enter A50, FL100, or 100–60000 ft";
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "---" {
        return Ok(None);
    }
    let upper = trimmed.to_ascii_uppercase();
    let parsed_ft = if let Some(rest) = upper.strip_prefix("FL").or_else(|| upper.strip_prefix('F'))
    {
        rest.trim()
            .parse::<i32>()
            .ok()
            .and_then(|hundreds| hundreds.checked_mul(100))
    } else if let Some(rest) = upper.strip_prefix('A') {
        rest.trim()
            .parse::<i32>()
            .ok()
            .and_then(|hundreds| hundreds.checked_mul(100))
    } else {
        let digits = upper.strip_suffix("FT").unwrap_or(&upper).trim();
        digits.parse::<i32>().ok()
    };
    let Some(altitude_ft) = parsed_ft else {
        return Err(ERR);
    };
    if altitude_ft <= 0 || !is_valid_assigned_altitude(altitude_ft) {
        return Err(ERR);
    }
    Ok(Some(altitude_ft))
}

/// Normalizes an `aSSR` entry (4 octal digits `0000`–`7777`, empty/`----` -> `None`).
///
/// # Errors
///
/// Returns a concise inline validation error if the squawk is not four octal digits.
pub fn parse_squawk(raw: &str) -> Result<Option<String>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "----" {
        return Ok(None);
    }
    if is_valid_squawk(trimmed) {
        Ok(Some(trimmed.to_owned()))
    } else {
        Err("Squawk must be 4 octal digits (0000–7777)")
    }
}

/// Normalizes an `RMK` scratchpad entry (trimmed, `<= 8` Unicode scalar values, no control chars).
///
/// # Errors
///
/// Returns a concise inline validation error if the text exceeds 8 chars or contains control chars.
pub fn parse_remarks(raw: &str) -> Result<Option<String>, &'static str> {
    validate_scratchpad(raw)
}

/// Normalizes a free-text runway or SID fallback entry (trimmed ASCII, `<= 16` chars, uppercased).
///
/// # Errors
///
/// Returns a concise inline validation error if the identifier is non-ASCII, contains control chars,
/// or exceeds 16 characters.
pub fn parse_short_identifier(raw: &str) -> Result<Option<String>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "---" {
        return Ok(None);
    }
    validate_assigned_identifier(raw).map(|value| Some(value.to_ascii_uppercase()))
}

/// Builds a normalized [`StudentAircraftChanges`] payload from a text-input inline cell edit.
///
/// # Errors
///
/// Returns a validation error if the input is invalid for `cell`.
pub fn build_cell_text_changes(
    cell: EditableListCell,
    raw: &str,
) -> Result<StudentAircraftChanges, &'static str> {
    let mut changes = StudentAircraftChanges::default();
    match cell {
        EditableListCell::Runway => {
            changes.assigned_runway = Some(parse_short_identifier(raw)?);
        }
        EditableListCell::Sid => {
            changes.assigned_sid = Some(parse_short_identifier(raw)?);
        }
        EditableListCell::Climb => {
            changes.assigned_altitude_ft = Some(parse_climb_altitude(raw)?);
        }
        EditableListCell::Squawk => {
            changes.assigned_squawk = Some(parse_squawk(raw)?);
        }
        EditableListCell::Remarks => {
            changes.scratchpad = Some(parse_remarks(raw)?);
        }
        EditableListCell::Status => return Err("Select a status from the list"),
    }
    Ok(changes)
}

/// Builds a [`StudentAircraftChanges`] payload from a dropdown selection (`Runway` or `Sid`).
#[must_use]
pub fn build_cell_option_changes(
    cell: EditableListCell,
    value: Option<String>,
) -> Option<StudentAircraftChanges> {
    let mut changes = StudentAircraftChanges::default();
    match cell {
        EditableListCell::Runway => changes.assigned_runway = Some(value),
        EditableListCell::Sid => changes.assigned_sid = Some(value),
        EditableListCell::Climb
        | EditableListCell::Squawk
        | EditableListCell::Status
        | EditableListCell::Remarks => return None,
    }
    Some(changes)
}

/// Builds a [`StudentAircraftChanges`] payload for a `STS` dropdown selection.
#[must_use]
pub fn build_status_changes(status: StudentStatus) -> StudentAircraftChanges {
    StudentAircraftChanges {
        status: Some(status),
        ..StudentAircraftChanges::default()
    }
}

/// Ordered `StudentStatus` options offered in the inline `STS` dropdown for each list.
#[must_use]
pub const fn status_choices_for_list(list: TrafficListKind) -> &'static [StudentStatus] {
    match list {
        TrafficListKind::Departures => &[
            StudentStatus::None,
            StudentStatus::Cleared,
            StudentStatus::Pushback,
            StudentStatus::Startup,
            StudentStatus::TaxiOut,
            StudentStatus::DepReady,
            StudentStatus::Lineup,
            StudentStatus::Takeoff,
        ],
        TrafficListKind::Arrivals => &[
            StudentStatus::None,
            StudentStatus::TaxiIn,
            StudentStatus::Parked,
        ],
    }
}

/// Ordered `StudentStatus` options offered in the map context menu for an aircraft bucket.
#[must_use]
pub const fn status_choices_for_bucket(bucket: ListBucket) -> &'static [StudentStatus] {
    match bucket {
        ListBucket::Departure => status_choices_for_list(TrafficListKind::Departures),
        ListBucket::Arrival => status_choices_for_list(TrafficListKind::Arrivals),
        ListBucket::Both | ListBucket::None => &[
            StudentStatus::None,
            StudentStatus::Cleared,
            StudentStatus::Pushback,
            StudentStatus::Startup,
            StudentStatus::TaxiOut,
            StudentStatus::DepReady,
            StudentStatus::Lineup,
            StudentStatus::Takeoff,
            StudentStatus::TaxiIn,
            StudentStatus::Parked,
        ],
    }
}

/// Projects the inline mark editor body (dropdown options, status choices, or text input) for
/// an `Assumed` aircraft.
#[must_use]
pub(crate) fn cell_editor_body_props(
    cell: EditableListCell,
    error: Option<&SharedString>,
    aircraft: &AircraftState,
    airport: Option<&Airport>,
    active_runways: Option<&ActiveRunways>,
    sid_candidates: &[&SidProcedure],
    status_choices: &[StudentStatus],
) -> Option<CellEditorBodyProps> {
    if aircraft.student.label_control != LabelControlState::Assumed {
        return None;
    }
    if cell_uses_text_input(cell, airport) {
        return Some(CellEditorBodyProps::TextInput {
            error: error.cloned(),
        });
    }
    match cell {
        EditableListCell::Runway => {
            let airport = airport?;
            let assigned = trimmed_non_empty(aircraft.student.assigned_runway.as_deref());
            let mut options = Vec::with_capacity(airport.runways.len() + 1);
            options.push(CellOptionProps {
                label: "— Clear".into(),
                detail: None,
                value: None,
                active: assigned.is_none(),
            });
            for runway in &airport.runways {
                let is_dep = active_runways
                    .is_some_and(|active| active.is_active(&runway.name, RunwayUse::Dep));
                let is_arr = active_runways
                    .is_some_and(|active| active.is_active(&runway.name, RunwayUse::Arr));
                let detail = match (is_dep, is_arr) {
                    (true, true) => Some("DEP · ARR".into()),
                    (true, false) => Some("DEP".into()),
                    (false, true) => Some("ARR".into()),
                    (false, false) => runway
                        .course_deg
                        .map(|course| format!("{course:03}°").into()),
                };
                options.push(CellOptionProps {
                    label: runway.name.clone().into(),
                    detail,
                    value: Some(runway.name.clone()),
                    active: assigned
                        .is_some_and(|current| current.eq_ignore_ascii_case(&runway.name)),
                });
            }
            Some(CellEditorBodyProps::Options {
                options,
                empty_notice: None,
            })
        }
        EditableListCell::Sid => {
            let assigned = trimmed_non_empty(aircraft.student.assigned_sid.as_deref());
            let mut options = Vec::with_capacity(sid_candidates.len() + 1);
            options.push(CellOptionProps {
                label: "— Clear".into(),
                detail: None,
                value: None,
                active: assigned.is_none(),
            });
            for sid in sid_candidates {
                let detail = if sid.exit_fix.is_empty() {
                    Some(sid.runway.clone().into())
                } else {
                    Some(format!("{} · {}", sid.runway, sid.exit_fix).into())
                };
                options.push(CellOptionProps {
                    label: sid.name.clone().into(),
                    detail,
                    value: Some(sid.name.clone()),
                    active: assigned.is_some_and(|current| current.eq_ignore_ascii_case(&sid.name)),
                });
            }
            let empty_notice = sid_candidates
                .is_empty()
                .then_some("No active DEP runways or matching SIDs.");
            Some(CellEditorBodyProps::Options {
                options,
                empty_notice,
            })
        }
        EditableListCell::Status => {
            let options = status_choices
                .iter()
                .map(|&status| StatusOptionProps {
                    label: status.short_label().unwrap_or("— Clear"),
                    status,
                    active: aircraft.student.status == status,
                })
                .collect();
            Some(CellEditorBodyProps::Status(options))
        }
        EditableListCell::Climb | EditableListCell::Squawk | EditableListCell::Remarks => None,
    }
}

/// Projects the active inline cell editor popover props for an `Assumed` aircraft in DEP/ARR lists.
#[must_use]
pub(crate) fn cell_editor_props(
    editor: &ActiveCellEditor,
    aircraft: &AircraftState,
    airport: &Airport,
    active_runways: Option<&ActiveRunways>,
    sid_candidates: &[&SidProcedure],
) -> Option<CellEditorProps> {
    let MarkEditorHost::List(list) = editor.host else {
        return None;
    };
    let body = cell_editor_body_props(
        editor.cell,
        editor.error.as_ref(),
        aircraft,
        Some(airport),
        active_runways,
        sid_candidates,
        status_choices_for_list(list),
    )?;

    Some(CellEditorProps {
        list,
        aircraft_id: editor.aircraft_id.clone(),
        callsign: aircraft.callsign.clone().into(),
        cell: editor.cell,
        title: editor.cell.title(),
        body,
    })
}

impl StudentInteraction {
    /// Opens an inline cell editor in the given departure or arrival list for `target`.
    pub(crate) fn open_list_mark_editor(
        &mut self,
        list: TrafficListKind,
        target: &AircraftState,
        cell: EditableListCell,
    ) -> bool {
        if !cell.allowed_in_list(list) {
            return false;
        }
        self.selected_aircraft = Some(target.aircraft_id.clone());
        self.runway_picker_open = false;
        self.dismiss_menu();

        if is_vfr_blocked(cell, target) {
            self.active_cell_editor = None;
            self.edit_hint = None;
            return true;
        }

        if target.student.label_control != LabelControlState::Assumed {
            self.active_cell_editor = None;
            self.edit_hint = Some((list, ASSUME_TO_EDIT_HINT.into()));
            return true;
        }

        self.edit_hint = None;
        self.active_cell_editor = Some(ActiveCellEditor {
            host: MarkEditorHost::List(list),
            aircraft_id: target.aircraft_id.clone(),
            cell,
            error: None,
        });
        true
    }

    /// Toggles an inline mark editor inside the open student map context menu.
    pub(crate) fn toggle_map_mark_editor(
        &mut self,
        target: &AircraftState,
        cell: EditableListCell,
    ) -> bool {
        let already_open = self.active_cell_editor.as_ref().is_some_and(|editor| {
            editor.host == MarkEditorHost::MapMenu
                && editor.aircraft_id == target.aircraft_id
                && editor.cell == cell
        });
        if already_open {
            self.active_cell_editor = None;
        } else {
            self.active_cell_editor = Some(ActiveCellEditor {
                host: MarkEditorHost::MapMenu,
                aircraft_id: target.aircraft_id.clone(),
                cell,
                error: None,
            });
        }
        true
    }

    /// Closes the active cell editor if it matches `list` (or unconditionally when `list` is `None`).
    pub(crate) fn close_mark_editor_if_matching(&mut self, list: Option<TrafficListKind>) -> bool {
        let should_close = self.active_cell_editor.as_ref().is_some_and(|editor| {
            list.is_none_or(|kind| editor.host == MarkEditorHost::List(kind))
        });
        if should_close {
            self.active_cell_editor = None;
            true
        } else {
            false
        }
    }

    /// Unified submit path for dropdown option, status choice, and text-input student mark edits.
    pub(crate) fn submit_mark(
        &mut self,
        value: MarkValue<'_>,
        aircraft: &[AircraftState],
    ) -> MarkEditorOutcome {
        let Some(editor) = self.active_cell_editor.as_ref() else {
            return MarkEditorOutcome::Ignored;
        };
        if matches!(value, MarkValue::Status(_)) && editor.cell != EditableListCell::Status {
            return MarkEditorOutcome::Ignored;
        }
        let host = editor.host;
        let aircraft_id = editor.aircraft_id.clone();
        let cell = editor.cell;

        let is_assumed = aircraft.iter().any(|entry| {
            entry.aircraft_id == aircraft_id
                && entry.student.label_control == LabelControlState::Assumed
        });
        if !is_assumed {
            self.active_cell_editor = None;
            match host {
                MarkEditorHost::List(list) => {
                    self.edit_hint = Some((list, ASSUME_TO_EDIT_HINT.into()));
                }
                MarkEditorHost::MapMenu => {
                    self.dismiss_menu();
                }
            }
            return MarkEditorOutcome::Changed;
        }

        let changes = match value {
            MarkValue::Option(option) => {
                self.active_cell_editor = None;
                if host == MarkEditorHost::MapMenu {
                    self.dismiss_menu();
                }
                let Some(changes) = build_cell_option_changes(cell, option) else {
                    return MarkEditorOutcome::Changed;
                };
                changes
            }
            MarkValue::Status(status) => {
                self.active_cell_editor = None;
                if host == MarkEditorHost::MapMenu {
                    self.dismiss_menu();
                }
                build_status_changes(status)
            }
            MarkValue::Text(raw) => match build_cell_text_changes(cell, raw) {
                Ok(changes) => {
                    self.active_cell_editor = None;
                    self.edit_hint = None;
                    if host == MarkEditorHost::MapMenu {
                        self.dismiss_menu();
                    }
                    changes
                }
                Err(message) => {
                    if let Some(active) = self.active_cell_editor.as_mut() {
                        active.error = Some(message.into());
                    }
                    return MarkEditorOutcome::Changed;
                }
            },
        };

        MarkEditorOutcome::DispatchCommand(StudentCommand::UpdateAircraft {
            aircraft_id,
            changes,
        })
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
            MovementMode, PhysicalAircraftState, StudentAircraftState, StudentStatus,
            WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
        protocol::StudentCommand,
    };

    use super::*;
    use crate::{
        core::lists::candidate_sids,
        sector::{self, Sector},
    };

    fn test_sector_with_sids() -> Sector {
        let dir = tempfile::tempdir().unwrap();
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(
            dir.path().join("TEST.isc"),
            "[GEO]\nF;zzaa.geo\n[RUNWAY]\nF;zzaa.rwy\n[SID]\nF;zzaa.sid\n",
        )
        .unwrap();
        std::fs::write(include.join("zzaa.geo"), "50.0;10.0;50.1;10.1;RUNWAY;\n").unwrap();
        std::fs::write(
            include.join("zzaa.rwy"),
            "ZZAA;36R;18L;50.0;10.0;50.1;10.0;360;180;\n",
        )
        .unwrap();
        std::fs::write(include.join("zzaa.sid"), "ZZAA;36R;BASO1R;BASOR;BASOR;\n").unwrap();
        sector::load(&dir.path().join("TEST.isc")).unwrap()
    }

    fn make_aircraft(id: &str) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new(id),
            origin: AircraftOrigin::Scenario,
            callsign: "DEP1".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "ZZAA".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: "BASOR".into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                movement_mode: MovementMode::Holding,
                ground_state: GroundState::Cleared,
                ..PhysicalAircraftState::parked_at(50.0, 10.0, 360.0)
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    #[test]
    fn normalizes_inline_cell_edits_and_rejects_invalid_values() {
        assert_eq!(parse_climb_altitude("A50"), Ok(Some(5_000)));
        assert_eq!(parse_climb_altitude("a040"), Ok(Some(4_000)));
        assert_eq!(parse_climb_altitude("FL100"), Ok(Some(10_000)));
        assert_eq!(parse_climb_altitude("f360"), Ok(Some(36_000)));
        assert_eq!(parse_climb_altitude("5000"), Ok(Some(5_000)));
        assert_eq!(parse_climb_altitude("  "), Ok(None));
        assert_eq!(parse_climb_altitude("---"), Ok(None));
        assert!(parse_climb_altitude("0").is_err());
        assert!(parse_climb_altitude("-500").is_err());
        assert!(parse_climb_altitude("FL700").is_err());
        assert!(parse_climb_altitude("INVALID").is_err());

        assert_eq!(parse_squawk("4123"), Ok(Some("4123".into())));
        assert_eq!(parse_squawk(" "), Ok(None));
        assert_eq!(parse_squawk("----"), Ok(None));
        assert!(parse_squawk("8123").is_err());
        assert!(parse_squawk("123").is_err());

        assert_eq!(parse_remarks(" HP B "), Ok(Some("HP B".into())));
        assert_eq!(parse_remarks(""), Ok(None));
        assert_eq!(parse_remarks("12345678"), Ok(Some("12345678".into())));
        assert!(parse_remarks("123456789").is_err());

        let climb = build_cell_text_changes(EditableListCell::Climb, "A50").unwrap();
        assert_eq!(climb.assigned_altitude_ft, Some(Some(5_000)));
        assert_eq!(climb.assigned_squawk, None);

        let rmk = build_cell_text_changes(EditableListCell::Remarks, " HP B ").unwrap();
        assert_eq!(rmk.scratchpad, Some(Some("HP B".into())));

        let rwy = build_cell_option_changes(EditableListCell::Runway, Some("36R".into())).unwrap();
        assert_eq!(rwy.assigned_runway, Some(Some("36R".into())));

        let clear_sid = build_cell_option_changes(EditableListCell::Sid, None).unwrap();
        assert_eq!(clear_sid.assigned_sid, Some(None));

        let status = build_status_changes(StudentStatus::TaxiOut);
        assert_eq!(status.status, Some(StudentStatus::TaxiOut));
    }

    #[test]
    fn cell_editor_props_and_submit_mark_gate_on_assumed_state() {
        assert!(
            status_choices_for_list(TrafficListKind::Departures).contains(&StudentStatus::DepReady)
        );
        assert!(
            !status_choices_for_list(TrafficListKind::Departures).contains(&StudentStatus::Parked)
        );
        assert_eq!(
            status_choices_for_list(TrafficListKind::Arrivals),
            &[
                StudentStatus::None,
                StudentStatus::TaxiIn,
                StudentStatus::Parked,
            ]
        );
        assert!(status_choices_for_bucket(ListBucket::Both).contains(&StudentStatus::DepReady));
        assert!(status_choices_for_bucket(ListBucket::Both).contains(&StudentStatus::Parked));

        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];
        let mut aircraft = make_aircraft("ac_1");
        let editor = ActiveCellEditor {
            host: MarkEditorHost::List(TrafficListKind::Departures),
            aircraft_id: aircraft.aircraft_id.clone(),
            cell: EditableListCell::Sid,
            error: None,
        };
        let candidates = candidate_sids(&["36R"], &aircraft.flight_plan.route, &airport.sids);

        assert!(cell_editor_props(&editor, &aircraft, airport, None, &candidates).is_none());

        aircraft.student.label_control = LabelControlState::Assumed;
        aircraft.student.assigned_sid = Some("BASO1R".into());
        let props = cell_editor_props(&editor, &aircraft, airport, None, &candidates).unwrap();
        let CellEditorBodyProps::Options {
            options,
            empty_notice,
        } = props.body
        else {
            panic!("expected SID options");
        };
        assert!(empty_notice.is_none());
        assert_eq!(options[0].value, None);
        assert_eq!(options[1].value.as_deref(), Some("BASO1R"));
        assert!(options[1].active);
        assert_eq!(
            options[1].detail.as_ref().map(AsRef::as_ref),
            Some("36R · BASOR")
        );

        let map_editor = ActiveCellEditor {
            host: MarkEditorHost::MapMenu,
            ..editor
        };
        assert!(cell_editor_props(&map_editor, &aircraft, airport, None, &candidates).is_none());

        // Unified submit_mark path handles Text, Option, and Status.
        let mut interaction = StudentInteraction::default();
        assert!(interaction.open_list_mark_editor(
            TrafficListKind::Departures,
            &aircraft,
            EditableListCell::Remarks,
        ));
        assert!(matches!(
            interaction.submit_mark(MarkValue::Text("HP B"), &[aircraft.clone()]),
            MarkEditorOutcome::DispatchCommand(StudentCommand::UpdateAircraft { changes, .. })
                if changes.scratchpad == Some(Some("HP B".into()))
        ));
        assert!(interaction.active_cell_editor.is_none());
    }
}
