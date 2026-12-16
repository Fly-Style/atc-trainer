use std::borrow::Cow;

use super::{
    geometry::coordinates,
    matches_icao,
    package::{records, PackageFiles},
    Airport, Label, LabelKind, RunwayEnd, RunwayThreshold, SectorError, Stand,
};

pub(super) fn load_runways_and_stands(
    files: &mut PackageFiles,
    runway_records: &[(usize, &str)],
    gate_records: &[(usize, &str)],
    airports: &mut [Airport],
) -> Result<(), SectorError> {
    files.section_records(runway_records, |row| {
        attach_labels(airports, LabelKind::Runway, row);
    })?;
    files.section_records(gate_records, |row| {
        attach_labels(airports, LabelKind::Stand, row);
    })?;

    // Discover <icao>.gts in the include roots even without a [GATES] entry,
    // falling back to base ICAO for layout variants.
    for airport in airports {
        if let Some(contents) = files.airport_file(&airport.id, "gts")? {
            for (_, row) in records(contents) {
                attach_labels(std::slice::from_mut(airport), LabelKind::Stand, row);
            }
        }
    }
    Ok(())
}

pub(super) fn compact_designator(raw: &str) -> Cow<'_, str> {
    if raw.bytes().any(|byte| byte.is_ascii_whitespace()) {
        Cow::Owned(raw.split_ascii_whitespace().collect())
    } else {
        Cow::Borrowed(raw)
    }
}

fn attach_labels(airports: &mut [Airport], kind: LabelKind, record: &str) {
    let mut fields = record.split(';').map(str::trim);
    match kind {
        LabelKind::Runway => {
            let (Some(icao), Some(first), Some(second)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return;
            };
            let _elev1 = fields.next();
            let _elev2 = fields.next();
            let course1 = fields.next().and_then(parse_course_deg);
            let course2 = fields.next().and_then(parse_course_deg);
            let coords = match (fields.next(), fields.next(), fields.next(), fields.next()) {
                (Some(lat1), Some(lon1), Some(lat2), Some(lon2)) => Some((lat1, lon1, lat2, lon2)),
                _ => None,
            };
            let first_name = compact_designator(first);
            let second_name = compact_designator(second);
            for airport in airports
                .iter_mut()
                .filter(|airport| matches_icao(airport, icao))
            {
                push_runway_end(airport, &first_name, course1);
                push_runway_end(airport, &second_name, course2);
                if let Some((lat1, lon1, lat2, lon2)) = coords {
                    push_label(airport, kind, &first_name, lat1, lon1);
                    push_label(airport, kind, &second_name, lat2, lon2);
                    if let (Some(first_end), Some(second_end)) =
                        (coordinates(lat1, lon1), coordinates(lat2, lon2))
                    {
                        push_threshold(airport, &first_name, first_end, second_end);
                        push_threshold(airport, &second_name, second_end, first_end);
                    }
                }
            }
        }
        LabelKind::Stand => {
            let (Some(name), Some(icao), Some(lat), Some(lon)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return;
            };
            for airport in airports
                .iter_mut()
                .filter(|airport| matches_icao(airport, icao))
            {
                push_label(airport, kind, name, lat, lon);
            }
        }
    }
}

fn parse_course_deg(raw: &str) -> Option<u16> {
    let degrees = raw.trim().parse::<f64>().ok()?;
    if !(0.0..=360.0).contains(&degrees) {
        return None;
    }
    Some((degrees.round() as u16) % 360)
}

fn push_runway_end(airport: &mut Airport, name: &str, course_deg: Option<u16>) {
    if name.is_empty() {
        return;
    }
    if let Some(existing) = airport
        .runways
        .iter_mut()
        .find(|existing| existing.name.eq_ignore_ascii_case(name))
    {
        if existing.course_deg.is_none() {
            existing.course_deg = course_deg;
        }
        return;
    }
    airport.runways.push(RunwayEnd {
        name: name.to_ascii_uppercase(),
        course_deg,
    });
}

fn push_threshold(airport: &mut Airport, name: &str, geo: [f64; 2], reciprocal_geo: [f64; 2]) {
    if name.is_empty()
        || geo == reciprocal_geo
        || airport
            .runway_thresholds
            .iter()
            .any(|existing| existing.runway.eq_ignore_ascii_case(name))
    {
        return;
    }
    airport.runway_thresholds.push(RunwayThreshold {
        runway: name.to_ascii_uppercase(),
        lat_deg: geo[1],
        lon_deg: geo[0],
        reciprocal_lat_deg: reciprocal_geo[1],
        reciprocal_lon_deg: reciprocal_geo[0],
        position: airport.projection.project(geo),
        reciprocal_position: airport.projection.project(reciprocal_geo),
    });
}

#[expect(
    clippy::float_cmp,
    reason = "Only coordinates parsed to identical points are duplicate labels."
)]
fn push_label(airport: &mut Airport, kind: LabelKind, name: &str, lat: &str, lon: &str) {
    let Some(geo) = coordinates(lat, lon).filter(|_| !name.is_empty()) else {
        return;
    };
    let position = airport.projection.project(geo);
    let exists = airport.labels.iter().any(|existing| {
        existing.kind == kind && existing.position == position && existing.text.as_ref() == name
    });
    if !exists {
        airport.labels.push(Label {
            text: name.to_owned().into(),
            position,
            kind,
        });
        if kind == LabelKind::Stand {
            airport.stands.push(Stand {
                name: name.to_owned(),
                lat_deg: geo[1],
                lon_deg: geo[0],
                position,
            });
        }
    }
}
