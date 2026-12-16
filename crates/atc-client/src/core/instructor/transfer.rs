use std::{borrow::Cow, fmt::Write as _};

use atc_shared::{
    aircraft::{AircraftState, LabelControlState, PendingTransfer, StudentAircraftState},
    ids::{AircraftId, AtcCallsign},
    protocol::TrainerCommand,
    rules,
    session::{fallback_atc_positions, AtcPosition},
};
use gpui::{px, Pixels, SharedString};

use super::{
    action::{ActionOffer, AircraftAction},
    context::OpsContext,
};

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

/// Feature-owned instructor transfer offers shared by the context menu and control panel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TransferOffers {
    Outbound {
        to_position: AtcCallsign,
        accept: ActionOffer,
        reject: ActionOffer,
    },
    Inbound {
        from_position: AtcCallsign,
        cancel: ActionOffer,
    },
    Initiate {
        neighbors: Vec<AtcCallsign>,
    },
}

/// Computes feature-owned transfer offers for `ctx`, or `None` outside a session or when no
/// transfer action applies.
#[must_use]
pub(crate) fn offers(ctx: &OpsContext<'_>) -> Option<TransferOffers> {
    if !ctx.in_session {
        return None;
    }
    let student = &ctx.aircraft.student;
    match &student.pending_transfer {
        Some(PendingTransfer::Outbound { to_position }) => Some(TransferOffers::Outbound {
            to_position: to_position.clone(),
            accept: ActionOffer::enabled(AircraftAction::AcceptOutboundTransfer),
            reject: ActionOffer::enabled(AircraftAction::RejectOutboundTransfer),
        }),
        Some(PendingTransfer::Inbound { from_position }) => Some(TransferOffers::Inbound {
            from_position: from_position.clone(),
            cancel: ActionOffer::enabled(AircraftAction::CancelInboundTransfer),
        }),
        None if rules::initiate_inbound_transfer(student).is_ok() => {
            Some(TransferOffers::Initiate {
                neighbors: ctx.emulated_neighbors.to_vec(),
            })
        }
        None => None,
    }
}

/// Single authoritative transfer command builder used by the menu, panel, and `TRANSFERS` HUD.
#[must_use]
pub(crate) fn build_command(
    ctx: &OpsContext<'_>,
    action: &AircraftAction,
) -> Option<TrainerCommand> {
    if !ctx.in_session {
        return None;
    }
    let aircraft = ctx.aircraft;
    let aircraft_id = aircraft.aircraft_id.clone();
    match action {
        AircraftAction::AcceptOutboundTransfer
            if rules::require_pending_outbound(&aircraft.student).is_ok() =>
        {
            Some(TrainerCommand::AcceptOutboundTransfer { aircraft_id })
        }
        AircraftAction::RejectOutboundTransfer
            if rules::require_pending_outbound(&aircraft.student).is_ok() =>
        {
            Some(TrainerCommand::RejectOutboundTransfer { aircraft_id })
        }
        AircraftAction::CancelInboundTransfer
            if rules::require_pending_inbound(&aircraft.student).is_ok() =>
        {
            Some(TrainerCommand::CancelInboundTransfer { aircraft_id })
        }
        AircraftAction::InitiateInboundTransfer(from_position)
            if rules::initiate_inbound_transfer(&aircraft.student).is_ok() =>
        {
            let canonical = ctx.emulated_neighbors.iter().find(|neighbor| {
                neighbor
                    .as_str()
                    .eq_ignore_ascii_case(from_position.as_str())
            })?;
            Some(TrainerCommand::InitiateInboundTransfer {
                aircraft_id,
                from_position: canonical.clone(),
            })
        }
        _ => None,
    }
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

#[cfg(test)]
mod tests {
    use atc_shared::role::StudentPositionType;

    use crate::core::student::login::{position_login_props, preselect_login_position};

    use super::*;

    fn atc(callsign: &str, freq: &str) -> AtcPosition {
        AtcPosition {
            callsign: AtcCallsign::new(callsign),
            frequency_mhz: freq.into(),
        }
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
    fn transfers_hud_orders_from_student_and_to_student_and_validates_actions() {
        use atc_shared::{
            aircraft::{
                AircraftOrigin, FlightPlan, FlightRuleType, MovementMode, PhysicalAircraftState,
                WakeTurbulenceCategory,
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
                movement_mode: MovementMode::Holding,
                ground_state: GroundState::TaxiOut,
                ..PhysicalAircraftState::parked_at(50.34, 30.89, 0.0)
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

        fn ctx_for(ac: &AircraftState) -> OpsContext<'_> {
            OpsContext {
                in_session: true,
                ..OpsContext::new(ac, &[])
            }
        }
        assert!(matches!(
            AircraftAction::AcceptOutboundTransfer.command(&ctx_for(&fleet[1])),
            Some(TrainerCommand::AcceptOutboundTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_out_b")
        ));
        assert!(matches!(
            AircraftAction::RejectOutboundTransfer.command(&ctx_for(&fleet[1])),
            Some(TrainerCommand::RejectOutboundTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_out_b")
        ));
        assert!(AircraftAction::CancelInboundTransfer
            .command(&ctx_for(&fleet[1]))
            .is_none());
        assert!(matches!(
            AircraftAction::CancelInboundTransfer.command(&ctx_for(&fleet[0])),
            Some(TrainerCommand::CancelInboundTransfer { aircraft_id })
                if aircraft_id == AircraftId::new("ac_in_b")
        ));
        assert!(AircraftAction::AcceptOutboundTransfer
            .command(&ctx_for(&fleet[0]))
            .is_none());
        assert!(AircraftAction::CancelInboundTransfer
            .command(&ctx_for(&fleet[2]))
            .is_none());
    }
}
