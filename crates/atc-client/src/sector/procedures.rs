use super::{
    geometry::coordinates,
    matches_icao,
    package::{records, PackageFiles},
    runways::compact_designator,
    Airport, SectorError, SidProcedure, VfrPoint,
};

pub(super) fn load_sids(
    files: &mut PackageFiles,
    declarations: &[(usize, &str)],
    airports: &mut [Airport],
) -> Result<(), SectorError> {
    files.section_records(declarations, |row| {
        attach_sid(airports, row);
    })?;

    // Discover <icao>.sid in the include roots even without a [SID] section,
    // mirroring <icao>.gts discovery and falling back to base ICAO for layout variants.
    for airport in airports {
        if let Some(contents) = files.airport_file(&airport.id, "sid")? {
            for (_, row) in records(contents) {
                attach_sid(std::slice::from_mut(airport), row);
            }
        }
    }
    Ok(())
}

pub(super) fn load_vfr_points(
    files: &mut PackageFiles,
    airports: &mut [Airport],
) -> Result<(), SectorError> {
    for airport in airports {
        if let Some(contents) = files.airport_file(&airport.id, "vfi")? {
            for (_, row) in records(contents) {
                push_vfr_point(airport, row);
            }
        }
    }
    Ok(())
}

fn attach_sid(airports: &mut [Airport], record: &str) {
    let mut fields = record.split(';').map(str::trim);
    let (Some(icao), Some(raw_runway), Some(name), Some(_entry_fix), Some(exit_fix)) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return;
    };
    let runway = compact_designator(raw_runway);
    if runway.is_empty() || name.is_empty() {
        return;
    }
    for airport in airports
        .iter_mut()
        .filter(|airport| matches_icao(airport, icao))
    {
        let exists = airport.sids.iter().any(|existing| {
            existing.runway.eq_ignore_ascii_case(&runway)
                && existing.name.eq_ignore_ascii_case(name)
        });
        if !exists {
            airport.sids.push(SidProcedure {
                runway: runway.to_ascii_uppercase(),
                name: name.to_ascii_uppercase(),
                exit_fix: exit_fix.to_ascii_uppercase(),
            });
        }
    }
}

fn push_vfr_point(airport: &mut Airport, record: &str) {
    let mut fields = record.split(';').map(str::trim);
    let (Some(name), Some(altitude), Some(lat), Some(lon)) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return;
    };
    let Some(geo) = coordinates(lat, lon).filter(|_| !name.is_empty()) else {
        return;
    };
    airport.vfr_points.push(VfrPoint {
        name: name.to_owned().into(),
        lat_deg: geo[1],
        lon_deg: geo[0],
        position: airport.projection.project(geo),
        altitude_ft: altitude.parse().ok(),
    });
}
