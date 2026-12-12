use std::borrow::Cow;

use atc_shared::{
    aircraft::{
        AircraftState, FlightRuleType, LabelControlState, RunwayClearance, StudentStatus,
        WakeTurbulenceCategory,
    },
    ground::GroundState,
    ids::AircraftId,
    protocol::StudentAircraftChanges,
    session::DEFAULT_TRANSITION_ALTITUDE_FT,
    validation::{
        is_valid_assigned_altitude, is_valid_squawk, validate_assigned_identifier,
        validate_scratchpad,
    },
};
use gpui::SharedString;

use crate::sector::{self, Airport, SidProcedure};

use super::{
    runways::{ActiveRunways, RunwayUse},
    traffic::format_label_altitude,
    transfers::{control_visual_state, ControlVisualState},
    visibility::AircraftVisibilityPolicy,
};

/// Non-blocking cue surfaced when a student clicks an editable cell on a non-`Assumed` row.
pub const ASSUME_TO_EDIT_HINT: &str = "Assume aircraft to edit";

/// Operational traffic list overlay selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrafficListKind {
    Departures,
    Arrivals,
}

/// Toggle, collapse, and header-filter state for a single traffic list overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ListPanelState {
    pub open: bool,
    pub collapsed: bool,
    pub filter: ListFilter,
}

/// UI state for both Departures and Arrivals corner overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrafficListsState {
    pub departures: ListPanelState,
    pub arrivals: ListPanelState,
}

impl TrafficListsState {
    /// Default state for a joined student session (both corner overlays open and expanded).
    #[must_use]
    pub const fn student_default() -> Self {
        Self {
            departures: ListPanelState {
                open: true,
                collapsed: false,
                filter: ListFilter::All,
            },
            arrivals: ListPanelState {
                open: true,
                collapsed: false,
                filter: ListFilter::All,
            },
        }
    }

    #[must_use]
    pub const fn panel(&self, kind: TrafficListKind) -> &ListPanelState {
        match kind {
            TrafficListKind::Departures => &self.departures,
            TrafficListKind::Arrivals => &self.arrivals,
        }
    }

    pub const fn panel_mut(&mut self, kind: TrafficListKind) -> &mut ListPanelState {
        match kind {
            TrafficListKind::Departures => &mut self.departures,
            TrafficListKind::Arrivals => &mut self.arrivals,
        }
    }

    pub const fn toggle_open(&mut self, kind: TrafficListKind) -> bool {
        let panel = self.panel_mut(kind);
        panel.open = !panel.open;
        if panel.open {
            panel.collapsed = false;
        }
        true
    }

    pub const fn close(&mut self, kind: TrafficListKind) -> bool {
        let panel = self.panel_mut(kind);
        if panel.open {
            panel.open = false;
            true
        } else {
            false
        }
    }

    pub const fn toggle_collapsed(&mut self, kind: TrafficListKind) -> bool {
        let panel = self.panel_mut(kind);
        if !panel.open {
            return false;
        }
        panel.collapsed = !panel.collapsed;
        true
    }

    pub fn set_filter(&mut self, kind: TrafficListKind, filter: ListFilter) -> bool {
        let panel = self.panel_mut(kind);
        if panel.filter == filter {
            false
        } else {
            panel.filter = filter;
            true
        }
    }
}

/// Student-editable columns inside the Departures and Arrivals lists.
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

/// Active inline mark editor state owned by [`StudentInteraction`](super::role::StudentInteraction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveCellEditor {
    pub aircraft_id: AircraftId,
    pub error: Option<SharedString>,
    pub host: MarkEditorHost,
    pub cell: EditableListCell,
}

/// Header filter pill for Departure and Arrival lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListFilter {
    #[default]
    All,
    Mine,
}

/// Which operational traffic list(s) a visible aircraft belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListBucket {
    Departure,
    Arrival,
    Both,
    None,
}

/// Validation status of an aircraft's assigned SID against `Airport.sids`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidMatch {
    /// VFR flight — no SID applies.
    Vfr,
    /// Assigned SID matches a published procedure for `assigned_runway`.
    Valid,
    /// Assigned SID does not exist for `assigned_runway` even though `Airport.sids`
    /// publishes procedures for that runway (highlights in coral).
    Mismatch,
    /// Sector has no `.sid` data for the runway, or runway/SID is not yet assigned.
    Unverified,
}

/// Pure view-model row for the compact Departures overlay list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepartureRow {
    pub aircraft_id: AircraftId,
    pub callsign: String,
    pub aircraft_type: String,
    pub ades: String,
    pub assigned_runway: Option<String>,
    pub assigned_sid: Option<String>,
    pub climb_label: Cow<'static, str>,
    pub assigned_squawk: Option<String>,
    pub scratchpad: Option<String>,
    /// Live airborne altitude indicator (e.g. `015+`), or `None` when on the ground.
    pub altitude_label: Option<String>,
    pub wake: WakeTurbulenceCategory,
    pub flight_rules: FlightRuleType,
    pub sid_match: SidMatch,
    pub status: StudentStatus,
    pub control_state: ControlVisualState,
    pub selected: bool,
}

/// Pure view-model row for the compact Arrivals overlay list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrivalRow {
    pub aircraft_id: AircraftId,
    pub callsign: String,
    pub aircraft_type: String,
    pub assigned_runway: Option<String>,
    pub assigned_squawk: Option<String>,
    pub scratchpad: Option<String>,
    /// Live airborne altitude indicator (e.g. `025-`), or `None` when on the ground.
    pub altitude_label: Option<String>,
    pub wake: WakeTurbulenceCategory,
    pub flight_rules: FlightRuleType,
    pub status: StudentStatus,
    pub control_state: ControlVisualState,
    pub selected: bool,
}

/// Projected Departure and Arrival lists after visibility and header filtering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrafficListsProjection {
    pub departures: Vec<DepartureRow>,
    pub arrivals: Vec<ArrivalRow>,
    /// Visible departures before `dep_filter` (`ALL`/`MINE`) is applied.
    pub total_departures: usize,
    /// Visible arrivals before `arr_filter` (`ALL`/`MINE`) is applied.
    pub total_arrivals: usize,
}

#[must_use]
pub const fn flight_rule_code(flight_rules: FlightRuleType) -> &'static str {
    match flight_rules {
        FlightRuleType::Ifr => "I",
        FlightRuleType::Vfr => "V",
    }
}

/// Classifies an aircraft into Departures, Arrivals, Both (local flight), or None (overflight).
#[must_use]
pub fn classify_list_bucket(aircraft: &AircraftState, airport: &Airport) -> ListBucket {
    match aircraft.physical.ground_state {
        GroundState::New
        | GroundState::Cleared
        | GroundState::Pushback
        | GroundState::Startup
        | GroundState::TaxiOut
        | GroundState::DepReady => ListBucket::Departure,
        GroundState::Arrived | GroundState::TaxiIn | GroundState::Shutdown => ListBucket::Arrival,
        GroundState::Flight => {
            let is_dep = matches_airport_icao(airport, &aircraft.flight_plan.departure_airfield);
            let is_arr = matches_airport_icao(airport, &aircraft.flight_plan.destination_airfield);
            match (is_dep, is_arr) {
                (true, true) => ListBucket::Both,
                (true, false) => ListBucket::Departure,
                (false, true)
                    if matches!(
                        aircraft.physical.runway_clearance,
                        Some(RunwayClearance::Takeoff { .. })
                    ) =>
                {
                    ListBucket::Departure
                }
                (false, true) => ListBucket::Arrival,
                (false, false) => match aircraft.physical.runway_clearance {
                    Some(RunwayClearance::Takeoff { .. }) => ListBucket::Departure,
                    Some(RunwayClearance::Landing { .. }) => ListBucket::Arrival,
                    None => ListBucket::None,
                },
            }
        }
    }
}

/// Evaluates whether an aircraft's assigned SID matches `airport_sids` for its assigned runway.
#[must_use]
pub fn sid_status(aircraft: &AircraftState, airport_sids: &[SidProcedure]) -> SidMatch {
    if aircraft.flight_plan.flight_rules == FlightRuleType::Vfr {
        return SidMatch::Vfr;
    }
    let Some(assigned_sid) = trimmed_non_empty(aircraft.student.assigned_sid.as_deref()) else {
        return SidMatch::Unverified;
    };
    let Some(assigned_runway) = trimmed_non_empty(aircraft.student.assigned_runway.as_deref())
    else {
        return SidMatch::Unverified;
    };
    let mut runway_has_sids = false;
    for sid in airport_sids {
        if sid.runway.eq_ignore_ascii_case(assigned_runway) {
            runway_has_sids = true;
            if sid.name.eq_ignore_ascii_case(assigned_sid) {
                return SidMatch::Valid;
            }
        }
    }
    if runway_has_sids {
        SidMatch::Mismatch
    } else {
        SidMatch::Unverified
    }
}

/// Returns candidate SIDs filtered by `runway_filter` (or all airport SIDs if `runway_filter`
/// contains no non-empty runways), floating SIDs whose `exit_fix` matches the first route fix
/// to the top in stable order.
#[must_use]
pub fn candidate_sids<'a, S: AsRef<str>>(
    runway_filter: &[S],
    route: &str,
    airport_sids: &'a [SidProcedure],
) -> Vec<&'a SidProcedure> {
    let has_runway_filter = runway_filter
        .iter()
        .any(|runway| !runway.as_ref().trim().is_empty());
    let mut candidates: Vec<&'a SidProcedure> = airport_sids
        .iter()
        .filter(|sid| {
            !has_runway_filter
                || runway_filter.iter().any(|runway| {
                    let runway = runway.as_ref().trim();
                    !runway.is_empty() && sid.runway.eq_ignore_ascii_case(runway)
                })
        })
        .collect();

    if let Some(first_fix) = first_route_fix(route) {
        candidates.sort_by_key(|sid| {
            sid.exit_fix.is_empty() || !sid.exit_fix.eq_ignore_ascii_case(first_fix)
        });
    }
    candidates
}

/// Formats an assigned initial climb altitude for the compact `CLMB` column
/// (`5000` -> `A50`, `10000` -> `FL100`, VFR or unset -> `---`).
#[must_use]
pub fn format_climb_altitude(
    altitude_ft: Option<i32>,
    flight_rules: FlightRuleType,
) -> Cow<'static, str> {
    if flight_rules == FlightRuleType::Vfr {
        return Cow::Borrowed("---");
    }
    let Some(alt) = altitude_ft.filter(|&alt| alt > 0) else {
        return Cow::Borrowed("---");
    };
    if alt >= 10_000 {
        Cow::Owned(format!("FL{}", alt / 100))
    } else if alt >= 100 {
        Cow::Owned(format!("A{:02}", alt / 100))
    } else {
        Cow::Owned(format!("{alt}ft"))
    }
}

/// Builds Departure and Arrival list projections applying airport matching,
/// [`AircraftVisibilityPolicy`], `GroundState` bucketing, and `ALL`/`MINE` filtering.
#[must_use]
pub fn build_lists(
    required_airport: Option<&str>,
    viewed_airport: &Airport,
    aircraft: &[AircraftState],
    visibility: AircraftVisibilityPolicy,
    dep_filter: ListFilter,
    arr_filter: ListFilter,
    selected_aircraft: Option<&AircraftId>,
) -> TrafficListsProjection {
    build_lists_with_transition(
        required_airport,
        viewed_airport,
        aircraft,
        visibility,
        dep_filter,
        arr_filter,
        selected_aircraft,
        DEFAULT_TRANSITION_ALTITUDE_FT,
    )
}

/// Builds Departure and Arrival list projections using `transition_altitude_ft` to format live
/// airborne altitudes.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "Pure projection takes read-only list filters, visibility policy, and transition altitude."
)]
pub fn build_lists_with_transition(
    required_airport: Option<&str>,
    viewed_airport: &Airport,
    aircraft: &[AircraftState],
    visibility: AircraftVisibilityPolicy,
    dep_filter: ListFilter,
    arr_filter: ListFilter,
    selected_aircraft: Option<&AircraftId>,
    transition_altitude_ft: i32,
) -> TrafficListsProjection {
    if !required_airport.is_none_or(|icao| sector::matches_icao(viewed_airport, icao)) {
        return TrafficListsProjection::default();
    }

    let mut projection = TrafficListsProjection::default();
    for entry in aircraft {
        if !visibility.is_visible(entry) {
            continue;
        }
        let bucket = classify_list_bucket(entry, viewed_airport);
        let selected = selected_aircraft.is_some_and(|id| id == &entry.aircraft_id);
        let altitude_label = (entry.physical.ground_state == GroundState::Flight).then(|| {
            format_label_altitude(
                entry.physical.altitude_ft,
                entry.physical.vertical_speed_fpm,
                transition_altitude_ft,
            )
        });

        if matches!(bucket, ListBucket::Departure | ListBucket::Both) {
            projection.total_departures += 1;
            if matches_filter(entry, dep_filter) {
                projection.departures.push(DepartureRow {
                    aircraft_id: entry.aircraft_id.clone(),
                    callsign: entry.callsign.clone(),
                    aircraft_type: entry.aircraft_type.clone(),
                    ades: entry.flight_plan.destination_airfield.trim().to_owned(),
                    assigned_runway: trimmed_owned(entry.student.assigned_runway.as_deref()),
                    assigned_sid: trimmed_owned(entry.student.assigned_sid.as_deref()),
                    climb_label: format_climb_altitude(
                        entry.student.assigned_altitude_ft,
                        entry.flight_plan.flight_rules,
                    ),
                    assigned_squawk: trimmed_owned(entry.student.assigned_squawk.as_deref()),
                    scratchpad: trimmed_owned(entry.student.scratchpad.as_deref()),
                    altitude_label: altitude_label.clone(),
                    wake: entry.wake_turbulence,
                    flight_rules: entry.flight_plan.flight_rules,
                    sid_match: sid_status(entry, &viewed_airport.sids),
                    status: entry.student.status,
                    control_state: control_visual_state(&entry.student),
                    selected,
                });
            }
        }

        if matches!(bucket, ListBucket::Arrival | ListBucket::Both) {
            projection.total_arrivals += 1;
            if matches_filter(entry, arr_filter) {
                projection.arrivals.push(ArrivalRow {
                    aircraft_id: entry.aircraft_id.clone(),
                    callsign: entry.callsign.clone(),
                    aircraft_type: entry.aircraft_type.clone(),
                    assigned_runway: trimmed_owned(entry.student.assigned_runway.as_deref()),
                    assigned_squawk: trimmed_owned(entry.student.assigned_squawk.as_deref()),
                    scratchpad: trimmed_owned(entry.student.scratchpad.as_deref()),
                    altitude_label,
                    wake: entry.wake_turbulence,
                    flight_rules: entry.flight_plan.flight_rules,
                    status: entry.student.status,
                    control_state: control_visual_state(&entry.student),
                    selected,
                });
            }
        }
    }
    projection
}

fn matches_airport_icao(airport: &Airport, icao: &str) -> bool {
    let trimmed = icao.trim();
    !trimmed.is_empty() && sector::matches_icao(airport, trimmed)
}

const fn matches_filter(aircraft: &AircraftState, filter: ListFilter) -> bool {
    match filter {
        ListFilter::All => true,
        ListFilter::Mine => {
            matches!(aircraft.student.label_control, LabelControlState::Assumed)
                || aircraft.student.pending_transfer.is_some()
        }
    }
}

fn first_route_fix(route: &str) -> Option<&str> {
    let mut tokens = route.split_whitespace();
    let first = tokens.next()?;
    let candidate = if first.eq_ignore_ascii_case("DCT") {
        tokens.next()?
    } else {
        first
    };
    let fix = candidate.split('/').next().unwrap_or(candidate).trim();
    (!fix.is_empty()).then_some(fix)
}

fn trimmed_non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

fn trimmed_owned(value: Option<&str>) -> Option<String> {
    trimmed_non_empty(value).map(str::to_owned)
}

/// Returns whether editing `cell` at `airport` opens a single-line text input instead of a dropdown.
#[must_use]
pub const fn cell_uses_text_input(cell: EditableListCell, airport: &Airport) -> bool {
    match cell {
        EditableListCell::Climb | EditableListCell::Squawk | EditableListCell::Remarks => true,
        EditableListCell::Runway => airport.runways.is_empty(),
        EditableListCell::Sid => airport.sids.is_empty(),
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
        EditableListCell::Climb => {
            let formatted = format_climb_altitude(
                aircraft.student.assigned_altitude_ft,
                aircraft.flight_plan.flight_rules,
            );
            if formatted == "---" {
                String::new()
            } else {
                formatted.into_owned()
            }
        }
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
    let parsed_ft = if let Some(rest) = upper
        .strip_prefix("FL")
        .or_else(|| upper.strip_prefix('F'))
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListToggleButtonProps {
    pub kind: TrafficListKind,
    pub label: SharedString,
    pub open: bool,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DepartureListProps {
    pub total_count: usize,
    pub collapsed: bool,
    pub filter: ListFilter,
    pub show_altitude: bool,
    pub rows: Vec<DepartureRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArrivalListProps {
    pub total_count: usize,
    pub collapsed: bool,
    pub filter: ListFilter,
    pub show_altitude: bool,
    pub rows: Vec<ArrivalRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrafficListsOverlayProps {
    pub airport_icao: SharedString,
    pub read_only: bool,
    pub edit_hint: Option<(TrafficListKind, SharedString)>,
    pub departures: Option<DepartureListProps>,
    pub arrivals: Option<ArrivalListProps>,
    pub active_editor: Option<CellEditorProps>,
}

/// Projects the top-bar `[DEP (N)]` and `[ARR (N)]` toggle buttons.
#[must_use]
pub(crate) fn list_toggle_buttons(
    lists_state: &TrafficListsState,
    projection: &TrafficListsProjection,
) -> [ListToggleButtonProps; 2] {
    [
        ListToggleButtonProps {
            kind: TrafficListKind::Departures,
            label: format!("DEP ({})", projection.total_departures).into(),
            open: lists_state.departures.open,
        },
        ListToggleButtonProps {
            kind: TrafficListKind::Arrivals,
            label: format!("ARR ({})", projection.total_arrivals).into(),
            open: lists_state.arrivals.open,
        },
    ]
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
    let uses_text = match cell {
        EditableListCell::Climb | EditableListCell::Squawk | EditableListCell::Remarks => true,
        EditableListCell::Runway => airport.is_none_or(|airport| airport.runways.is_empty()),
        EditableListCell::Sid => airport.is_none_or(|airport| airport.sids.is_empty()),
        EditableListCell::Status => false,
    };
    if uses_text {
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

/// Projects the corner Departures & Arrivals overlays (returning `None` when both are closed).
#[must_use]
pub(crate) fn traffic_lists_overlay_props(
    airport_icao: &str,
    lists_state: &TrafficListsState,
    projection: TrafficListsProjection,
    read_only: bool,
    show_altitude: bool,
    edit_hint: Option<(TrafficListKind, SharedString)>,
    active_editor: Option<CellEditorProps>,
) -> Option<TrafficListsOverlayProps> {
    if !lists_state.departures.open && !lists_state.arrivals.open {
        return None;
    }
    let departures = lists_state.departures.open.then_some(DepartureListProps {
        total_count: projection.total_departures,
        collapsed: lists_state.departures.collapsed,
        filter: lists_state.departures.filter,
        show_altitude,
        rows: projection.departures,
    });
    let arrivals = lists_state.arrivals.open.then_some(ArrivalListProps {
        total_count: projection.total_arrivals,
        collapsed: lists_state.arrivals.collapsed,
        filter: lists_state.arrivals.filter,
        show_altitude,
        rows: projection.arrivals,
    });
    let active_editor = active_editor.filter(|editor| match editor.list {
        TrafficListKind::Departures => departures.as_ref().is_some_and(|list| !list.collapsed),
        TrafficListKind::Arrivals => arrivals.as_ref().is_some_and(|list| !list.collapsed),
    });
    Some(TrafficListsOverlayProps {
        airport_icao: airport_icao.to_owned().into(),
        read_only,
        edit_hint: (!read_only).then_some(edit_hint).flatten(),
        departures,
        arrivals,
        active_editor,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
            MovementMode, PhysicalAircraftState, SquawkMode, StudentAircraftState, StudentStatus,
            WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
    };

    use super::{
        build_lists, candidate_sids, classify_list_bucket, flight_rule_code, format_climb_altitude,
        sid_status, ListBucket, ListFilter, SidMatch,
    };
    use crate::{
        core::visibility::AircraftVisibilityPolicy,
        sector::{self, Airport, Sector, SidProcedure},
    };

    fn test_sector_with_sids() -> Sector {
        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("TEST.isc");
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        fs::write(&manifest, "[GEO]\nF;zzaa.geo\n").unwrap();
        fs::write(
            include.join("zzaa.geo"),
            "50.00;10.00;50.01;10.00;RUNWAY;\n",
        )
        .unwrap();
        fs::write(
            include.join("zzaa.sid"),
            concat!(
                "ZZAA;36R;BASO1R;BASOR;BASOR;\n",
                "ZZAA;36R;KAFE1R;KAFEL;KAFEL;\n",
                "ZZAA;36R;BASO1C;BASOR;BASOR;\n",
                "ZZAA;36L;BASO1S;BASOR;BASOR;\n",
                "ZZAA;18L;BASO1A;BASOR;BASOR;\n",
            ),
        )
        .unwrap();
        sector::load(&manifest).unwrap()
    }

    fn make_aircraft(
        id: &str,
        callsign: &str,
        ground_state: GroundState,
        adep: &str,
        ades: &str,
        lat_deg: f64,
        lon_deg: f64,
    ) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new(id),
            origin: AircraftOrigin::Scenario,
            callsign: callsign.into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: adep.into(),
                destination_airfield: ades.into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: "BASOR L984 SUI".into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg,
                lon_deg,
                heading_deg: 0.0,
                altitude_ft: if ground_state == GroundState::Flight {
                    2_500.0
                } else {
                    400.0
                },
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                vertical_speed_fpm: 0.0,
                movement_mode: MovementMode::Parked,
                squawk_mode: SquawkMode::Standby,
                squawk_code: None,
                stand_label: None,
                ground_state,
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
        }
    }

    #[test]
    fn classifies_every_ground_state_and_airborne_flight_plan_into_dep_or_arr() {
        let mut sector = test_sector_with_sids();
        let airport: &mut Airport = &mut sector.airports[0];
        airport.id = "ZZAA_LAYOUT".into();

        for state in [
            GroundState::New,
            GroundState::Cleared,
            GroundState::Pushback,
            GroundState::Startup,
            GroundState::TaxiOut,
            GroundState::DepReady,
        ] {
            let aircraft = make_aircraft("dep", "DEP1", state, "XXXX", "YYYY", 50.0, 10.0);
            assert_eq!(
                classify_list_bucket(&aircraft, airport),
                ListBucket::Departure
            );
        }

        for state in [
            GroundState::Arrived,
            GroundState::TaxiIn,
            GroundState::Shutdown,
        ] {
            let aircraft = make_aircraft("arr", "ARR1", state, "XXXX", "YYYY", 50.0, 10.0);
            assert_eq!(
                classify_list_bucket(&aircraft, airport),
                ListBucket::Arrival
            );
        }

        let airborne_dep = make_aircraft(
            "f1",
            "FLT1",
            GroundState::Flight,
            "zzaa",
            "EDDF",
            50.0,
            10.0,
        );
        assert_eq!(
            classify_list_bucket(&airborne_dep, airport),
            ListBucket::Departure
        );

        let airborne_arr = make_aircraft(
            "f2",
            "FLT2",
            GroundState::Flight,
            "EDDF",
            "ZZAA",
            50.0,
            10.0,
        );
        assert_eq!(
            classify_list_bucket(&airborne_arr, airport),
            ListBucket::Arrival
        );

        let airborne_local = make_aircraft(
            "f3",
            "FLT3",
            GroundState::Flight,
            "ZZAA",
            "ZZAA",
            50.0,
            10.0,
        );
        assert_eq!(
            classify_list_bucket(&airborne_local, airport),
            ListBucket::Both
        );

        let overflight = make_aircraft(
            "f4",
            "FLT4",
            GroundState::Flight,
            "EGLL",
            "EPWA",
            50.0,
            10.0,
        );
        assert_eq!(classify_list_bucket(&overflight, airport), ListBucket::None);
    }

    #[test]
    fn build_lists_applies_visibility_policy_and_airport_filter() {
        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];

        let dep_ground = make_aircraft(
            "ac_1",
            "DEP101",
            GroundState::TaxiOut,
            "ZZAA",
            "EGLL",
            50.0,
            10.0,
        );
        let arr_ground = make_aircraft(
            "ac_2",
            "ARR202",
            GroundState::Arrived,
            "EPWA",
            "ZZAA",
            50.0,
            10.0,
        );
        let dep_flight = make_aircraft(
            "ac_3",
            "FLT303",
            GroundState::Flight,
            "ZZAA",
            "EDDF",
            50.0,
            10.0,
        );
        let arr_flight = make_aircraft(
            "ac_4",
            "FLT404",
            GroundState::Flight,
            "EDDF",
            "ZZAA",
            50.0,
            10.0,
        );
        let aircraft = [dep_ground, arr_ground, dep_flight, arr_flight];

        // Ground student hides airborne Flight aircraft from both DEP and ARR lists.
        let ground_lists = build_lists(
            Some("ZZAA"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::surface(),
            ListFilter::All,
            ListFilter::All,
            None,
        );
        assert_eq!(ground_lists.total_departures, 1);
        assert_eq!(ground_lists.departures.len(), 1);
        assert_eq!(ground_lists.departures[0].callsign, "DEP101");
        assert_eq!(ground_lists.total_arrivals, 1);
        assert_eq!(ground_lists.arrivals.len(), 1);
        assert_eq!(ground_lists.arrivals[0].callsign, "ARR202");

        // Instructor and Tower see both ground and airborne traffic in their respective lists.
        for policy in [
            AircraftVisibilityPolicy::all(),
            AircraftVisibilityPolicy::tower(Some(airport.reference_lon_lat)),
        ] {
            let lists = build_lists(
                Some("ZZAA"),
                airport,
                &aircraft,
                policy,
                ListFilter::All,
                ListFilter::All,
                None,
            );
            assert_eq!(lists.total_departures, 2);
            assert_eq!(lists.departures.len(), 2);
            assert_eq!(lists.total_arrivals, 2);
            assert_eq!(lists.arrivals.len(), 2);
        }

        // Wrong airport produces empty lists.
        let mismatched = build_lists(
            Some("OTHER"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
            ListFilter::All,
            ListFilter::All,
            None,
        );
        assert!(mismatched.departures.is_empty());
        assert!(mismatched.arrivals.is_empty());
        assert_eq!(mismatched.total_departures, 0);
        assert_eq!(mismatched.total_arrivals, 0);
    }

    #[test]
    fn build_lists_applies_all_and_mine_filters_independently_while_preserving_totals() {
        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];

        let mut dep_assumed = make_aircraft(
            "ac_1",
            "DEP1",
            GroundState::Cleared,
            "ZZAA",
            "EGLL",
            50.0,
            10.0,
        );
        dep_assumed.student.label_control = LabelControlState::Assumed;
        dep_assumed.student.status = StudentStatus::Cleared;
        dep_assumed.student.assigned_runway = Some("36R".into());
        dep_assumed.student.assigned_sid = Some("BASO1R".into());
        dep_assumed.student.assigned_altitude_ft = Some(5_000);
        dep_assumed.student.assigned_squawk = Some("4123".into());

        let dep_free = make_aircraft("ac_2", "DEP2", GroundState::New, "ZZAA", "EDDF", 50.0, 10.0);

        let mut arr_transferred = make_aircraft(
            "ac_3",
            "ARR1",
            GroundState::TaxiIn,
            "EPWA",
            "ZZAA",
            50.0,
            10.0,
        );
        arr_transferred.student.label_control = LabelControlState::Transferred;

        let mut arr_assumed = make_aircraft(
            "ac_4",
            "ARR2",
            GroundState::Arrived,
            "EGLL",
            "ZZAA",
            50.0,
            10.0,
        );
        arr_assumed.student.label_control = LabelControlState::Assumed;

        let aircraft = [dep_assumed, dep_free, arr_transferred, arr_assumed];
        let selected = AircraftId::new("ac_1");

        let lists = build_lists(
            Some("ZZAA"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::surface(),
            ListFilter::Mine,
            ListFilter::All,
            Some(&selected),
        );

        assert_eq!(lists.total_departures, 2);
        assert_eq!(lists.departures.len(), 1);
        let dep = &lists.departures[0];
        assert_eq!(dep.callsign, "DEP1");
        assert!(dep.selected);
        assert_eq!(dep.sid_match, SidMatch::Valid);
        assert_eq!(dep.climb_label, "A50");
        assert_eq!(dep.assigned_squawk.as_deref(), Some("4123"));
        assert_eq!(flight_rule_code(dep.flight_rules), "I");

        assert_eq!(lists.total_arrivals, 2);
        assert_eq!(lists.arrivals.len(), 2);

        let arr_mine = build_lists(
            Some("ZZAA"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::surface(),
            ListFilter::All,
            ListFilter::Mine,
            None,
        );
        assert_eq!(arr_mine.total_arrivals, 2);
        assert_eq!(arr_mine.arrivals.len(), 1);
        assert_eq!(arr_mine.arrivals[0].callsign, "ARR2");
    }

    #[test]
    fn sid_status_detects_vfr_valid_mismatch_and_unverified_states() {
        let sector = test_sector_with_sids();
        let sids = &sector.airports[0].sids;

        let mut aircraft =
            make_aircraft("ac_1", "TST1", GroundState::New, "ZZAA", "EGLL", 50.0, 10.0);
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Unverified);

        aircraft.student.assigned_runway = Some("36R".into());
        aircraft.student.assigned_sid = Some("baso1r".into());
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Valid);

        // Switching runway to 18L makes 36R SID BASO1R a coral mismatch.
        aircraft.student.assigned_runway = Some("18L".into());
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Mismatch);

        // Runway with no published SIDs or empty sector .sid stays Unverified.
        aircraft.student.assigned_runway = Some("09".into());
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Unverified);
        aircraft.student.assigned_runway = Some("36R".into());
        assert_eq!(sid_status(&aircraft, &[]), SidMatch::Unverified);

        // VFR flights always report SidMatch::Vfr regardless of marks.
        aircraft.flight_plan.flight_rules = FlightRuleType::Vfr;
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Vfr);
        assert_eq!(flight_rule_code(FlightRuleType::Vfr), "V");
    }

    #[test]
    fn candidate_sids_filters_by_runways_and_prioritizes_first_route_exit_fix() {
        let sector = test_sector_with_sids();
        let sids = &sector.airports[0].sids;

        let single_rwy = candidate_sids(&["36R"], "KAFEL L984 SUI", sids);
        let names: Vec<_> = single_rwy.iter().map(|sid| sid.name.as_str()).collect();
        assert_eq!(names, vec!["KAFE1R", "BASO1R", "BASO1C"]);

        // Multi-runway active DEP union with DCT + speed/level modifier on first fix.
        let multi_rwy = candidate_sids(&["36R", "36L"], "DCT basor/N0450F360 L984", sids);
        let multi_names: Vec<_> = multi_rwy.iter().map(|sid| sid.name.as_str()).collect();
        assert_eq!(multi_names, vec!["BASO1R", "BASO1C", "BASO1S", "KAFE1R"]);

        // Empty runway filter falls back to all airport SIDs, still ranking exit-fix matches first.
        let empty_filter: [&str; 0] = [];
        let all_ranked = candidate_sids(&empty_filter, "KAFEL", sids);
        assert_eq!(all_ranked.len(), sids.len());
        assert_eq!(all_ranked[0].name, "KAFE1R");

        // No route match preserves file order deterministically.
        let custom_sids = vec![
            SidProcedure {
                runway: "08".into(),
                name: "ALPHA1A".into(),
                exit_fix: "ALPHA".into(),
            },
            SidProcedure {
                runway: "08".into(),
                name: "BRAVO1A".into(),
                exit_fix: "BRAVO".into(),
            },
        ];
        let unmatched = candidate_sids(&["08"], "DCT", &custom_sids);
        assert_eq!(unmatched[0].name, "ALPHA1A");
        assert_eq!(unmatched[1].name, "BRAVO1A");
    }

    #[test]
    fn format_climb_altitude_formats_altitudes_flight_levels_and_vfr_placeholders() {
        assert_eq!(
            format_climb_altitude(Some(5_000), FlightRuleType::Ifr),
            "A50"
        );
        assert_eq!(
            format_climb_altitude(Some(4_000), FlightRuleType::Ifr),
            "A40"
        );
        assert_eq!(format_climb_altitude(Some(900), FlightRuleType::Ifr), "A09");
        assert_eq!(
            format_climb_altitude(Some(10_000), FlightRuleType::Ifr),
            "FL100"
        );
        assert_eq!(
            format_climb_altitude(Some(36_000), FlightRuleType::Ifr),
            "FL360"
        );
        assert_eq!(
            format_climb_altitude(Some(5_000), FlightRuleType::Vfr),
            "---"
        );
        assert_eq!(format_climb_altitude(None, FlightRuleType::Ifr), "---");
        assert_eq!(format_climb_altitude(Some(0), FlightRuleType::Ifr), "---");
        assert_eq!(
            format_climb_altitude(Some(-500), FlightRuleType::Ifr),
            "---"
        );
    }

    #[test]
    fn normalizes_inline_cell_edits_and_rejects_invalid_values() {
        use super::{
            build_cell_option_changes, build_cell_text_changes, build_status_changes,
            parse_climb_altitude, parse_remarks, parse_squawk, EditableListCell,
        };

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
    fn traffic_lists_state_toggles_collapses_and_filters_independently() {
        use super::{TrafficListKind, TrafficListsState};

        let mut state = TrafficListsState::default();
        assert!(!state.departures.open && !state.arrivals.open);
        assert!(!state.toggle_collapsed(TrafficListKind::Departures));

        assert!(state.toggle_open(TrafficListKind::Departures));
        assert!(state.departures.open && !state.departures.collapsed);
        assert!(state.toggle_collapsed(TrafficListKind::Departures));
        assert!(state.departures.collapsed);

        // Closing and reopening expands the list cleanly.
        assert!(state.close(TrafficListKind::Departures));
        assert!(!state.departures.open);
        assert!(state.toggle_open(TrafficListKind::Departures));
        assert!(state.departures.open && !state.departures.collapsed);

        assert!(state.set_filter(TrafficListKind::Departures, ListFilter::Mine));
        assert!(!state.set_filter(TrafficListKind::Departures, ListFilter::Mine));
        assert_eq!(state.departures.filter, ListFilter::Mine);
        assert_eq!(state.arrivals.filter, ListFilter::All);
    }

    #[test]
    fn cell_editor_props_gates_on_assumed_and_uses_sid_candidates() {
        use super::{
            cell_editor_props, status_choices_for_bucket, status_choices_for_list,
            ActiveCellEditor, CellEditorBodyProps, EditableListCell, MarkEditorHost,
            TrafficListKind,
        };

        assert!(status_choices_for_list(TrafficListKind::Departures)
            .contains(&StudentStatus::DepReady));
        assert!(!status_choices_for_list(TrafficListKind::Departures)
            .contains(&StudentStatus::Parked));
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
        let mut aircraft =
            make_aircraft("ac_1", "DEP1", GroundState::Cleared, "ZZAA", "EGLL", 50.0, 10.0);
        let editor = ActiveCellEditor {
            host: MarkEditorHost::List(TrafficListKind::Departures),
            aircraft_id: aircraft.aircraft_id.clone(),
            cell: EditableListCell::Sid,
            error: None,
        };
        let candidates = candidate_sids(&["36R"], &aircraft.flight_plan.route, &airport.sids);

        // Unassumed aircraft cannot project an editor.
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

        // MapMenu-hosted editors do not project into the DEP/ARR list overlay.
        let map_editor = ActiveCellEditor {
            host: MarkEditorHost::MapMenu,
            ..editor
        };
        assert!(cell_editor_props(&map_editor, &aircraft, airport, None, &candidates).is_none());
    }

    #[test]
    fn mine_filter_includes_pending_transfers_and_projects_transfer_accents() {
        use crate::core::transfers::ControlVisualState;
        use atc_shared::{aircraft::PendingTransfer, ids::AtcCallsign};

        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];

        let mut inbound =
            make_aircraft("ac_in", "INB1", GroundState::Cleared, "ZZAA", "EGLL", 50.0, 10.0);
        inbound.student.pending_transfer = Some(PendingTransfer::Inbound {
            from_position: AtcCallsign::new("ZZAA_DEL"),
        });

        let mut outbound =
            make_aircraft("ac_out", "OUT1", GroundState::TaxiOut, "ZZAA", "EGLL", 50.0, 10.0);
        outbound.student.label_control = LabelControlState::Assumed;
        outbound.student.pending_transfer = Some(PendingTransfer::Outbound {
            to_position: AtcCallsign::new("ZZAA_TWR"),
        });

        let free = make_aircraft("ac_free", "FRE1", GroundState::New, "ZZAA", "EGLL", 50.0, 10.0);

        let lists = build_lists(
            Some("ZZAA"),
            airport,
            &[inbound, outbound, free],
            AircraftVisibilityPolicy::surface(),
            ListFilter::Mine,
            ListFilter::All,
            None,
        );
        assert_eq!(lists.total_departures, 3);
        let projected: Vec<_> = lists
            .departures
            .iter()
            .map(|row| (row.callsign.as_str(), row.control_state))
            .collect();
        assert_eq!(
            projected,
            vec![
                ("INB1", ControlVisualState::PendingInbound),
                ("OUT1", ControlVisualState::PendingOutbound),
            ]
        );
    }

    #[test]
    fn tower_lists_track_takeoff_landing_stop_and_go_and_go_around_without_mutating_marks() {
        use atc_shared::aircraft::{LandingOption, RunwayClearance};

        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];
        let tower = AircraftVisibilityPolicy::tower(Some(airport.reference_lon_lat));

        // 1. Takeoff: DepReady -> Flight climbing out stays in Departures with live altitude.
        let mut dep = make_aircraft("ac_dep", "DEP1", GroundState::DepReady, "ZZAA", "EGLL", 50.0, 10.0);
        dep.student.assigned_runway = Some("36R".into());
        dep.student.assigned_sid = Some("BASO1R".into());
        dep.student.status = StudentStatus::Takeoff;
        let before_liftoff = build_lists(Some("ZZAA"), airport, &[dep.clone()], tower, ListFilter::All, ListFilter::All, None);
        assert_eq!(before_liftoff.departures.len(), 1);
        assert_eq!(before_liftoff.departures[0].altitude_label, None);
        assert_eq!(before_liftoff.departures[0].status, StudentStatus::Takeoff);

        dep.physical.ground_state = GroundState::Flight;
        dep.physical.movement_mode = MovementMode::Airborne;
        dep.physical.altitude_ft = 1_450.0;
        dep.physical.vertical_speed_fpm = 2_200.0;
        dep.physical.runway_clearance = Some(RunwayClearance::Takeoff {
            runway: "36R".into(),
        });
        let after_liftoff = build_lists(Some("ZZAA"), airport, &[dep.clone()], tower, ListFilter::All, ListFilter::All, None);
        assert_eq!(after_liftoff.departures.len(), 1);
        assert_eq!(after_liftoff.arrivals.len(), 0);
        assert_eq!(after_liftoff.departures[0].altitude_label.as_deref(), Some("015+"));
        assert_eq!(after_liftoff.departures[0].assigned_runway.as_deref(), Some("36R"));
        assert_eq!(after_liftoff.departures[0].status, StudentStatus::Takeoff);

        // 2. Full-stop landing: Flight descending -> Arrived on ground stays in Arrivals, ALT clears to GND.
        let mut arr = make_aircraft("ac_arr", "ARR1", GroundState::Flight, "EGLL", "ZZAA", 50.0, 10.0);
        arr.physical.altitude_ft = 1_800.0;
        arr.physical.vertical_speed_fpm = -800.0;
        arr.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::FullStop,
        });
        arr.student.assigned_runway = Some("36R".into());
        arr.student.scratchpad = Some("S12".into());
        let on_final = build_lists(Some("ZZAA"), airport, &[arr.clone()], tower, ListFilter::All, ListFilter::All, None);
        assert_eq!(on_final.arrivals.len(), 1);
        assert_eq!(on_final.arrivals[0].altitude_label.as_deref(), Some("018-"));

        arr.physical.ground_state = GroundState::Arrived;
        arr.physical.movement_mode = MovementMode::Holding;
        arr.physical.altitude_ft = 0.0;
        arr.physical.vertical_speed_fpm = 0.0;
        arr.physical.runway_clearance = None;
        let landed = build_lists(Some("ZZAA"), airport, &[arr.clone()], tower, ListFilter::All, ListFilter::All, None);
        assert_eq!(landed.arrivals.len(), 1);
        assert_eq!(landed.arrivals[0].altitude_label, None);
        assert_eq!(landed.arrivals[0].assigned_runway.as_deref(), Some("36R"));
        assert_eq!(landed.arrivals[0].scratchpad.as_deref(), Some("S12"));

        // 3. Stop-and-go arrival: Flight(Landing) -> DepReady(StopAndGo) -> Flight(Takeoff) moves cleanly to Departures.
        let mut sng = make_aircraft("ac_sng", "SNG1", GroundState::DepReady, "EGLL", "ZZAA", 50.0, 10.0);
        sng.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::StopAndGo,
        });
        let stopped_sng = build_lists(Some("ZZAA"), airport, &[sng.clone()], tower, ListFilter::All, ListFilter::All, None);
        assert_eq!(stopped_sng.departures.len(), 1);
        assert_eq!(stopped_sng.departures[0].altitude_label, None);

        sng.physical.ground_state = GroundState::Flight;
        sng.physical.altitude_ft = 800.0;
        sng.physical.vertical_speed_fpm = 700.0;
        sng.physical.runway_clearance = Some(RunwayClearance::Takeoff {
            runway: "36R".into(),
        });
        let climbing_sng = build_lists(Some("ZZAA"), airport, &[sng], tower, ListFilter::All, ListFilter::All, None);
        assert_eq!(climbing_sng.departures.len(), 1);
        assert_eq!(climbing_sng.arrivals.len(), 0);
        assert_eq!(climbing_sng.departures[0].altitude_label.as_deref(), Some("008+"));

        // 4. Go-around: Flight descending -> Flight climbing stays in Arrivals with rising trend.
        let mut ga = make_aircraft("ac_ga", "GA01", GroundState::Flight, "EGLL", "ZZAA", 50.0, 10.0);
        ga.physical.altitude_ft = 900.0;
        ga.physical.vertical_speed_fpm = 1_500.0;
        ga.physical.runway_clearance = None;
        let ga_lists = build_lists(Some("ZZAA"), airport, &[ga], tower, ListFilter::All, ListFilter::All, None);
        assert_eq!(ga_lists.arrivals.len(), 1);
        assert_eq!(ga_lists.arrivals[0].altitude_label.as_deref(), Some("009+"));
    }
}
