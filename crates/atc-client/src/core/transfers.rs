use std::{borrow::Cow, fmt::Write as _};

use atc_shared::{
    aircraft::{AircraftState, LabelControlState, PendingTransfer, StudentAircraftState},
    ids::{AircraftId, AtcCallsign},
    protocol::TrainerCommand,
    role::StudentPositionType,
    session::{fallback_atc_positions, AtcPosition},
};
use gpui::{px, Pixels, SharedString};

/// Width of the instructor `EMULATED [ATC]` top-bar popover.
pub const ATC_NEIGHBORS_WIDTH: Pixels = px(260.0);

/// Width of the instructor bottom-right `TRANSFERS` queue HUD.
pub const TRANSFERS_HUD_WIDTH: Pixels = px(290.0);

/// Visual control and transfer state driving map label and list row accent colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlVisualState {
    Free,
    Assumed,
    PendingInbound,
    PendingOutbound,
    Transferred,
}

/// Derives the visual control/transfer state for an aircraft from its student state.
#[must_use]
pub const fn control_visual_state(student: &StudentAircraftState) -> ControlVisualState {
    match student.pending_transfer {
        Some(PendingTransfer::Inbound { .. }) => ControlVisualState::PendingInbound,
        Some(PendingTransfer::Outbound { .. }) => ControlVisualState::PendingOutbound,
        None => match student.label_control {
            LabelControlState::Free => ControlVisualState::Free,
            LabelControlState::Assumed => ControlVisualState::Assumed,
            LabelControlState::Transferred => ControlVisualState::Transferred,
        },
    }
}

/// Returns the RGB accent color for a given [`ControlVisualState`].
///
/// Matches the Phase 4 specification:
/// - `Free`: neutral `#e0e4e1`
/// - `Assumed`: green `#71daa1`
/// - `PendingInbound`: amber `#ffc15c`
/// - `PendingOutbound` / `Transferred`: cyan `#67cde8`
#[must_use]
pub const fn control_accent_rgb(state: ControlVisualState) -> u32 {
    match state {
        ControlVisualState::Free => 0x00e0_e4e1,
        ControlVisualState::Assumed => 0x0071_daa1,
        ControlVisualState::PendingInbound => 0x00ff_c15c,
        ControlVisualState::PendingOutbound | ControlVisualState::Transferred => 0x0067_cde8,
    }
}

/// Shortens an `[ATC]` callsign into a compact map-label transfer suffix.
///
/// Examples:
/// - `UKBB_DEL` -> `DEL`
/// - `UKBB_GND` -> `GND`
/// - `UKBB_1_TWR` -> `TWR1`
/// - `UKBB_2_TWR` -> `TWR2`
/// - `UKBV_CTR` -> `CTR`
#[must_use]
pub fn short_position_tag(callsign: &str) -> Cow<'_, str> {
    let trimmed = callsign.trim();
    let Some((_, rest)) = trimmed.split_once('_') else {
        return Cow::Borrowed(trimmed);
    };
    if let Some((middle, role)) = rest.split_once('_') {
        if !middle.is_empty()
            && !role.is_empty()
            && middle.bytes().all(|byte| byte.is_ascii_digit())
            && !role.contains('_')
        {
            let mut tag = String::with_capacity(role.len() + middle.len());
            tag.push_str(role);
            tag.push_str(middle);
            return Cow::Owned(tag);
        }
    }
    Cow::Borrowed(rest)
}

/// Returns the arrow prefix (`'←'` or `'→'`) and shortened position tag for an aircraft's
/// active transfer badge, avoiding intermediate allocations on the canvas hot path.
#[must_use]
pub fn transfer_badge_parts(student: &StudentAircraftState) -> Option<(char, Cow<'_, str>)> {
    match &student.pending_transfer {
        Some(PendingTransfer::Inbound { from_position }) => {
            let tag = short_position_tag(from_position.as_str());
            (!tag.is_empty()).then_some(('←', tag))
        }
        Some(PendingTransfer::Outbound { to_position }) => {
            let tag = short_position_tag(to_position.as_str());
            (!tag.is_empty()).then_some(('→', tag))
        }
        None if student.label_control == LabelControlState::Transferred => student
            .transferred_to
            .as_ref()
            .map(|position| short_position_tag(position.as_str()))
            .filter(|tag| !tag.is_empty())
            .map(|tag| ('→', tag)),
        None => None,
    }
}

/// Formats the compact line-2 transfer badge (`←DEL`, `→TWR1`) for an aircraft, if any.
#[must_use]
pub fn transfer_badge(student: &StudentAircraftState) -> Option<String> {
    let (arrow, tag) = transfer_badge_parts(student)?;
    let mut badge = String::with_capacity(arrow.len_utf8() + tag.len());
    badge.push(arrow);
    badge.push_str(&tag);
    Some(badge)
}

/// Returns whether an `[ATC]` callsign belongs to `airport_icao` (matching `<BASE_ICAO>_*`).
#[must_use]
pub fn is_airport_position(callsign: &str, airport_icao: Option<&str>) -> bool {
    let Some(base_icao) = airport_icao
        .map(str::trim)
        .and_then(|icao| icao.split('_').next())
        .filter(|icao| !icao.is_empty())
    else {
        return false;
    };
    callsign
        .trim()
        .split_once('_')
        .is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case(base_icao))
}

/// Returns whether an `[ATC]` callsign is a FIR / area control center (`*_CTR`).
#[must_use]
pub fn is_fir_position(callsign: &str) -> bool {
    callsign
        .trim()
        .rsplit_once('_')
        .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("CTR"))
}

/// Returns the effective `[ATC]` catalog for a session, synthesizing standard airport
/// fallback positions when the session catalog is empty and an airport ICAO is known.
#[must_use]
pub fn effective_atc_positions<'a>(
    positions: &'a [AtcPosition],
    airport_icao: Option<&str>,
) -> Cow<'a, [AtcPosition]> {
    if !positions.is_empty() {
        return Cow::Borrowed(positions);
    }
    Cow::Owned(airport_icao.map(fallback_atc_positions).unwrap_or_default())
}

/// A single station row on the 2-step Student Position Login screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionLoginOption {
    pub callsign: AtcCallsign,
    pub frequency_mhz: SharedString,
    pub is_airport: bool,
    pub selected: bool,
}

/// Read-only view-model props for the 2-step Student Position Login screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionLoginProps {
    pub title: SharedString,
    pub subtitle: SharedString,
    pub options: Vec<PositionLoginOption>,
    pub confirm_label: SharedString,
    pub confirm_enabled: bool,
    pub submitting: bool,
}

/// Orders `[ATC]` positions for the Student Position Login screen with exercise-airport
/// stations listed first and all other sector stations after, preserving file order within
/// each group.
#[must_use]
pub fn ordered_login_positions(
    positions: &[AtcPosition],
    airport_icao: Option<&str>,
) -> Vec<(AtcPosition, bool)> {
    let effective = effective_atc_positions(positions, airport_icao);
    let mut airport_group = Vec::new();
    let mut other_group = Vec::new();
    for position in effective.iter() {
        if is_airport_position(position.callsign.as_str(), airport_icao) {
            airport_group.push((position.clone(), true));
        } else {
            other_group.push((position.clone(), false));
        }
    }
    airport_group.extend(other_group);
    airport_group
}

fn matches_exact_position_suffix(callsign: &str, position_type: StudentPositionType) -> bool {
    let Some((_, suffix)) = callsign.trim().rsplit_once('_') else {
        return false;
    };
    match position_type {
        StudentPositionType::Del => suffix.eq_ignore_ascii_case("DEL"),
        StudentPositionType::Gnd => suffix.eq_ignore_ascii_case("GND"),
        StudentPositionType::Twr => suffix.eq_ignore_ascii_case("TWR"),
    }
}

/// Selects the default `[ATC]` station for the Student Position Login screen.
///
/// Prefers the first exercise-airport station with an exact role suffix match
/// (`*_DEL`, `*_GND`, `*_TWR`), then falls back to `StudentPositionType::from_callsign`
/// among airport stations, then across all stations, and finally to the first station.
#[must_use]
pub fn preselect_login_position(
    positions: &[AtcPosition],
    airport_icao: Option<&str>,
    position_type: StudentPositionType,
) -> Option<AtcCallsign> {
    let effective = effective_atc_positions(positions, airport_icao);
    let catalog = effective.as_ref();
    catalog
        .iter()
        .find(|pos| {
            is_airport_position(pos.callsign.as_str(), airport_icao)
                && matches_exact_position_suffix(pos.callsign.as_str(), position_type)
        })
        .or_else(|| {
            catalog.iter().find(|pos| {
                is_airport_position(pos.callsign.as_str(), airport_icao)
                    && StudentPositionType::from_callsign(pos.callsign.as_str()) == position_type
            })
        })
        .or_else(|| {
            catalog
                .iter()
                .find(|pos| matches_exact_position_suffix(pos.callsign.as_str(), position_type))
        })
        .or_else(|| {
            catalog.iter().find(|pos| {
                StudentPositionType::from_callsign(pos.callsign.as_str()) == position_type
            })
        })
        .or_else(|| {
            catalog
                .iter()
                .find(|pos| is_airport_position(pos.callsign.as_str(), airport_icao))
        })
        .or_else(|| catalog.first())
        .map(|pos| pos.callsign.clone())
}

/// Builds read-only view-model props for the Student Position Login screen.
#[must_use]
pub fn position_login_props(
    positions: &[AtcPosition],
    airport_icao: Option<&str>,
    selected_callsign: Option<&AtcCallsign>,
    submitting: bool,
) -> PositionLoginProps {
    let effective = effective_atc_positions(positions, airport_icao);
    let mut options = Vec::with_capacity(effective.len());
    let mut other_options = Vec::new();
    for pos in effective.iter() {
        let is_airport = is_airport_position(pos.callsign.as_str(), airport_icao);
        let option = PositionLoginOption {
            selected: selected_callsign
                .is_some_and(|chosen| chosen.as_str().eq_ignore_ascii_case(pos.callsign.as_str())),
            callsign: pos.callsign.clone(),
            frequency_mhz: pos.frequency_mhz.clone().into(),
            is_airport,
        };
        if is_airport {
            options.push(option);
        } else {
            other_options.push(option);
        }
    }
    options.extend(other_options);

    let title: SharedString = match airport_icao.map(str::trim).filter(|icao| !icao.is_empty()) {
        Some(icao) => format!("Select ATC Position · {icao}").into(),
        None => SharedString::new_static("Select ATC Position"),
    };
    let selected_label = options
        .iter()
        .find(|opt| opt.selected)
        .map(|opt| opt.callsign.as_str());
    let confirm_label: SharedString = if submitting {
        SharedString::new_static("Logging in…")
    } else if let Some(callsign) = selected_label {
        format!("Log In as {callsign}").into()
    } else {
        SharedString::new_static("Log In")
    };
    let confirm_enabled = !submitting && selected_label.is_some();

    PositionLoginProps {
        title,
        subtitle: SharedString::new_static("Choose your operational station for this exercise."),
        options,
        confirm_label,
        confirm_enabled,
        submitting,
    }
}

/// Logical grouping for instructor `EMULATED [ATC]` stations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtcNeighborGroup {
    Airport,
    Fir,
    Sector,
}

/// Single station row inside the instructor `EMULATED [ATC]` popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtcNeighborRow {
    pub callsign: AtcCallsign,
    pub frequency_mhz: SharedString,
    pub group: AtcNeighborGroup,
    pub active: bool,
    pub locked_by_student: bool,
}

/// Read-only view-model props for the instructor `[ATC … ▾]` top-bar toggle button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtcNeighborsButtonProps {
    pub label: SharedString,
    pub open: bool,
    pub active_count: usize,
}

/// Read-only view-model props for the instructor `EMULATED [ATC]` popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtcNeighborsPopoverProps {
    pub header: SharedString,
    pub filter_placeholder: SharedString,
    pub rows: Vec<AtcNeighborRow>,
    pub has_filter: bool,
}

/// Projects the instructor top-bar `[ATC … ▾]` toggle button.
#[must_use]
pub fn atc_neighbors_button_props(
    emulated_neighbors: &[AtcCallsign],
    open: bool,
) -> AtcNeighborsButtonProps {
    let active_count = emulated_neighbors.len();
    let label: SharedString = match emulated_neighbors {
        [] => SharedString::new_static("ATC (0) ▾"),
        [first] => format!("ATC: {} ▾", short_position_tag(first.as_str())).into(),
        [first, second] => format!(
            "ATC: {}, {} ▾",
            short_position_tag(first.as_str()),
            short_position_tag(second.as_str())
        )
        .into(),
        [first, second, rest @ ..] => {
            let mut text = String::with_capacity(28);
            let _ = write!(
                text,
                "ATC: {}, {} +{} ▾",
                short_position_tag(first.as_str()),
                short_position_tag(second.as_str()),
                rest.len()
            );
            text.into()
        }
    };
    AtcNeighborsButtonProps {
        label,
        open,
        active_count,
    }
}

fn cow_to_shared_string(value: Cow<'_, str>) -> SharedString {
    match value {
        Cow::Borrowed(text) => SharedString::new(text),
        Cow::Owned(text) => SharedString::from(text),
    }
}

/// Formats the inline filter input placeholder for the instructor `EMULATED [ATC]` popover.
#[must_use]
pub fn atc_neighbors_filter_placeholder(catalog_len: usize) -> SharedString {
    format!("Filter {catalog_len} sector stations…").into()
}
fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    if needle.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

/// Projects the instructor `EMULATED [ATC]` popover grouped as Airport (`<ICAO>_*`) -> FIR
/// (`*_CTR`) -> inline-filtered sector positions, locking the student's active callsign.
#[must_use]
pub fn atc_neighbors_popover_props(
    positions: &[AtcPosition],
    airport_icao: Option<&str>,
    emulated_neighbors: &[AtcCallsign],
    student_callsign: Option<&AtcCallsign>,
    filter_query: &str,
) -> AtcNeighborsPopoverProps {
    let catalog = effective_atc_positions(positions, airport_icao);
    let query = filter_query.trim();
    let has_filter = !query.is_empty();

    let mut airport_rows = Vec::new();
    let mut fir_rows = Vec::new();
    let mut sector_rows = Vec::new();

    for pos in catalog.iter() {
        let group = if is_airport_position(pos.callsign.as_str(), airport_icao) {
            AtcNeighborGroup::Airport
        } else if is_fir_position(pos.callsign.as_str()) {
            AtcNeighborGroup::Fir
        } else {
            AtcNeighborGroup::Sector
        };
        let locked_by_student = student_callsign
            .is_some_and(|student| student.as_str().eq_ignore_ascii_case(pos.callsign.as_str()));
        let active = !locked_by_student
            && emulated_neighbors.iter().any(|neighbor| {
                neighbor
                    .as_str()
                    .eq_ignore_ascii_case(pos.callsign.as_str())
            });

        if has_filter {
            let matches = contains_ascii_case_insensitive(pos.callsign.as_str(), query)
                || contains_ascii_case_insensitive(&pos.frequency_mhz, query);
            if !matches {
                continue;
            }
        } else if group == AtcNeighborGroup::Sector && !active && !locked_by_student {
            continue;
        }

        let row = AtcNeighborRow {
            callsign: pos.callsign.clone(),
            frequency_mhz: pos.frequency_mhz.clone().into(),
            group,
            active,
            locked_by_student,
        };
        match group {
            AtcNeighborGroup::Airport => airport_rows.push(row),
            AtcNeighborGroup::Fir => fir_rows.push(row),
            AtcNeighborGroup::Sector => sector_rows.push(row),
        }
    }

    let mut rows = Vec::with_capacity(airport_rows.len() + fir_rows.len() + sector_rows.len());
    rows.extend(airport_rows);
    rows.extend(fir_rows);
    rows.extend(sector_rows);

    AtcNeighborsPopoverProps {
        header: format!("EMULATED [ATC] ({})", emulated_neighbors.len()).into(),
        filter_placeholder: atc_neighbors_filter_placeholder(catalog.len()),
        rows,
        has_filter,
    }
}

/// Toggles `target` in the instructor's active emulated neighbor list, returning the authoritative
/// [`TrainerCommand::SetEmulatedNeighbors`] command or `None` if `target` is unknown or locked by
/// the student.
#[must_use]
pub fn toggle_emulated_neighbor(
    current: &[AtcCallsign],
    positions: &[AtcPosition],
    airport_icao: Option<&str>,
    student_callsign: Option<&AtcCallsign>,
    target: &AtcCallsign,
) -> Option<TrainerCommand> {
    let catalog = effective_atc_positions(positions, airport_icao);
    let canonical = catalog
        .iter()
        .find(|pos| pos.callsign.as_str().eq_ignore_ascii_case(target.as_str()))?
        .callsign
        .clone();
    if student_callsign
        .is_some_and(|student| student.as_str().eq_ignore_ascii_case(canonical.as_str()))
    {
        return None;
    }

    let mut next: Vec<AtcCallsign> = Vec::with_capacity(current.len() + 1);
    let mut removed = false;
    for existing in current {
        if student_callsign
            .is_some_and(|student| student.as_str().eq_ignore_ascii_case(existing.as_str()))
        {
            continue;
        }
        if existing.as_str().eq_ignore_ascii_case(canonical.as_str()) {
            removed = true;
            continue;
        }
        if !next
            .iter()
            .any(|kept| kept.as_str().eq_ignore_ascii_case(existing.as_str()))
        {
            next.push(existing.clone());
        }
    }
    if !removed {
        next.push(canonical);
    }

    Some(TrainerCommand::SetEmulatedNeighbors { positions: next })
}

/// 1-click action emitted from a row in the instructor `TRANSFERS` queue HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferHudAction {
    AcceptOutbound,
    RejectOutbound,
    CancelInbound,
}

/// Single-line row inside the instructor `TRANSFERS` queue HUD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferHudRow {
    pub aircraft_id: AircraftId,
    pub callsign: SharedString,
    pub position_tag: SharedString,
    pub selected: bool,
}

/// Read-only view-model props for the instructor `[TRF (N)]` toolbar toggle button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransfersButtonProps {
    pub label: SharedString,
    pub open: bool,
    pub pending_count: usize,
}

/// Read-only view-model props for the instructor bottom-right `TRANSFERS` queue HUD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransfersHudProps {
    pub header: SharedString,
    pub from_student: Vec<TransferHudRow>,
    pub to_student: Vec<TransferHudRow>,
}

/// Counts aircraft with any active pending transfer (inbound or outbound).
#[must_use]
pub fn pending_transfer_count(aircraft: &[AircraftState]) -> usize {
    aircraft
        .iter()
        .filter(|entry| entry.student.pending_transfer.is_some())
        .count()
}

/// Projects the instructor top-bar `[TRF (N)]` toggle button.
#[must_use]
pub fn transfers_button_props(pending_count: usize, open: bool) -> TransfersButtonProps {
    TransfersButtonProps {
        label: format!("TRF ({pending_count})").into(),
        open,
        pending_count,
    }
}

fn compare_transfer_rows(left: &TransferHudRow, right: &TransferHudRow) -> std::cmp::Ordering {
    left.callsign
        .as_bytes()
        .iter()
        .map(u8::to_ascii_uppercase)
        .cmp(right.callsign.as_bytes().iter().map(u8::to_ascii_uppercase))
        .then_with(|| left.aircraft_id.as_str().cmp(right.aircraft_id.as_str()))
}

/// Projects the instructor `TRANSFERS` queue HUD with `FROM STUDENT` outbound handoffs first and
/// `TO STUDENT` pending inbound offers second, each sorted deterministically by callsign.
#[must_use]
pub fn transfers_hud_props(
    aircraft: &[AircraftState],
    selected_aircraft: Option<&AircraftId>,
) -> TransfersHudProps {
    let mut from_student = Vec::new();
    let mut to_student = Vec::new();

    for entry in aircraft {
        let selected = selected_aircraft.is_some_and(|id| id == &entry.aircraft_id);
        match &entry.student.pending_transfer {
            Some(PendingTransfer::Outbound { to_position }) => {
                from_student.push(TransferHudRow {
                    aircraft_id: entry.aircraft_id.clone(),
                    callsign: SharedString::new(entry.callsign.as_str()),
                    position_tag: cow_to_shared_string(short_position_tag(to_position.as_str())),
                    selected,
                });
            }
            Some(PendingTransfer::Inbound { from_position }) => {
                to_student.push(TransferHudRow {
                    aircraft_id: entry.aircraft_id.clone(),
                    callsign: SharedString::new(entry.callsign.as_str()),
                    position_tag: cow_to_shared_string(short_position_tag(from_position.as_str())),
                    selected,
                });
            }
            None => {}
        }
    }

    from_student.sort_by(compare_transfer_rows);
    to_student.sort_by(compare_transfer_rows);

    let total = from_student.len() + to_student.len();
    TransfersHudProps {
        header: format!("TRANSFERS ({total})").into(),
        from_student,
        to_student,
    }
}

/// Builds the authoritative [`TrainerCommand`] for a [`TransferHudAction`], enforcing current
/// pending transfer legality.
#[must_use]
pub fn command_for_transfer_hud_action(
    aircraft: &AircraftState,
    action: TransferHudAction,
) -> Option<TrainerCommand> {
    let aircraft_id = aircraft.aircraft_id.clone();
    match (action, &aircraft.student.pending_transfer) {
        (TransferHudAction::AcceptOutbound, Some(PendingTransfer::Outbound { .. })) => {
            Some(TrainerCommand::AcceptOutboundTransfer { aircraft_id })
        }
        (TransferHudAction::RejectOutbound, Some(PendingTransfer::Outbound { .. })) => {
            Some(TrainerCommand::RejectOutboundTransfer { aircraft_id })
        }
        (TransferHudAction::CancelInbound, Some(PendingTransfer::Inbound { .. })) => {
            Some(TrainerCommand::CancelInboundTransfer { aircraft_id })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atc(callsign: &str, freq: &str) -> AtcPosition {
        AtcPosition {
            callsign: AtcCallsign::new(callsign),
            frequency_mhz: freq.into(),
        }
    }

    #[test]
    fn orders_airport_positions_first_and_preselects_exact_role_suffix() {
        let catalog = vec![
            atc("UKBV_CTR", "135.150"),
            atc("UKBB_1_APP", "127.725"),
            atc("UKBB_1_TWR", "119.300"),
            atc("UKBB_2_TWR", "119.650"),
            atc("UKBB_GND", "118.050"),
            atc("UKBB_DEL", "130.275"),
            atc("UKKK_GND", "119.000"),
        ];

        let props = position_login_props(
            &catalog,
            Some("UKBB"),
            preselect_login_position(&catalog, Some("UKBB"), StudentPositionType::Gnd).as_ref(),
            false,
        );
        let callsigns: Vec<_> = props
            .options
            .iter()
            .map(|opt| (opt.callsign.as_str(), opt.is_airport))
            .collect();
        assert_eq!(
            callsigns,
            vec![
                ("UKBB_1_APP", true),
                ("UKBB_1_TWR", true),
                ("UKBB_2_TWR", true),
                ("UKBB_GND", true),
                ("UKBB_DEL", true),
                ("UKBV_CTR", false),
                ("UKKK_GND", false),
            ]
        );
        assert_eq!(props.confirm_label.as_ref(), "Log In as UKBB_GND");
        assert!(props.confirm_enabled);

        assert_eq!(
            preselect_login_position(&catalog, Some("UKBB"), StudentPositionType::Del)
                .as_ref()
                .map(AtcCallsign::as_str),
            Some("UKBB_DEL")
        );
        // Prefers UKBB_1_TWR over UKBB_1_APP even though UKBB_1_APP appears earlier in the file.
        assert_eq!(
            preselect_login_position(&catalog, Some("UKBB"), StudentPositionType::Twr)
                .as_ref()
                .map(AtcCallsign::as_str),
            Some("UKBB_1_TWR")
        );
    }

    #[test]
    fn synthesizes_fallback_positions_when_catalog_empty_for_airport() {
        let selected = preselect_login_position(&[], Some("EVRA"), StudentPositionType::Gnd);
        assert_eq!(selected.as_ref().map(AtcCallsign::as_str), Some("EVRA_GND"));
        let props = position_login_props(&[], Some("EVRA"), selected.as_ref(), false);
        assert_eq!(props.options.len(), 4);
        assert!(props.options.iter().all(|opt| opt.is_airport));
        assert_eq!(props.confirm_label.as_ref(), "Log In as EVRA_GND");
    }

    #[test]
    fn formats_compact_transfer_badges_and_accent_colors() {
        let mut student = StudentAircraftState::default();
        assert_eq!(control_visual_state(&student), ControlVisualState::Free);
        assert_eq!(
            control_accent_rgb(control_visual_state(&student)),
            0x00e0_e4e1
        );
        assert_eq!(transfer_badge(&student), None);

        student.label_control = LabelControlState::Assumed;
        assert_eq!(control_visual_state(&student), ControlVisualState::Assumed);
        assert_eq!(
            control_accent_rgb(control_visual_state(&student)),
            0x0071_daa1
        );
        assert_eq!(transfer_badge(&student), None);

        student.pending_transfer = Some(PendingTransfer::Inbound {
            from_position: AtcCallsign::new("UKBB_DEL"),
        });
        assert_eq!(
            control_visual_state(&student),
            ControlVisualState::PendingInbound
        );
        assert_eq!(
            control_accent_rgb(control_visual_state(&student)),
            0x00ff_c15c
        );
        assert_eq!(transfer_badge(&student).as_deref(), Some("←DEL"));

        student.pending_transfer = Some(PendingTransfer::Outbound {
            to_position: AtcCallsign::new("UKBB_1_TWR"),
        });
        assert_eq!(
            control_visual_state(&student),
            ControlVisualState::PendingOutbound
        );
        assert_eq!(
            control_accent_rgb(control_visual_state(&student)),
            0x0067_cde8
        );
        assert_eq!(transfer_badge(&student).as_deref(), Some("→TWR1"));

        student.pending_transfer = None;
        student.label_control = LabelControlState::Transferred;
        student.transferred_to = Some(AtcCallsign::new("UKBB_2_TWR"));
        assert_eq!(
            control_visual_state(&student),
            ControlVisualState::Transferred
        );
        assert_eq!(
            control_accent_rgb(control_visual_state(&student)),
            0x0067_cde8
        );
        assert_eq!(transfer_badge(&student).as_deref(), Some("→TWR2"));
    }

    #[test]
    fn atc_neighbors_popover_groups_airport_then_fir_then_filtered_sector_and_locks_student() {
        let catalog = vec![
            atc("UKKK_TWR", "118.100"),
            atc("UKBV_CTR", "135.150"),
            atc("UKBB_GND", "118.050"),
            atc("UKBB_DEL", "130.275"),
            atc("UKBB_1_TWR", "119.300"),
            atc("UKLL_GND", "121.700"),
            atc("UKBU_CTR", "136.400"),
        ];
        let online = vec![AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKLL_GND")];
        let student = AtcCallsign::new("UKBB_GND");

        // Unfiltered view shows Airport -> FIR -> any active/locked Sector station (UKKK_TWR hidden, UKLL_GND shown because active).
        let props =
            atc_neighbors_popover_props(&catalog, Some("UKBB"), &online, Some(&student), "");
        assert_eq!(props.header.as_ref(), "EMULATED [ATC] (2)");
        assert_eq!(
            props.filter_placeholder.as_ref(),
            "Filter 7 sector stations…"
        );
        assert!(!props.has_filter);
        let summary: Vec<_> = props
            .rows
            .iter()
            .map(|row| {
                (
                    row.callsign.as_str(),
                    row.group,
                    row.active,
                    row.locked_by_student,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("UKBB_GND", AtcNeighborGroup::Airport, false, true),
                ("UKBB_DEL", AtcNeighborGroup::Airport, true, false),
                ("UKBB_1_TWR", AtcNeighborGroup::Airport, false, false),
                ("UKBV_CTR", AtcNeighborGroup::Fir, false, false),
                ("UKBU_CTR", AtcNeighborGroup::Fir, false, false),
                ("UKLL_GND", AtcNeighborGroup::Sector, true, false),
            ]
        );

        // Filtering reveals matching off-airport sector stations case-insensitively by callsign or frequency.
        let filtered_callsign =
            atc_neighbors_popover_props(&catalog, Some("UKBB"), &online, Some(&student), "ukkk");
        assert!(filtered_callsign.has_filter);
        assert_eq!(filtered_callsign.rows.len(), 1);
        assert_eq!(filtered_callsign.rows[0].callsign.as_str(), "UKKK_TWR");
        assert_eq!(filtered_callsign.rows[0].group, AtcNeighborGroup::Sector);

        let filtered_freq =
            atc_neighbors_popover_props(&catalog, Some("UKBB"), &online, Some(&student), "135.15");
        assert_eq!(filtered_freq.rows.len(), 1);
        assert_eq!(filtered_freq.rows[0].callsign.as_str(), "UKBV_CTR");
    }

    #[test]
    fn toggle_emulated_neighbor_supports_multi_active_and_rejects_student_or_unknown() {
        let catalog = vec![
            atc("UKBB_DEL", "130.275"),
            atc("UKBB_GND", "118.050"),
            atc("UKBB_1_TWR", "119.300"),
            atc("UKBV_CTR", "135.150"),
        ];
        let student = AtcCallsign::new("UKBB_GND");

        // Student's own callsign and unknown stations are rejected.
        assert!(toggle_emulated_neighbor(
            &[],
            &catalog,
            Some("UKBB"),
            Some(&student),
            &AtcCallsign::new("ukbb_gnd"),
        )
        .is_none());
        assert!(toggle_emulated_neighbor(
            &[],
            &catalog,
            Some("UKBB"),
            Some(&student),
            &AtcCallsign::new("UNKNOWN_TWR"),
        )
        .is_none());

        // Toggle DEL on, then TWR on (multi-active), then DEL off.
        let Some(TrainerCommand::SetEmulatedNeighbors { positions: step1 }) =
            toggle_emulated_neighbor(
                &[],
                &catalog,
                Some("UKBB"),
                Some(&student),
                &AtcCallsign::new("ukbb_del"),
            )
        else {
            panic!("expected SetEmulatedNeighbors");
        };
        assert_eq!(step1, vec![AtcCallsign::new("UKBB_DEL")]);

        let Some(TrainerCommand::SetEmulatedNeighbors { positions: step2 }) =
            toggle_emulated_neighbor(
                &step1,
                &catalog,
                Some("UKBB"),
                Some(&student),
                &AtcCallsign::new("UKBB_1_TWR"),
            )
        else {
            panic!("expected SetEmulatedNeighbors");
        };
        assert_eq!(
            step2,
            vec![AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR")]
        );

        let Some(TrainerCommand::SetEmulatedNeighbors { positions: step3 }) =
            toggle_emulated_neighbor(
                &step2,
                &catalog,
                Some("UKBB"),
                Some(&student),
                &AtcCallsign::new("UKBB_DEL"),
            )
        else {
            panic!("expected SetEmulatedNeighbors");
        };
        assert_eq!(step3, vec![AtcCallsign::new("UKBB_1_TWR")]);
    }

    #[test]
    fn atc_neighbors_button_formats_compact_summary_labels() {
        assert_eq!(
            atc_neighbors_button_props(&[], false).label.as_ref(),
            "ATC (0) ▾"
        );
        assert_eq!(
            atc_neighbors_button_props(&[AtcCallsign::new("UKBB_DEL")], false)
                .label
                .as_ref(),
            "ATC: DEL ▾"
        );
        assert_eq!(
            atc_neighbors_button_props(
                &[AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR")],
                true,
            )
            .label
            .as_ref(),
            "ATC: DEL, TWR1 ▾"
        );
        assert_eq!(
            atc_neighbors_button_props(
                &[
                    AtcCallsign::new("UKBB_DEL"),
                    AtcCallsign::new("UKBB_1_TWR"),
                    AtcCallsign::new("UKBV_CTR"),
                ],
                false,
            )
            .label
            .as_ref(),
            "ATC: DEL, TWR1 +1 ▾"
        );
    }

    #[test]
    fn transfers_hud_orders_from_student_and_to_student_and_validates_actions() {
        use atc_shared::{
            aircraft::{
                AircraftOrigin, FlightPlan, FlightRuleType, MovementMode, PhysicalAircraftState,
                SquawkMode, WakeTurbulenceCategory,
            },
            ground::GroundState,
        };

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

        let fleet = vec![
            make_ac(
                "ac_in_b",
                "AUI5101",
                Some(PendingTransfer::Inbound {
                    from_position: AtcCallsign::new("UKBB_DEL"),
                }),
            ),
            make_ac(
                "ac_out_b",
                "WZZ915",
                Some(PendingTransfer::Outbound {
                    to_position: AtcCallsign::new("UKBB_1_TWR"),
                }),
            ),
            make_ac("ac_idle", "DLH432", None),
            make_ac(
                "ac_in_a",
                "AUI208",
                Some(PendingTransfer::Inbound {
                    from_position: AtcCallsign::new("UKBB_1_TWR"),
                }),
            ),
            make_ac(
                "ac_out_a",
                "AUI101",
                Some(PendingTransfer::Outbound {
                    to_position: AtcCallsign::new("UKBB_DEL"),
                }),
            ),
        ];

        assert_eq!(pending_transfer_count(&fleet), 4);
        assert_eq!(transfers_button_props(4, true).label.as_ref(), "TRF (4)");

        let hud = transfers_hud_props(&fleet, Some(&AircraftId::new("ac_out_b")));
        assert_eq!(hud.header.as_ref(), "TRANSFERS (4)");
        assert_eq!(
            hud.from_student
                .iter()
                .map(|row| (
                    row.callsign.as_ref(),
                    row.position_tag.as_ref(),
                    row.selected
                ))
                .collect::<Vec<_>>(),
            vec![("AUI101", "DEL", false), ("WZZ915", "TWR1", true)]
        );
        assert_eq!(
            hud.to_student
                .iter()
                .map(|row| (
                    row.callsign.as_ref(),
                    row.position_tag.as_ref(),
                    row.selected
                ))
                .collect::<Vec<_>>(),
            vec![("AUI208", "TWR1", false), ("AUI5101", "DEL", false)]
        );

        // Legal vs illegal HUD actions.
        assert!(matches!(
            command_for_transfer_hud_action(&fleet[1], TransferHudAction::AcceptOutbound),
            Some(TrainerCommand::AcceptOutboundTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_out_b")
        ));
        assert!(matches!(
            command_for_transfer_hud_action(&fleet[1], TransferHudAction::RejectOutbound),
            Some(TrainerCommand::RejectOutboundTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_out_b")
        ));
        assert!(
            command_for_transfer_hud_action(&fleet[1], TransferHudAction::CancelInbound).is_none()
        );
        assert!(matches!(
            command_for_transfer_hud_action(&fleet[0], TransferHudAction::CancelInbound),
            Some(TrainerCommand::CancelInboundTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_in_b")
        ));
        assert!(
            command_for_transfer_hud_action(&fleet[0], TransferHudAction::AcceptOutbound).is_none()
        );
        assert!(
            command_for_transfer_hud_action(&fleet[2], TransferHudAction::CancelInbound).is_none()
        );
    }
}
