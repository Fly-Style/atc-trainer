use std::borrow::Cow;

use atc_shared::{
    aircraft::{LabelControlState, PendingTransfer, StudentAircraftState},
    ids::AtcCallsign,
    role::StudentPositionType,
    session::{fallback_atc_positions, AtcPosition},
};
use gpui::SharedString;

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
}
