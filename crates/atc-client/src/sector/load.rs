use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use atc_shared::runway::{RunwayCatalog, RunwayDesignator, RunwayThresholdCoords};

use super::{
    airspace::{load_airspace_boundaries, own_ctr_zones},
    anchors,
    atc::load_atc_positions,
    color::load_colors,
    geometry::{parse_fills, parse_lines},
    layout_icao,
    package::{canonicalize, read_utf8, records, relative_path, PackageFiles},
    procedures::{load_sids, load_vfr_points},
    runways::load_runways_and_stands,
    Airport, AirspaceBoundary, Sector, SectorError,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    Info,
    Define,
    Runway,
    Gates,
    Sid,
    Atc,
    ArtccLow,
    Geo,
    FillColor,
    Other,
}

impl Section {
    fn parse(header: &str) -> Self {
        if header.eq_ignore_ascii_case("[INFO]") {
            Self::Info
        } else if header.eq_ignore_ascii_case("[DEFINE]") {
            Self::Define
        } else if header.eq_ignore_ascii_case("[RUNWAY]") {
            Self::Runway
        } else if header.eq_ignore_ascii_case("[GATES]") {
            Self::Gates
        } else if header.eq_ignore_ascii_case("[SID]") {
            Self::Sid
        } else if header.eq_ignore_ascii_case("[ATC]") {
            Self::Atc
        } else if header.eq_ignore_ascii_case("[ARTCC LOW]") {
            Self::ArtccLow
        } else if header.eq_ignore_ascii_case("[GEO]") {
            Self::Geo
        } else if header.eq_ignore_ascii_case("[FILLCOLOR]") {
            Self::FillColor
        } else {
            Self::Other
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Geometry {
    Linework,
    Fills,
}

struct ScannedManifest<'a> {
    roots: Vec<PathBuf>,
    references: Vec<(Geometry, PathBuf)>,
    definitions: Vec<(usize, &'a str)>,
    runway_records: Vec<(usize, &'a str)>,
    gate_records: Vec<(usize, &'a str)>,
    sid_records: Vec<(usize, &'a str)>,
    atc_records: Vec<(usize, &'a str)>,
    boundary_records: Vec<(usize, &'a str)>,
}

/// Loads a sector manifest and its airport geometry.
///
/// # Errors
///
/// Returns an error if the manifest or a required include is invalid, unreadable,
/// or does not describe any airports.
pub fn load(path: &Path) -> Result<Sector, SectorError> {
    let manifest = read_utf8(path)?;
    let package = canonicalize(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let include = package.join("Include");
    let scanned = scan_manifest(&manifest, path, &include)?;
    let mut files = PackageFiles::new(package, path.to_owned(), scanned.roots);
    let colors = load_colors(&mut files, &scanned.definitions)?;

    let mut airports = load_airports(&mut files, &scanned.references, &colors)?;
    if airports.is_empty() {
        return Err(SectorError::NoAirports(path.to_owned()));
    }

    load_runways_and_stands(
        &mut files,
        &scanned.runway_records,
        &scanned.gate_records,
        &mut airports,
    )?;
    load_sids(&mut files, &scanned.sid_records, &mut airports)?;
    load_vfr_points(&mut files, &mut airports)?;
    let mut atc_positions = load_atc_positions(&mut files, &scanned.atc_records, &airports)?;
    atc_positions.shrink_to_fit();
    let mut airspace_boundaries =
        load_airspace_boundaries(&mut files, &scanned.boundary_records)?;
    airspace_boundaries.shrink_to_fit();

    for airport in &mut airports {
        finalize_airport(airport, &airspace_boundaries);
    }

    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    Ok(Sector {
        identity: files.identity(manifest.as_bytes(), name),
        airports,
        atc_positions,
        airspace_boundaries,
    })
}

fn scan_manifest<'a>(
    manifest: &'a str,
    path: &Path,
    include: &Path,
) -> Result<ScannedManifest<'a>, SectorError> {
    let mut roots = Vec::new();
    let mut references = Vec::new();
    let mut definitions = Vec::new();
    let mut runway_records = Vec::new();
    let mut gate_records = Vec::new();
    let mut sid_records = Vec::new();
    let mut atc_records = Vec::new();
    let mut boundary_records = Vec::new();
    let mut section = Section::None;
    let mut info_rows = 0;

    for (line, record) in records(manifest) {
        if record.starts_with('[') {
            section = Section::parse(record);
            continue;
        }
        match section {
            Section::Info => {
                info_rows += 1;
                if info_rows == 6 {
                    for folder in record
                        .split(';')
                        .map(str::trim)
                        .filter(|folder| !folder.is_empty())
                    {
                        roots.push(include.join(relative_path(folder, path, line)?));
                    }
                }
            }
            Section::Define => definitions.push((line, record)),
            Section::Runway => runway_records.push((line, record)),
            Section::Gates => gate_records.push((line, record)),
            Section::Sid => sid_records.push((line, record)),
            Section::Atc => atc_records.push((line, record)),
            Section::ArtccLow => boundary_records.push((line, record)),
            Section::Geo => {
                push_geometry_reference(Geometry::Linework, record, path, line, &mut references)?;
            }
            Section::FillColor => {
                push_geometry_reference(Geometry::Fills, record, path, line, &mut references)?;
            }
            Section::None | Section::Other => {}
        }
    }
    roots.push(include.to_owned());

    Ok(ScannedManifest {
        roots,
        references,
        definitions,
        runway_records,
        gate_records,
        sid_records,
        atc_records,
        boundary_records,
    })
}

fn push_geometry_reference(
    kind: Geometry,
    record: &str,
    path: &Path,
    line: usize,
    references: &mut Vec<(Geometry, PathBuf)>,
) -> Result<(), SectorError> {
    let Some((tag, reference)) = record.split_once(';') else {
        return Ok(());
    };
    if !tag.trim().eq_ignore_ascii_case("F") {
        return Ok(());
    }
    let relative = relative_path(reference.trim_end_matches(';').trim(), path, line)?;
    let is_airspace = relative
        .iter()
        .next()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("Airspace") || name.eq_ignore_ascii_case("Airspaces")
        });
    let is_dynamic_fill = kind == Geometry::Fills
        && relative
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("fcl"));
    if !is_airspace && !is_dynamic_fill {
        references.push((kind, relative));
    }
    Ok(())
}

fn load_airports(
    files: &mut PackageFiles,
    references: &[(Geometry, PathBuf)],
    colors: &HashMap<String, u32>,
) -> Result<Vec<Airport>, SectorError> {
    let mut airports: Vec<Airport> = Vec::new();
    for (_, reference) in references
        .iter()
        .filter(|(kind, _)| *kind == Geometry::Linework)
    {
        let source = files.resolve_include(reference, false)?;
        let id = airport_id(reference);
        let existing_index = airports.iter().position(|airport| airport.id == id);
        let existing_projection = existing_index.map(|index| airports[index].projection);
        let Some((projection, lines)) =
            parse_lines(&source, files.read(&source)?, existing_projection)?
        else {
            continue;
        };
        if let Some(index) = existing_index {
            airports[index].lines.extend(lines);
        } else {
            // Anchor files belong to the instructor and stay outside the sector identity.
            let (anchors, traffic_patterns) = match anchors::load(
                &files.package().join("anchors"),
                &id,
                layout_icao(&id),
                projection,
            ) {
                Ok(catalog) => (Ok(catalog.anchors), catalog.traffic_patterns),
                Err(error) => (Err(error), Vec::new()),
            };
            airports.push(Airport {
                anchors,
                runway_catalog: RunwayCatalog::default(),
                traffic_patterns,
                id,
                projection,
                reference_lon_lat: projection.origin_lon_lat,
                lines,
                fills: Vec::new(),
                labels: Vec::new(),
                stands: Vec::new(),
                runways: Vec::new(),
                runway_thresholds: Vec::new(),
                sids: Vec::new(),
                vfr_points: Vec::new(),
                ctr_zones: Vec::new(),
            });
        }
    }

    // Regional TFL files can share the FILLCOLOR section with airport surfaces.
    for (_, reference) in references
        .iter()
        .filter(|(kind, _)| *kind == Geometry::Fills)
    {
        let id = airport_id(reference);
        if let Some(airport) = airports.iter_mut().find(|airport| airport.id == id) {
            let source = files.resolve_include(reference, true)?;
            airport.fills.extend(parse_fills(
                &source,
                files.read(&source)?,
                colors,
                airport.projection,
            )?);
        }
    }

    Ok(airports)
}

fn finalize_airport(airport: &mut Airport, airspace_boundaries: &[AirspaceBoundary]) {
    let thresholds: Vec<RunwayThresholdCoords> = airport
        .runway_thresholds
        .iter()
        .filter_map(|threshold| {
            Some(RunwayThresholdCoords {
                designator: RunwayDesignator::parse(&threshold.runway)?,
                threshold: (threshold.lat_deg, threshold.lon_deg),
                reciprocal: (threshold.reciprocal_lat_deg, threshold.reciprocal_lon_deg),
            })
        })
        .collect();
    airport.runway_catalog = match airport.anchors.as_ref() {
        Ok(anchors) => RunwayCatalog::from_anchors_and_thresholds(
            anchors.iter().map(|anchor| &anchor.ground),
            &thresholds,
        ),
        Err(_) => RunwayCatalog::from_anchors_and_thresholds([], &thresholds),
    };
    airport.reference_lon_lat = airport.projection.linework_center(&airport.lines);
    airport.ctr_zones = own_ctr_zones(airspace_boundaries, airport);
    airport.lines.shrink_to_fit();
    airport.fills.shrink_to_fit();
    for fill in &mut airport.fills {
        fill.vertices.shrink_to_fit();
    }
    airport.labels.shrink_to_fit();
    airport.stands.shrink_to_fit();
    airport.runways.shrink_to_fit();
    airport.runway_thresholds.shrink_to_fit();
    airport.sids.shrink_to_fit();
    airport.vfr_points.shrink_to_fit();
    airport.traffic_patterns.shrink_to_fit();
    airport.ctr_zones.shrink_to_fit();
    for zone in &mut airport.ctr_zones {
        zone.vertices.shrink_to_fit();
    }
}

fn airport_id(reference: &Path) -> String {
    reference
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_uppercase()
}
