use atc_shared::{
    ids::AtcCallsign,
    session::{fallback_atc_positions, AtcPosition},
    validation::{is_valid_atc_callsign, is_valid_atc_frequency},
};

use super::{layout_icao, package::PackageFiles, Airport, SectorError};

pub(super) fn load_atc_positions(
    files: &mut PackageFiles,
    declarations: &[(usize, &str)],
    airports: &[Airport],
) -> Result<Vec<AtcPosition>, SectorError> {
    let mut positions = Vec::new();
    files.section_records(declarations, |row| {
        push_atc_position(&mut positions, row);
    })?;

    if positions.is_empty() {
        for airport in airports {
            let base_icao = layout_icao(&airport.id).unwrap_or(airport.id.as_str());
            for fallback in fallback_atc_positions(base_icao) {
                if !positions.iter().any(|existing| {
                    existing
                        .callsign
                        .as_str()
                        .eq_ignore_ascii_case(fallback.callsign.as_str())
                }) {
                    positions.push(fallback);
                }
            }
        }
    }

    Ok(positions)
}

fn push_atc_position(positions: &mut Vec<AtcPosition>, record: &str) {
    let mut fields = record.split(';').map(str::trim);
    let (Some(raw_callsign), Some(raw_frequency)) = (fields.next(), fields.next()) else {
        return;
    };
    if !is_valid_atc_callsign(raw_callsign) || !is_valid_atc_frequency(raw_frequency) {
        return;
    }
    if positions
        .iter()
        .any(|existing| existing.callsign.as_str().eq_ignore_ascii_case(raw_callsign))
    {
        return;
    }
    positions.push(AtcPosition {
        callsign: AtcCallsign::new(raw_callsign.to_ascii_uppercase()),
        frequency_mhz: raw_frequency.to_owned(),
    });
}
