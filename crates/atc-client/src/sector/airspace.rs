use super::{
    geometry::coordinates,
    matches_icao,
    package::{PackageFiles, SectionItem},
    Airport, AirspaceBoundary, LabelKind, SectorError,
};

/// A pre-projected airspace boundary polygon in local airport `[east_m, north_m]` metres.
#[derive(Debug, PartialEq)]
pub struct Zone {
    pub name: String,
    pub vertices: Vec<[f64; 2]>,
    pub closed: bool,
}

pub(super) fn load_airspace_boundaries(
    files: &mut PackageFiles,
    declarations: &[(usize, &str)],
) -> Result<Vec<AirspaceBoundary>, SectorError> {
    let mut boundaries = Vec::new();
    let mut current = None;
    files.visit_section_records(declarations, |item| match item {
        SectionItem::Record(row) => push_boundary_vertex(&mut boundaries, &mut current, row),
        SectionItem::Boundary => finish_boundary(&mut boundaries, current.take()),
    })?;
    finish_boundary(&mut boundaries, current);
    Ok(boundaries)
}

/// Identifies a control zone by a `CTR` name token, such as `BORYSPIL_CTR` or `CTR_UKKG`.
#[must_use]
pub fn is_ctr_boundary(boundary: &AirspaceBoundary) -> bool {
    boundary
        .name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| token.eq_ignore_ascii_case("CTR"))
}

/// Classifies and projects CTR boundaries belonging to `airport` into local metres at load time.
///
/// A CTR belongs to an airport when its name contains the airport's ICAO token (e.g. `CTR_UKKG`)
/// or when the closed zone surrounds the aerodrome center or any of its runway thresholds.
pub(super) fn own_ctr_zones(boundaries: &[AirspaceBoundary], airport: &Airport) -> Vec<Zone> {
    boundaries
        .iter()
        .filter(|boundary| is_ctr_boundary(boundary))
        .filter_map(|boundary| {
            let vertices: Vec<[f64; 2]> = boundary
                .vertices
                .iter()
                .map(|&lon_lat| airport.projection.project(lon_lat))
                .collect();
            let belongs = names_airport(boundary, airport)
                || surrounds_aerodrome(boundary.closed, &vertices, airport);
            belongs.then(|| Zone {
                name: boundary.name.clone(),
                vertices,
                closed: boundary.closed,
            })
        })
        .collect()
}

fn names_airport(boundary: &AirspaceBoundary, airport: &Airport) -> bool {
    boundary
        .name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| !token.is_empty() && matches_icao(airport, token))
}

// A split zone, such as `UZHHOROD_CTR EAST` and `WEST`, can divide the layout at its center.
fn surrounds_aerodrome(closed: bool, projected_vertices: &[[f64; 2]], airport: &Airport) -> bool {
    if !closed {
        return false;
    }
    let [lon, lat] = airport.reference_lon_lat;
    let thresholds = airport
        .labels
        .iter()
        .filter(|label| label.kind == LabelKind::Runway)
        .map(|label| label.position);
    std::iter::once(airport.project_geo(lat, lon))
        .chain(thresholds)
        .any(|point| contains(projected_vertices, point))
}

// Ray casting in the airport frame, which stays valid across the anti-meridian.
fn contains(vertices: &[[f64; 2]], [x, y]: [f64; 2]) -> bool {
    let Some(&mut mut previous) = vertices.last().copied().as_mut() else {
        return false;
    };
    let mut inside = false;
    for &current in vertices {
        if (current[1] > y) != (previous[1] > y)
            && x < (previous[0] - current[0]) * (y - current[1]) / (previous[1] - current[1])
                + current[0]
        {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

fn push_boundary_vertex(
    boundaries: &mut Vec<AirspaceBoundary>,
    current: &mut Option<AirspaceBoundary>,
    record: &str,
) {
    let mut fields = record.split(';').map(str::trim);
    let (Some(_tag), Some(name), Some(lat), Some(lon)) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return;
    };
    let Some(vertex) = coordinates(lat, lon).filter(|_| !name.is_empty()) else {
        return;
    };
    if let Some(boundary) = current
        .as_mut()
        .filter(|boundary| boundary.name.eq_ignore_ascii_case(name))
    {
        boundary.vertices.push(vertex);
        return;
    }
    finish_boundary(boundaries, current.take());
    *current = Some(AirspaceBoundary {
        name: name.to_owned(),
        vertices: vec![vertex],
        closed: false,
    });
}

fn finish_boundary(boundaries: &mut Vec<AirspaceBoundary>, boundary: Option<AirspaceBoundary>) {
    let Some(mut boundary) = boundary else {
        return;
    };
    if boundary.vertices.len() > 3 && boundary.vertices.first() == boundary.vertices.last() {
        boundary.vertices.pop();
        boundary.closed = true;
    }
    // FIR files can repeat a shared boundary, and a manifest can include a file twice.
    if boundary.vertices.len() < 2 || boundaries.contains(&boundary) {
        return;
    }
    boundary.vertices.shrink_to_fit();
    boundaries.push(boundary);
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::sector::{self, Sector};

    const ZONES: &str = concat!(
        "T;ZZBB_CTR;50.10;29.90;\nT;ZZBB_CTR;50.10;30.10;\nT;ZZBB_CTR;49.90;30.10;\nT;ZZBB_CTR;49.90;29.90;\nT;ZZBB_CTR;50.10;29.90;\n",
        "T;CTR_ZZAA;40.00;10.00;\nT;CTR_ZZAA;40.10;10.10;\n",
        "T;FAR_CTR;45.00;20.00;\nT;FAR_CTR;45.10;20.00;\nT;FAR_CTR;45.10;20.10;\nT;FAR_CTR;45.00;20.00;\n",
        "T;ZZBB_TMA;50.50;29.50;\nT;ZZBB_TMA;50.50;30.50;\nT;ZZBB_TMA;49.50;30.50;\nT;ZZBB_TMA;50.50;29.50;\n",
    );

    fn sector_with(artcc_low: Option<&str>) -> (tempfile::TempDir, Sector) {
        let directory = tempfile::tempdir().unwrap();
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        let mut manifest = String::from("[GEO]\nF;zzaa.geo\nF;zzbb.geo\n");
        if let Some(rows) = artcc_low {
            manifest.push_str("[ARTCC LOW]\n");
            manifest.push_str(rows);
        }
        fs::write(directory.path().join("TEST.isc"), manifest).unwrap();
        fs::write(
            include.join("zzaa.geo"),
            "48.00;25.00;48.01;25.00;RUNWAY;\n",
        )
        .unwrap();
        fs::write(
            include.join("zzbb.geo"),
            "50.00;30.00;50.01;30.00;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&directory.path().join("TEST.isc")).unwrap();
        (directory, sector)
    }

    fn own_names<'a>(sector: &'a Sector, icao: &str) -> Vec<&'a str> {
        sector
            .find_airport(icao)
            .unwrap()
            .1
            .ctr_zones
            .iter()
            .map(|zone| zone.name.as_str())
            .collect()
    }

    #[test]
    fn ctr_boundaries_match_the_ctr_name_token_in_any_position_or_case() {
        let boundary = |name: &str| AirspaceBoundary {
            name: name.into(),
            vertices: Vec::new(),
            closed: true,
        };
        for name in [
            "BORYSPIL_CTR",
            "CTR_UKKG",
            "UZHHOROD_CTR EAST",
            "IVANO-FRANKIVS'K_CTR",
            "ctr",
        ] {
            assert!(is_ctr_boundary(&boundary(name)), "{name}");
        }
        for name in ["KYIV_TMA", "ATZ_UKIV", "AFIZ_UKBE", "UKCTRL_ZONE", "VICTR"] {
            assert!(!is_ctr_boundary(&boundary(name)), "{name}");
        }
    }

    #[test]
    fn precomputed_ctr_zones_surround_the_aerodrome_or_name_its_icao() {
        let (_directory, sector) = sector_with(Some(ZONES));
        assert_eq!(own_names(&sector, "ZZBB"), ["ZZBB_CTR"]);
        assert_eq!(own_names(&sector, "ZZAA"), ["CTR_ZZAA"]);
        let zzbb = sector.find_airport("ZZBB").unwrap().1;
        assert_eq!(
            zzbb.ctr_zones[0].vertices[0],
            zzbb.project_geo(50.10, 29.90)
        );
    }

    #[test]
    fn precomputed_ctr_zones_include_both_halves_of_a_zone_split_through_the_runway() {
        let directory = tempfile::tempdir().unwrap();
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        fs::write(
            directory.path().join("TEST.isc"),
            concat!(
                "[GEO]\nF;zzcc.geo\n[RUNWAY]\nZZCC;09;27;0;0;90;270;50.00;29.98;50.00;30.02;\n",
                "[ARTCC LOW]\n",
                "T;ZZCC_CTR WEST;50.10;29.90;\nT;ZZCC_CTR WEST;50.10;30.00;\nT;ZZCC_CTR WEST;49.90;30.00;\nT;ZZCC_CTR WEST;50.10;29.90;\n",
                "T;ZZCC_CTR EAST;50.10;30.00;\nT;ZZCC_CTR EAST;50.10;30.10;\nT;ZZCC_CTR EAST;49.90;30.00;\nT;ZZCC_CTR EAST;50.10;30.00;\n",
            ),
        )
        .unwrap();
        fs::write(
            include.join("zzcc.geo"),
            "50.00;29.98;50.00;30.02;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&directory.path().join("TEST.isc")).unwrap();
        assert_eq!(
            own_names(&sector, "ZZCC"),
            ["ZZCC_CTR WEST", "ZZCC_CTR EAST"]
        );
    }
}
