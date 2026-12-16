use atc_shared::{ids::AtcCallsign, role::StudentPositionType, session::AtcPosition};
use gpui::SharedString;

use crate::core::instructor::transfer::{effective_atc_positions, is_airport_position};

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
}
