use atc_shared::{
    aircraft::{
        AircraftState, FlightRuleType, LabelControlState, RunwayClearance, StudentStatus,
        WakeTurbulenceCategory,
    },
    ground::GroundState,
    ids::AircraftId,
    session::DEFAULT_TRANSITION_ALTITUDE_FT,
};
use gpui::{px, Pixels, SharedString};

use crate::sector::{self, Airport, SidProcedure};

use super::{
    instructor::transfer::{control_visual_state, ControlVisualState},
    map::traffic::format_label_altitude,
    student::marks::{CellEditorProps, EditableListCell},
    visibility::AircraftVisibilityPolicy,
};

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
    pub climb_label: Option<String>,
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
/// (`5000` -> `Some("A50")`, `10000` -> `Some("FL100")`, VFR or unset -> `None`).
#[must_use]
pub fn format_climb_altitude(
    altitude_ft: Option<i32>,
    flight_rules: FlightRuleType,
) -> Option<String> {
    if flight_rules == FlightRuleType::Vfr {
        return None;
    }
    let alt = altitude_ft.filter(|&alt| alt > 0)?;
    Some(if alt >= 10_000 {
        format!("FL{}", alt / 100)
    } else if alt >= 100 {
        format!("A{:02}", alt / 100)
    } else {
        format!("{alt}ft")
    })
}

/// Borrowed query context for building Departure and Arrival traffic lists.
#[derive(Debug, Clone, Copy)]
pub struct ListQuery<'a> {
    pub required_airport: Option<&'a str>,
    pub viewed_airport: &'a Airport,
    pub aircraft: &'a [AircraftState],
    pub visibility: AircraftVisibilityPolicy,
    pub dep_filter: ListFilter,
    pub arr_filter: ListFilter,
    pub selected_aircraft: Option<&'a AircraftId>,
    pub transition_altitude_ft: i32,
    pub include_departures: bool,
    pub include_arrivals: bool,
}

impl<'a> ListQuery<'a> {
    #[must_use]
    pub const fn new(
        viewed_airport: &'a Airport,
        aircraft: &'a [AircraftState],
        visibility: AircraftVisibilityPolicy,
    ) -> Self {
        Self {
            required_airport: None,
            viewed_airport,
            aircraft,
            visibility,
            dep_filter: ListFilter::All,
            arr_filter: ListFilter::All,
            selected_aircraft: None,
            transition_altitude_ft: DEFAULT_TRANSITION_ALTITUDE_FT,
            include_departures: true,
            include_arrivals: true,
        }
    }
}

/// Builds Departure and Arrival list projections applying airport matching,
/// [`AircraftVisibilityPolicy`], `GroundState` bucketing, and `ALL`/`MINE` filtering.
#[must_use]
pub fn build_lists(query: &ListQuery<'_>) -> TrafficListsProjection {
    if !query
        .required_airport
        .is_none_or(|icao| sector::matches_icao(query.viewed_airport, icao))
    {
        return TrafficListsProjection::default();
    }

    let mut projection = TrafficListsProjection::default();
    for entry in query.aircraft {
        if !query.visibility.is_visible(entry) {
            continue;
        }
        let bucket = classify_list_bucket(entry, query.viewed_airport);
        let in_dep = matches!(bucket, ListBucket::Departure | ListBucket::Both);
        let in_arr = matches!(bucket, ListBucket::Arrival | ListBucket::Both);
        if in_dep {
            projection.total_departures += 1;
        }
        if in_arr {
            projection.total_arrivals += 1;
        }

        let build_dep = in_dep && query.include_departures && matches_filter(entry, query.dep_filter);
        let build_arr = in_arr && query.include_arrivals && matches_filter(entry, query.arr_filter);
        if !build_dep && !build_arr {
            continue;
        }

        let selected = query
            .selected_aircraft
            .is_some_and(|id| id == &entry.aircraft_id);
        let mut altitude_label = (entry.physical.ground_state == GroundState::Flight).then(|| {
            format_label_altitude(
                entry.physical.altitude_ft,
                entry.physical.vertical_speed_fpm,
                query.transition_altitude_ft,
            )
        });

        if build_dep {
            let dep_altitude = if build_arr {
                altitude_label.clone()
            } else {
                altitude_label.take()
            };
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
                altitude_label: dep_altitude,
                wake: entry.wake_turbulence,
                flight_rules: entry.flight_plan.flight_rules,
                sid_match: sid_status(entry, &query.viewed_airport.sids),
                status: entry.student.status,
                control_state: control_visual_state(&entry.student),
                selected,
            });
        }

        if build_arr {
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

pub(crate) const CELL_EDITOR_WIDTH_PX: u16 = 190;
const ROW_HORIZONTAL_PADDING_PX: u16 = 6;
const ROW_ACCENT_BAR_PX: u16 = 5;
const ROW_CELL_GAP_PX: u16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListColumnId {
    Callsign,
    Atyp,
    Wake,
    FlightRules,
    Ades,
    Runway,
    Sid,
    Climb,
    Squawk,
    Status,
    Remarks,
    Altitude,
}

impl ListColumnId {
    #[must_use]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Callsign => "CALLSIGN",
            Self::Atyp => "ATYP",
            Self::Wake => "W",
            Self::FlightRules => "FR",
            Self::Ades => "ADES",
            Self::Runway => "RWY",
            Self::Sid => "SID",
            Self::Climb => "CLMB",
            Self::Squawk => "aSSR",
            Self::Status => "STS",
            Self::Remarks => "RMK",
            Self::Altitude => "ALT",
        }
    }

    #[must_use]
    pub(crate) const fn width_px(self) -> u16 {
        match self {
            Self::Callsign | Self::Remarks => 64,
            Self::Atyp | Self::Squawk | Self::Status => 36,
            Self::Wake | Self::FlightRules => 14,
            Self::Ades | Self::Climb | Self::Altitude => 38,
            Self::Runway => 32,
            Self::Sid => 58,
        }
    }

    #[must_use]
    pub(crate) fn width(self) -> Pixels {
        px(f32::from(self.width_px()))
    }

    #[must_use]
    pub(crate) const fn editable(self) -> Option<EditableListCell> {
        match self {
            Self::Runway => Some(EditableListCell::Runway),
            Self::Sid => Some(EditableListCell::Sid),
            Self::Climb => Some(EditableListCell::Climb),
            Self::Squawk => Some(EditableListCell::Squawk),
            Self::Status => Some(EditableListCell::Status),
            Self::Remarks => Some(EditableListCell::Remarks),
            Self::Callsign
            | Self::Atyp
            | Self::Wake
            | Self::FlightRules
            | Self::Ades
            | Self::Altitude => None,
        }
    }

    #[must_use]
    pub(crate) const fn id_prefix(self, kind: TrafficListKind) -> &'static str {
        match (kind, self) {
            (TrafficListKind::Departures, Self::Callsign) => "dep-callsign",
            (TrafficListKind::Departures, Self::Atyp) => "dep-atyp",
            (TrafficListKind::Departures, Self::Wake) => "dep-wake",
            (TrafficListKind::Departures, Self::FlightRules) => "dep-fr",
            (TrafficListKind::Departures, Self::Ades) => "dep-ades",
            (TrafficListKind::Departures, Self::Runway) => "dep-rwy",
            (TrafficListKind::Departures, Self::Sid) => "dep-sid",
            (TrafficListKind::Departures, Self::Climb) => "dep-clmb",
            (TrafficListKind::Departures, Self::Squawk) => "dep-assr",
            (TrafficListKind::Departures, Self::Status) => "dep-sts",
            (TrafficListKind::Departures, Self::Remarks) => "dep-rmk",
            (TrafficListKind::Departures, Self::Altitude) => "dep-alt",
            (TrafficListKind::Arrivals, Self::Callsign) => "arr-callsign",
            (TrafficListKind::Arrivals, Self::Atyp) => "arr-atyp",
            (TrafficListKind::Arrivals, Self::Wake) => "arr-wake",
            (TrafficListKind::Arrivals, Self::FlightRules) => "arr-fr",
            (TrafficListKind::Arrivals, Self::Ades) => "arr-ades",
            (TrafficListKind::Arrivals, Self::Runway) => "arr-rwy",
            (TrafficListKind::Arrivals, Self::Sid) => "arr-sid",
            (TrafficListKind::Arrivals, Self::Climb) => "arr-clmb",
            (TrafficListKind::Arrivals, Self::Squawk) => "arr-assr",
            (TrafficListKind::Arrivals, Self::Status) => "arr-sts",
            (TrafficListKind::Arrivals, Self::Remarks) => "arr-rmk",
            (TrafficListKind::Arrivals, Self::Altitude) => "arr-alt",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListCellTone {
    ControlAccent,
    Primary,
    Muted,
    Selected,
    Cyan,
    Amber,
    Coral,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListCell {
    pub column: ListColumnId,
    pub text: SharedString,
    pub tone: ListCellTone,
    pub bold: bool,
    pub edit: Option<EditableListCell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrafficListRow {
    pub aircraft_id: AircraftId,
    pub control_state: ControlVisualState,
    pub selected: bool,
    pub cells: Vec<ListCell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveListCellEditor {
    pub editor: CellEditorProps,
    pub left_offset_px: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListToggleButtonProps {
    pub kind: TrafficListKind,
    pub label: SharedString,
    pub open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrafficListPanelProps {
    pub kind: TrafficListKind,
    pub title: SharedString,
    pub collapsed: bool,
    pub filter: ListFilter,
    pub columns: Vec<ListColumnId>,
    pub rows: Vec<TrafficListRow>,
    pub empty_label: &'static str,
    pub max_rows_height_px: u16,
    pub edit_hint: Option<SharedString>,
    pub active_editor: Option<ActiveListCellEditor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrafficListsOverlayProps {
    pub read_only: bool,
    pub departures: Option<TrafficListPanelProps>,
    pub arrivals: Option<TrafficListPanelProps>,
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

fn departure_columns(show_altitude: bool) -> Vec<ListColumnId> {
    let mut columns = Vec::with_capacity(if show_altitude { 12 } else { 11 });
    columns.extend([
        ListColumnId::Callsign,
        ListColumnId::Atyp,
        ListColumnId::Wake,
        ListColumnId::FlightRules,
        ListColumnId::Ades,
        ListColumnId::Runway,
        ListColumnId::Sid,
        ListColumnId::Climb,
        ListColumnId::Squawk,
        ListColumnId::Status,
        ListColumnId::Remarks,
    ]);
    if show_altitude {
        columns.push(ListColumnId::Altitude);
    }
    columns
}

fn arrival_columns(show_altitude: bool) -> Vec<ListColumnId> {
    let mut columns = Vec::with_capacity(if show_altitude { 9 } else { 8 });
    columns.extend([
        ListColumnId::Callsign,
        ListColumnId::Atyp,
        ListColumnId::Wake,
        ListColumnId::FlightRules,
        ListColumnId::Runway,
        ListColumnId::Squawk,
        ListColumnId::Status,
        ListColumnId::Remarks,
    ]);
    if show_altitude {
        columns.push(ListColumnId::Altitude);
    }
    columns
}

fn editor_left_offset_px(columns: &[ListColumnId], target: EditableListCell) -> u16 {
    let leading = ROW_HORIZONTAL_PADDING_PX + ROW_ACCENT_BAR_PX + ROW_CELL_GAP_PX;
    let mut target_offset = leading;
    let mut total_width = leading;
    let mut found = false;
    for (idx, column) in columns.iter().enumerate() {
        if !found && column.editable() == Some(target) {
            target_offset = total_width;
            found = true;
        }
        total_width = total_width.saturating_add(column.width_px());
        if idx + 1 < columns.len() {
            total_width = total_width.saturating_add(ROW_CELL_GAP_PX);
        }
    }
    total_width = total_width.saturating_add(ROW_HORIZONTAL_PADDING_PX);
    let max_offset = total_width.saturating_sub(CELL_EDITOR_WIDTH_PX);
    target_offset.min(max_offset)
}

const fn wake_tone(wake: WakeTurbulenceCategory) -> ListCellTone {
    match wake {
        WakeTurbulenceCategory::Medium => ListCellTone::Primary,
        WakeTurbulenceCategory::Light
        | WakeTurbulenceCategory::Heavy
        | WakeTurbulenceCategory::Super => ListCellTone::Amber,
    }
}

const fn flight_rule_tone(rules: FlightRuleType) -> ListCellTone {
    match rules {
        FlightRuleType::Ifr => ListCellTone::Muted,
        FlightRuleType::Vfr => ListCellTone::Cyan,
    }
}

fn optional_cell(
    column: ListColumnId,
    value: Option<String>,
    placeholder: &'static str,
    present_tone: ListCellTone,
    edit: Option<EditableListCell>,
) -> ListCell {
    let (text, tone) = match value {
        Some(text) => (SharedString::from(text), present_tone),
        None => (SharedString::new_static(placeholder), ListCellTone::Muted),
    };
    ListCell {
        column,
        text,
        tone,
        bold: true,
        edit,
    }
}

fn status_cell(status: StudentStatus, edit: Option<EditableListCell>) -> ListCell {
    let label = status.short_label();
    ListCell {
        column: ListColumnId::Status,
        text: SharedString::new_static(label.unwrap_or("---")),
        tone: if label.is_some() {
            ListCellTone::Selected
        } else {
            ListCellTone::Muted
        },
        bold: true,
        edit,
    }
}

fn altitude_cell(altitude_label: Option<String>) -> ListCell {
    let (text, tone) = match altitude_label {
        Some(alt) => (SharedString::from(alt), ListCellTone::Cyan),
        None => (SharedString::new_static("GND"), ListCellTone::Muted),
    };
    ListCell {
        column: ListColumnId::Altitude,
        text,
        tone,
        bold: false,
        edit: None,
    }
}

fn project_departure_row(
    row: DepartureRow,
    read_only: bool,
    show_altitude: bool,
) -> TrafficListRow {
    let is_vfr = row.flight_rules == FlightRuleType::Vfr;
    let edit_if = |cond: bool, cell: EditableListCell| cond.then_some(cell);
    let (sid_text, sid_tone) = match row.sid_match {
        SidMatch::Vfr => (SharedString::new_static("VFR"), ListCellTone::Muted),
        SidMatch::Mismatch => (
            match row.assigned_sid {
                Some(sid) => SharedString::from(sid),
                None => SharedString::new_static("---"),
            },
            ListCellTone::Coral,
        ),
        SidMatch::Valid | SidMatch::Unverified => match row.assigned_sid {
            Some(sid) => (SharedString::from(sid), ListCellTone::Selected),
            None => (SharedString::new_static("---"), ListCellTone::Muted),
        },
    };

    let mut cells = Vec::with_capacity(if show_altitude { 12 } else { 11 });
    cells.push(ListCell {
        column: ListColumnId::Callsign,
        text: row.callsign.into(),
        tone: ListCellTone::ControlAccent,
        bold: true,
        edit: None,
    });
    cells.push(ListCell {
        column: ListColumnId::Atyp,
        text: row.aircraft_type.into(),
        tone: ListCellTone::Primary,
        bold: false,
        edit: None,
    });
    cells.push(ListCell {
        column: ListColumnId::Wake,
        text: SharedString::new_static(row.wake.as_code()),
        tone: wake_tone(row.wake),
        bold: true,
        edit: None,
    });
    cells.push(ListCell {
        column: ListColumnId::FlightRules,
        text: SharedString::new_static(flight_rule_code(row.flight_rules)),
        tone: flight_rule_tone(row.flight_rules),
        bold: true,
        edit: None,
    });
    cells.push(ListCell {
        column: ListColumnId::Ades,
        text: row.ades.into(),
        tone: ListCellTone::Primary,
        bold: false,
        edit: None,
    });
    cells.push(optional_cell(
        ListColumnId::Runway,
        row.assigned_runway,
        "---",
        ListCellTone::Selected,
        edit_if(!read_only, EditableListCell::Runway),
    ));
    cells.push(ListCell {
        column: ListColumnId::Sid,
        text: sid_text,
        tone: sid_tone,
        bold: true,
        edit: edit_if(!read_only && !is_vfr, EditableListCell::Sid),
    });
    cells.push(optional_cell(
        ListColumnId::Climb,
        row.climb_label,
        "---",
        ListCellTone::Cyan,
        edit_if(!read_only && !is_vfr, EditableListCell::Climb),
    ));
    cells.push(optional_cell(
        ListColumnId::Squawk,
        row.assigned_squawk,
        "----",
        ListCellTone::Amber,
        edit_if(!read_only, EditableListCell::Squawk),
    ));
    cells.push(status_cell(
        row.status,
        edit_if(!read_only, EditableListCell::Status),
    ));
    cells.push(optional_cell(
        ListColumnId::Remarks,
        row.scratchpad,
        "---",
        ListCellTone::Primary,
        edit_if(!read_only, EditableListCell::Remarks),
    ));
    if show_altitude {
        cells.push(altitude_cell(row.altitude_label));
    }

    TrafficListRow {
        aircraft_id: row.aircraft_id,
        control_state: row.control_state,
        selected: row.selected,
        cells,
    }
}

fn project_arrival_row(row: ArrivalRow, read_only: bool, show_altitude: bool) -> TrafficListRow {
    let edit_if = |cell: EditableListCell| (!read_only).then_some(cell);
    let mut cells = Vec::with_capacity(if show_altitude { 9 } else { 8 });
    cells.push(ListCell {
        column: ListColumnId::Callsign,
        text: row.callsign.into(),
        tone: ListCellTone::ControlAccent,
        bold: true,
        edit: None,
    });
    cells.push(ListCell {
        column: ListColumnId::Atyp,
        text: row.aircraft_type.into(),
        tone: ListCellTone::Primary,
        bold: false,
        edit: None,
    });
    cells.push(ListCell {
        column: ListColumnId::Wake,
        text: SharedString::new_static(row.wake.as_code()),
        tone: wake_tone(row.wake),
        bold: true,
        edit: None,
    });
    cells.push(ListCell {
        column: ListColumnId::FlightRules,
        text: SharedString::new_static(flight_rule_code(row.flight_rules)),
        tone: flight_rule_tone(row.flight_rules),
        bold: true,
        edit: None,
    });
    cells.push(optional_cell(
        ListColumnId::Runway,
        row.assigned_runway,
        "---",
        ListCellTone::Selected,
        edit_if(EditableListCell::Runway),
    ));
    cells.push(optional_cell(
        ListColumnId::Squawk,
        row.assigned_squawk,
        "----",
        ListCellTone::Amber,
        edit_if(EditableListCell::Squawk),
    ));
    cells.push(status_cell(row.status, edit_if(EditableListCell::Status)));
    cells.push(optional_cell(
        ListColumnId::Remarks,
        row.scratchpad,
        "---",
        ListCellTone::Primary,
        edit_if(EditableListCell::Remarks),
    ));
    if show_altitude {
        cells.push(altitude_cell(row.altitude_label));
    }

    TrafficListRow {
        aircraft_id: row.aircraft_id,
        control_state: row.control_state,
        selected: row.selected,
        cells,
    }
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
    mut active_editor: Option<CellEditorProps>,
) -> Option<TrafficListsOverlayProps> {
    if !lists_state.departures.open && !lists_state.arrivals.open {
        return None;
    }

    let hint = (!read_only).then_some(edit_hint).flatten();

    let departures = lists_state.departures.open.then(|| {
        let columns = departure_columns(show_altitude);
        let editor = (!lists_state.departures.collapsed)
            .then(|| {
                active_editor
                    .take_if(|editor| editor.list == TrafficListKind::Departures)
                    .map(|editor| ActiveListCellEditor {
                        left_offset_px: editor_left_offset_px(&columns, editor.cell),
                        editor,
                    })
            })
            .flatten();
        let rows = if lists_state.departures.collapsed {
            Vec::new()
        } else {
            projection
                .departures
                .into_iter()
                .map(|row| project_departure_row(row, read_only, show_altitude))
                .collect()
        };
        TrafficListPanelProps {
            kind: TrafficListKind::Departures,
            title: format!("DEPARTURES · {airport_icao} ({})", projection.total_departures).into(),
            collapsed: lists_state.departures.collapsed,
            filter: lists_state.departures.filter,
            columns,
            rows,
            empty_label: "No departures",
            max_rows_height_px: 240,
            edit_hint: hint
                .as_ref()
                .filter(|(kind, _)| *kind == TrafficListKind::Departures)
                .map(|(_, text)| text.clone()),
            active_editor: editor,
        }
    });

    let arrivals = lists_state.arrivals.open.then(|| {
        let columns = arrival_columns(show_altitude);
        let editor = (!lists_state.arrivals.collapsed)
            .then(|| {
                active_editor
                    .take_if(|editor| editor.list == TrafficListKind::Arrivals)
                    .map(|editor| ActiveListCellEditor {
                        left_offset_px: editor_left_offset_px(&columns, editor.cell),
                        editor,
                    })
            })
            .flatten();
        let rows = if lists_state.arrivals.collapsed {
            Vec::new()
        } else {
            projection
                .arrivals
                .into_iter()
                .map(|row| project_arrival_row(row, read_only, show_altitude))
                .collect()
        };
        TrafficListPanelProps {
            kind: TrafficListKind::Arrivals,
            title: format!("ARRIVALS · {airport_icao} ({})", projection.total_arrivals).into(),
            collapsed: lists_state.arrivals.collapsed,
            filter: lists_state.arrivals.filter,
            columns,
            rows,
            empty_label: "No arrivals",
            max_rows_height_px: 180,
            edit_hint: hint
                .as_ref()
                .filter(|(kind, _)| *kind == TrafficListKind::Arrivals)
                .map(|(_, text)| text.clone()),
            active_editor: editor,
        }
    });

    Some(TrafficListsOverlayProps {
        read_only,
        departures,
        arrivals,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
            MovementMode, PhysicalAircraftState, StudentAircraftState, StudentStatus,
            WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
    };

    use super::{
        build_lists, candidate_sids, classify_list_bucket, flight_rule_code, format_climb_altitude,
        sid_status, ListBucket, ListFilter, ListQuery, SidMatch,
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
                altitude_ft: if ground_state == GroundState::Flight {
                    2_500.0
                } else {
                    400.0
                },
                ground_state,
                ..PhysicalAircraftState::parked_at(lat_deg, lon_deg, 0.0)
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
        let ground_lists = build_lists(&ListQuery {
            required_airport: Some("ZZAA"),
            ..ListQuery::new(airport, &aircraft, AircraftVisibilityPolicy::surface())
        });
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
            let lists = build_lists(&ListQuery {
                required_airport: Some("ZZAA"),
                ..ListQuery::new(airport, &aircraft, policy)
            });
            assert_eq!(lists.total_departures, 2);
            assert_eq!(lists.departures.len(), 2);
            assert_eq!(lists.total_arrivals, 2);
            assert_eq!(lists.arrivals.len(), 2);
        }

        // Wrong airport produces empty lists.
        let mismatched = build_lists(&ListQuery {
            required_airport: Some("OTHER"),
            ..ListQuery::new(airport, &aircraft, AircraftVisibilityPolicy::all())
        });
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

        let lists = build_lists(&ListQuery {
            required_airport: Some("ZZAA"),
            dep_filter: ListFilter::Mine,
            selected_aircraft: Some(&selected),
            ..ListQuery::new(airport, &aircraft, AircraftVisibilityPolicy::surface())
        });

        assert_eq!(lists.total_departures, 2);
        assert_eq!(lists.departures.len(), 1);
        let dep = &lists.departures[0];
        assert_eq!(dep.callsign, "DEP1");
        assert!(dep.selected);
        assert_eq!(dep.sid_match, SidMatch::Valid);
        assert_eq!(dep.climb_label.as_deref(), Some("A50"));
        assert_eq!(dep.assigned_squawk.as_deref(), Some("4123"));
        assert_eq!(flight_rule_code(dep.flight_rules), "I");

        assert_eq!(lists.total_arrivals, 2);
        assert_eq!(lists.arrivals.len(), 2);

        let arr_mine = build_lists(&ListQuery {
            required_airport: Some("ZZAA"),
            arr_filter: ListFilter::Mine,
            ..ListQuery::new(airport, &aircraft, AircraftVisibilityPolicy::surface())
        });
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
            format_climb_altitude(Some(5_000), FlightRuleType::Ifr).as_deref(),
            Some("A50")
        );
        assert_eq!(
            format_climb_altitude(Some(4_000), FlightRuleType::Ifr).as_deref(),
            Some("A40")
        );
        assert_eq!(
            format_climb_altitude(Some(900), FlightRuleType::Ifr).as_deref(),
            Some("A09")
        );
        assert_eq!(
            format_climb_altitude(Some(10_000), FlightRuleType::Ifr).as_deref(),
            Some("FL100")
        );
        assert_eq!(
            format_climb_altitude(Some(36_000), FlightRuleType::Ifr).as_deref(),
            Some("FL360")
        );
        assert_eq!(
            format_climb_altitude(Some(5_000), FlightRuleType::Vfr),
            None
        );
        assert_eq!(format_climb_altitude(None, FlightRuleType::Ifr), None);
        assert_eq!(format_climb_altitude(Some(0), FlightRuleType::Ifr), None);
        assert_eq!(format_climb_altitude(Some(-500), FlightRuleType::Ifr), None);
    }

    #[test]
    fn mine_filter_includes_pending_transfers_and_projects_transfer_accents() {
        use crate::core::instructor::transfer::ControlVisualState;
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

        let lists = build_lists(&ListQuery {
            required_airport: Some("ZZAA"),
            dep_filter: ListFilter::Mine,
            ..ListQuery::new(
                airport,
                &[inbound, outbound, free],
                AircraftVisibilityPolicy::surface(),
            )
        });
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
        let query_one = |ac: &[AircraftState]| {
            build_lists(&ListQuery {
                required_airport: Some("ZZAA"),
                ..ListQuery::new(airport, ac, tower)
            })
        };

        let mut dep = make_aircraft("ac_dep", "DEP1", GroundState::DepReady, "ZZAA", "EGLL", 50.0, 10.0);
        dep.student.assigned_runway = Some("36R".into());
        dep.student.assigned_sid = Some("BASO1R".into());
        dep.student.status = StudentStatus::Takeoff;
        let before_liftoff = query_one(&[dep.clone()]);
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
        let after_liftoff = query_one(&[dep.clone()]);
        assert_eq!(after_liftoff.departures.len(), 1);
        assert_eq!(after_liftoff.arrivals.len(), 0);
        assert_eq!(after_liftoff.departures[0].altitude_label.as_deref(), Some("015+"));
        assert_eq!(after_liftoff.departures[0].assigned_runway.as_deref(), Some("36R"));
        assert_eq!(after_liftoff.departures[0].status, StudentStatus::Takeoff);

        let mut arr = make_aircraft("ac_arr", "ARR1", GroundState::Flight, "EGLL", "ZZAA", 50.0, 10.0);
        arr.physical.altitude_ft = 1_800.0;
        arr.physical.vertical_speed_fpm = -800.0;
        arr.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::FullStop,
        });
        arr.student.assigned_runway = Some("36R".into());
        arr.student.scratchpad = Some("S12".into());
        let on_final = query_one(&[arr.clone()]);
        assert_eq!(on_final.arrivals.len(), 1);
        assert_eq!(on_final.arrivals[0].altitude_label.as_deref(), Some("018-"));

        arr.physical.ground_state = GroundState::Arrived;
        arr.physical.movement_mode = MovementMode::Holding;
        arr.physical.altitude_ft = 0.0;
        arr.physical.vertical_speed_fpm = 0.0;
        arr.physical.runway_clearance = None;
        let landed = query_one(&[arr.clone()]);
        assert_eq!(landed.arrivals.len(), 1);
        assert_eq!(landed.arrivals[0].altitude_label, None);
        assert_eq!(landed.arrivals[0].assigned_runway.as_deref(), Some("36R"));
        assert_eq!(landed.arrivals[0].scratchpad.as_deref(), Some("S12"));

        let mut sng = make_aircraft("ac_sng", "SNG1", GroundState::DepReady, "EGLL", "ZZAA", 50.0, 10.0);
        sng.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::StopAndGo,
        });
        let stopped_sng = query_one(&[sng.clone()]);
        assert_eq!(stopped_sng.departures.len(), 1);
        assert_eq!(stopped_sng.departures[0].altitude_label, None);

        sng.physical.ground_state = GroundState::Flight;
        sng.physical.altitude_ft = 800.0;
        sng.physical.vertical_speed_fpm = 700.0;
        sng.physical.runway_clearance = Some(RunwayClearance::Takeoff {
            runway: "36R".into(),
        });
        let climbing_sng = query_one(&[sng]);
        assert_eq!(climbing_sng.departures.len(), 1);
        assert_eq!(climbing_sng.arrivals.len(), 0);
        assert_eq!(climbing_sng.departures[0].altitude_label.as_deref(), Some("008+"));

        let mut ga = make_aircraft("ac_ga", "GA01", GroundState::Flight, "EGLL", "ZZAA", 50.0, 10.0);
        ga.physical.altitude_ft = 900.0;
        ga.physical.vertical_speed_fpm = 1_500.0;
        ga.physical.runway_clearance = None;
        let ga_lists = query_one(&[ga]);
        assert_eq!(ga_lists.arrivals.len(), 1);
        assert_eq!(ga_lists.arrivals[0].altitude_label.as_deref(), Some("009+"));
    }

    #[test]
    fn build_lists_skips_rows_for_closed_lists_while_preserving_counts() {
        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];
        let aircraft = [
            make_aircraft("ac_1", "DEP1", GroundState::TaxiOut, "ZZAA", "EGLL", 50.0, 10.0),
            make_aircraft("ac_2", "ARR1", GroundState::Arrived, "EGLL", "ZZAA", 50.0, 10.0),
        ];

        let closed = build_lists(&ListQuery {
            required_airport: Some("ZZAA"),
            include_departures: false,
            include_arrivals: false,
            ..ListQuery::new(airport, &aircraft, AircraftVisibilityPolicy::surface())
        });
        assert_eq!(closed.total_departures, 1);
        assert_eq!(closed.total_arrivals, 1);
        assert!(closed.departures.is_empty());
        assert!(closed.arrivals.is_empty());

        let dep_only = build_lists(&ListQuery {
            required_airport: Some("ZZAA"),
            include_departures: true,
            include_arrivals: false,
            ..ListQuery::new(airport, &aircraft, AircraftVisibilityPolicy::surface())
        });
        assert_eq!(dep_only.total_departures, 1);
        assert_eq!(dep_only.total_arrivals, 1);
        assert_eq!(dep_only.departures.len(), 1);
        assert!(dep_only.arrivals.is_empty());
    }

    #[test]
    fn overlay_props_project_vfr_editability_placeholders_and_editor_offsets() {
        use super::{
            traffic_lists_overlay_props, EditableListCell, ListCellTone, ListColumnId,
            ListPanelState, TrafficListKind, TrafficListsState,
        };
        use crate::core::student::marks::{CellEditorBodyProps, CellEditorProps};

        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];

        let mut vfr = make_aircraft("ac_vfr", "VFR1", GroundState::New, "ZZAA", "EDDF", 50.0, 10.0);
        vfr.flight_plan.flight_rules = FlightRuleType::Vfr;

        let mut ifr = make_aircraft("ac_ifr", "IFR1", GroundState::Cleared, "ZZAA", "EGLL", 50.0, 10.0);
        ifr.student.assigned_runway = Some("18L".into());
        ifr.student.assigned_sid = Some("BASO1R".into());

        let projection = build_lists(&ListQuery {
            required_airport: Some("ZZAA"),
            ..ListQuery::new(airport, &[vfr, ifr], AircraftVisibilityPolicy::surface())
        });
        let lists_state = TrafficListsState {
            departures: ListPanelState {
                open: true,
                collapsed: false,
                filter: ListFilter::All,
            },
            arrivals: ListPanelState::default(),
        };
        let editor = CellEditorProps {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_ifr"),
            cell: EditableListCell::Sid,
            callsign: "IFR1".into(),
            title: "SID",
            body: CellEditorBodyProps::Options {
                options: Vec::new(),
                empty_notice: None,
            },
        };

        let overlay = traffic_lists_overlay_props(
            "ZZAA",
            &lists_state,
            projection,
            false,
            true,
            None,
            Some(editor),
        )
        .unwrap();
        let dep = overlay.departures.unwrap();
        assert_eq!(dep.columns.last().copied(), Some(ListColumnId::Altitude));
        assert!(dep.active_editor.unwrap().left_offset_px > 0);

        let vfr_row = &dep.rows[0];
        let vfr_sid = vfr_row
            .cells
            .iter()
            .find(|c| c.column == ListColumnId::Sid)
            .unwrap();
        let vfr_clmb = vfr_row
            .cells
            .iter()
            .find(|c| c.column == ListColumnId::Climb)
            .unwrap();
        let vfr_alt = vfr_row
            .cells
            .iter()
            .find(|c| c.column == ListColumnId::Altitude)
            .unwrap();
        assert_eq!(vfr_sid.text.as_ref(), "VFR");
        assert_eq!(vfr_sid.edit, None);
        assert_eq!(vfr_clmb.edit, None);
        assert_eq!(vfr_alt.text.as_ref(), "GND");

        let ifr_row = &dep.rows[1];
        let ifr_sid = ifr_row
            .cells
            .iter()
            .find(|c| c.column == ListColumnId::Sid)
            .unwrap();
        assert_eq!(ifr_sid.tone, ListCellTone::Coral);
        assert_eq!(ifr_sid.edit, Some(EditableListCell::Sid));
    }
}
