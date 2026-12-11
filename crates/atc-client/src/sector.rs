//! Local airport linework and static surface polygons from sector packages.

use std::{
    borrow::Cow,
    collections::{btree_map::Entry, BTreeMap, HashMap},
    fmt::Write,
    fs, io,
    path::{Component, Path, PathBuf},
};

use atc_shared::scenario::{
    AnchorLookupError, ResolvedScenario, ScenarioFile, ScenarioValidationError, StandLookupError,
};
use atc_shared::{
    ids::{AtcCallsign, SectorId},
    sector::SectorIdentity,
    session::{fallback_atc_positions, AtcPosition},
    validation::{is_valid_atc_callsign, is_valid_atc_frequency},
    GroundAnchor, TrafficPatternDefinition, VfrReportingPoint,
};
use sha2::{Digest, Sha256};
use thiserror::Error;

mod anchors;

pub use anchors::{Anchor, AnchorFileError};

const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;

#[derive(Debug, Error)]
pub enum ScenarioResolveError {
    #[error("Scenario requires sector {required}, but {open} is open.")]
    SectorMismatch { required: String, open: String },
    #[error("Scenario airport {airport} is missing from {sector}.")]
    MissingAirport { airport: String, sector: String },
    #[error(transparent)]
    Validation(#[from] ScenarioValidationError),
}

#[derive(Debug)]
pub struct Sector {
    pub identity: SectorIdentity,
    pub airports: Vec<Airport>,
    pub atc_positions: Vec<AtcPosition>,
    pub airspace_boundaries: Vec<AirspaceBoundary>,
}

/// A named `[ARTCC LOW]` boundary, such as a CTR, TMA or ATZ.
#[derive(Debug, PartialEq)]
pub struct AirspaceBoundary {
    pub name: String,
    /// `[lon_deg, lat_deg]` vertices. A closed boundary does not repeat its first vertex.
    pub vertices: Vec<[f64; 2]>,
    pub closed: bool,
}

/// A VFR reporting point from the airport's `<icao>.vfi` file.
#[derive(Debug, PartialEq)]
pub struct VfrPoint {
    pub name: String,
    pub lat_deg: f64,
    pub lon_deg: f64,
    /// East and north offsets in metres, relative to the airport origin.
    pub position: [f64; 2],
    pub altitude_ft: Option<u32>,
}

impl Sector {
    /// Locate an airport by ICAO code, preferring an exact ID match over layout-suffixed variants.
    #[must_use]
    pub fn find_airport(&self, icao: &str) -> Option<(usize, &Airport)> {
        let icao = icao.trim();
        if icao.is_empty() {
            return None;
        }
        self.airports
            .iter()
            .enumerate()
            .find(|(_, entry)| entry.id.eq_ignore_ascii_case(icao))
            .or_else(|| {
                self.airports
                    .iter()
                    .enumerate()
                    .find(|(_, entry)| matches_icao(entry, icao))
            })
    }

    /// Resolves a scenario against the sector and its selected exercise airport.
    ///
    /// # Errors
    ///
    /// Returns an error if the scenario does not match the sector or its airport data.
    pub fn resolve_scenario(
        &self,
        scenario: &ScenarioFile,
    ) -> Result<(usize, ResolvedScenario), ScenarioResolveError> {
        let sector = scenario.sector.trim();
        if sector.is_empty() {
            return Err(ScenarioValidationError::EmptySector.into());
        }
        let airport = scenario.airport.trim();
        if airport.is_empty() {
            return Err(ScenarioValidationError::EmptyAirport.into());
        }
        if !sector.eq_ignore_ascii_case(&self.identity.name) {
            return Err(ScenarioResolveError::SectorMismatch {
                required: sector.to_owned(),
                open: self.identity.name.clone(),
            });
        }
        let (index, airport) =
            self.find_airport(airport)
                .ok_or_else(|| ScenarioResolveError::MissingAirport {
                    airport: airport.to_ascii_uppercase(),
                    sector: self.identity.name.clone(),
                })?;
        Ok((
            index,
            scenario.resolve_with_anchors(
                |stand| airport.resolve_stand(stand),
                |anchor| airport.resolve_anchor(anchor),
            )?,
        ))
    }
}

#[derive(Debug)]
pub struct Airport {
    pub id: String,
    /// Projection reference `[lon_deg, lat_deg]` from the airport's first line segment.
    pub origin_lon_lat: [f64; 2],
    /// Aerodrome reference `[lon_deg, lat_deg]` at the center of the linework bounding box.
    pub reference_lon_lat: [f64; 2],
    scale_x: f64,
    pub lines: Vec<Line>,
    pub fills: Vec<Fill>,
    pub labels: Vec<Label>,
    pub stands: Vec<Stand>,
    pub runways: Vec<RunwayEnd>,
    pub runway_thresholds: Vec<RunwayThreshold>,
    pub sids: Vec<SidProcedure>,
    pub vfr_points: Vec<VfrPoint>,
    pub anchors: Result<Vec<Anchor>, AnchorFileError>,
    pub traffic_patterns: Vec<TrafficPatternDefinition>,
}

impl Airport {
    /// Convert this airport's instructor anchor file into the authoritative session catalog.
    ///
    /// # Errors
    ///
    /// Returns the stored catalog error if the airport anchor file could not be loaded.
    pub fn ground_anchors(&self) -> Result<Vec<GroundAnchor>, &AnchorFileError> {
        Ok(self
            .anchors
            .as_ref()?
            .iter()
            .map(Anchor::to_ground_anchor)
            .collect())
    }

    /// Convert this airport's sector VFR points into session-catalog reporting points.
    #[must_use]
    pub fn vfr_reporting_points(&self) -> Vec<VfrReportingPoint> {
        self.vfr_points
            .iter()
            .map(|point| VfrReportingPoint {
                name: point.name.clone(),
                lat_deg: point.lat_deg,
                lon_deg: point.lon_deg,
                altitude_ft: point.altitude_ft,
            })
            .collect()
    }

    #[must_use]
    pub fn project_geo(&self, lat_deg: f64, lon_deg: f64) -> [f64; 2] {
        project_position(self.origin_lon_lat, self.scale_x, [lon_deg, lat_deg])
    }

    /// Looks up the coordinates of a unique stand by name.
    ///
    /// # Errors
    ///
    /// Returns an error if the stand is missing or its name is ambiguous.
    pub fn resolve_stand(&self, name: &str) -> Result<(f64, f64), StandLookupError> {
        let wanted = name.trim();
        if wanted.is_empty() {
            return Err(StandLookupError::NotFound {
                stand: String::new(),
            });
        }
        let mut matches = self
            .stands
            .iter()
            .filter(|entry| entry.name.eq_ignore_ascii_case(wanted));
        let first = matches.next().ok_or_else(|| StandLookupError::NotFound {
            stand: wanted.to_owned(),
        })?;
        let remaining = matches.count();
        if remaining != 0 {
            return Err(StandLookupError::Ambiguous {
                stand: wanted.to_owned(),
                count: remaining + 1,
            });
        }
        Ok((first.lat_deg, first.lon_deg))
    }

    fn resolve_anchor(&self, id: &str) -> Result<(f64, f64), AnchorLookupError> {
        let anchors = self
            .anchors
            .as_ref()
            .map_err(|error| AnchorLookupError::InvalidFile {
                anchor: id.to_owned(),
                message: error.to_string(),
            })?;
        let anchor = anchors
            .iter()
            .find(|anchor| anchor.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| AnchorLookupError::NotFound {
                anchor: id.to_owned(),
            })?;
        Ok((anchor.lat_deg, anchor.lon_deg))
    }
}

#[derive(Debug, PartialEq)]
pub struct Stand {
    pub name: String,
    pub lat_deg: f64,
    pub lon_deg: f64,
    /// East and north offsets in metres, relative to the airport origin.
    pub position: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunwayEnd {
    pub name: String,
    /// Normalized course in `0..=359` degrees when provided by `[RUNWAY]`.
    pub course_deg: Option<u16>,
}

/// A runway end threshold from a `[RUNWAY]` record that has coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct RunwayThreshold {
    pub runway: String,
    /// East and north offsets in metres of this runway end's threshold.
    pub position: [f64; 2],
    /// East and north offsets in metres of the reciprocal runway end's threshold.
    pub reciprocal_position: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidProcedure {
    pub runway: String,
    pub name: String,
    pub exit_fix: String,
}

#[derive(Debug, PartialEq)]
pub struct Label {
    pub text: String,
    /// East and north offsets in metres, relative to the airport origin.
    pub position: [f64; 2],
    pub kind: LabelKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelKind {
    Runway,
    Stand,
}

/// Endpoints and vertices are [east, north] in metres from a local airport origin.
#[derive(Debug)]
pub struct Line {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub color: u32,
    pub runway: bool,
}

#[derive(Debug)]
pub struct Fill {
    pub vertices: Vec<[f64; 2]>,
    pub color: u32,
}

#[derive(Debug, Error)]
pub enum SectorError {
    #[error("Cannot read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("Invalid {record} in {path}, line {line}")]
    InvalidRecord {
        path: PathBuf,
        line: usize,
        record: &'static str,
    },
    #[error("Invalid include path {value:?} in {path}, line {line}")]
    InvalidIncludePath {
        path: PathBuf,
        line: usize,
        value: String,
    },
    #[error("Include path {path} leads outside the sector package")]
    OutsidePackage { path: PathBuf },
    #[error("Missing sector include {reference} in {manifest}")]
    MissingInclude {
        reference: PathBuf,
        manifest: PathBuf,
    },
    #[error("No airport geometry found in {0}")]
    NoAirports(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Geometry {
    Linework,
    Fills,
}

/// Loads a sector manifest and its airport geometry.
///
/// # Errors
///
/// Returns an error if the manifest or a required include is invalid, unreadable,
/// or does not describe any airports.
#[expect(
    clippy::too_many_lines,
    reason = "Keep sector package parsing and construction in load order."
)]
pub fn load(path: &Path) -> Result<Sector, SectorError> {
    let manifest = read_utf8(path)?;
    let package = canonicalize(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut files = PackageFiles {
        package: package.clone(),
        entries: BTreeMap::new(),
    };
    let include = package.join("Include");
    let mut roots = Vec::new();
    let mut references = Vec::new();
    let mut definitions = Vec::new();
    let mut label_records = Vec::new();
    let mut sid_records = Vec::new();
    let mut atc_records = Vec::new();
    let mut boundary_records = Vec::new();
    let mut section = "";
    let mut info_rows = 0;

    for (line, record) in records(&manifest) {
        if record.starts_with('[') {
            section = record;
            continue;
        }
        if section.eq_ignore_ascii_case("[INFO]") {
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
        if section.eq_ignore_ascii_case("[DEFINE]") {
            definitions.push((line, record));
        }
        if section.eq_ignore_ascii_case("[RUNWAY]") {
            label_records.push((LabelKind::Runway, line, record));
        } else if section.eq_ignore_ascii_case("[GATES]") {
            label_records.push((LabelKind::Stand, line, record));
        } else if section.eq_ignore_ascii_case("[SID]") {
            sid_records.push((line, record));
        } else if section.eq_ignore_ascii_case("[ATC]") {
            atc_records.push((line, record));
        } else if section.eq_ignore_ascii_case("[ARTCC LOW]") {
            boundary_records.push((line, record));
        }
        let kind = if section.eq_ignore_ascii_case("[GEO]") {
            Geometry::Linework
        } else if section.eq_ignore_ascii_case("[FILLCOLOR]") {
            Geometry::Fills
        } else {
            continue;
        };
        let Some((tag, reference)) = record.split_once(';') else {
            continue;
        };
        if !tag.trim().eq_ignore_ascii_case("F") {
            continue;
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
    }
    roots.push(include);
    let colors = load_colors(&mut files, &roots, path, definitions)?;

    let mut airports: Vec<Airport> = Vec::new();
    for (_, reference) in references
        .iter()
        .filter(|(kind, _)| *kind == Geometry::Linework)
    {
        let source = resolve_include(&package, &roots, reference, false, path)?;
        let lines = parse_lines(&source, files.read(&source)?)?;
        if lines.is_empty() {
            continue;
        }
        let id = airport_id(reference);
        if let Some(airport) = airports.iter_mut().find(|airport| airport.id == id) {
            airport.lines.extend(lines);
        } else {
            let origin_lon_lat = lines[0].start;
            let scale_x = METRES_PER_DEGREE * origin_lon_lat[1].to_radians().cos();
            // Anchor files belong to the instructor and stay outside the sector identity.
            let (anchors, traffic_patterns) =
                match anchors::load(&package.join("anchors"), &id, layout_icao(&id)) {
                    Ok(catalog) => (Ok(catalog.anchors), catalog.traffic_patterns),
                    Err(error) => (Err(error), Vec::new()),
                };
            airports.push(Airport {
                anchors,
                traffic_patterns,
                id,
                origin_lon_lat,
                reference_lon_lat: origin_lon_lat,
                scale_x,
                lines,
                fills: Vec::new(),
                labels: Vec::new(),
                stands: Vec::new(),
                runways: Vec::new(),
                runway_thresholds: Vec::new(),
                sids: Vec::new(),
                vfr_points: Vec::new(),
            });
        }
    }

    if airports.is_empty() {
        return Err(SectorError::NoAirports(path.to_owned()));
    }
    // Regional TFL files can share the FILLCOLOR section with airport surfaces.
    for (_, reference) in references
        .iter()
        .filter(|(kind, _)| *kind == Geometry::Fills)
    {
        let id = airport_id(reference);
        if let Some(airport) = airports.iter_mut().find(|airport| airport.id == id) {
            let source = resolve_include(&package, &roots, reference, true, path)?;
            airport
                .fills
                .extend(parse_fills(&source, files.read(&source)?, &colors)?);
        }
    }
    load_labels(&mut files, &roots, path, label_records, &mut airports)?;
    load_sids(&mut files, &roots, path, sid_records, &mut airports)?;
    load_vfr_points(&mut files, &roots, path, &mut airports)?;
    let mut atc_positions = load_atc_positions(&mut files, &roots, path, atc_records, &airports)?;
    atc_positions.shrink_to_fit();
    let mut airspace_boundaries =
        load_airspace_boundaries(&mut files, &roots, path, boundary_records)?;
    airspace_boundaries.shrink_to_fit();
    for airport in &mut airports {
        project(airport);
        airport.reference_lon_lat = linework_center(airport);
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

fn load_labels(
    files: &mut PackageFiles,
    roots: &[PathBuf],
    manifest: &Path,
    declarations: Vec<(LabelKind, usize, &str)>,
    airports: &mut [Airport],
) -> Result<(), SectorError> {
    for (kind, line, record) in declarations {
        if let Some(value) = include_reference(record) {
            let reference = relative_path(value, manifest, line)?;
            if let Some(source) = optional_include(&files.package, roots, &reference, manifest)? {
                if let Ok(contents) = files.read(&source) {
                    for (_, row) in records(contents) {
                        attach_labels(airports, kind, row);
                    }
                }
            }
        } else {
            attach_labels(airports, kind, record);
        }
    }

    // The loader discovers ICAO.gts in the include roots even without a GATES entry.
    let mut candidate = String::new();
    for airport in airports {
        let icao = &airport.id;
        for (lowercase_stem, ext) in [
            (true, ".gts"),
            (false, ".gts"),
            (false, ".GTS"),
            (true, ".GTS"),
        ] {
            candidate.clear();
            candidate.push_str(icao);
            if lowercase_stem {
                candidate.make_ascii_lowercase();
            }
            candidate.push_str(ext);
            if let Some(source) =
                optional_include(&files.package, roots, Path::new(&candidate), manifest)?
            {
                if let Ok(contents) = files.read(&source) {
                    for (_, row) in records(contents) {
                        attach_labels(std::slice::from_mut(airport), LabelKind::Stand, row);
                    }
                }
                break;
            }
        }
    }
    Ok(())
}

fn load_sids(
    files: &mut PackageFiles,
    roots: &[PathBuf],
    manifest: &Path,
    declarations: Vec<(usize, &str)>,
    airports: &mut [Airport],
) -> Result<(), SectorError> {
    for (line, record) in declarations {
        if let Some(value) = include_reference(record) {
            let reference = relative_path(value, manifest, line)?;
            if let Some(source) = optional_include(&files.package, roots, &reference, manifest)? {
                if let Ok(contents) = files.read(&source) {
                    for (_, row) in records(contents) {
                        attach_sid(airports, row);
                    }
                }
            }
        } else {
            attach_sid(airports, record);
        }
    }

    // Discover <icao>.sid in the include roots even without a [SID] section,
    // mirroring <icao>.gts discovery and falling back to base ICAO for layout variants.
    let mut candidate = String::new();
    for airport in airports {
        if let Some(source) = discover_airport_file(
            &files.package,
            roots,
            &airport.id,
            [".sid", ".SID"],
            manifest,
            &mut candidate,
        )? {
            if let Ok(contents) = files.read(&source) {
                for (_, row) in records(contents) {
                    attach_sid(std::slice::from_mut(airport), row);
                }
            }
        }
    }
    Ok(())
}

fn load_vfr_points(
    files: &mut PackageFiles,
    roots: &[PathBuf],
    manifest: &Path,
    airports: &mut [Airport],
) -> Result<(), SectorError> {
    let mut candidate = String::new();
    for airport in airports {
        if let Some(source) = discover_airport_file(
            &files.package,
            roots,
            &airport.id,
            [".vfi", ".VFI"],
            manifest,
            &mut candidate,
        )? {
            if let Ok(contents) = files.read(&source) {
                for (_, row) in records(contents) {
                    push_vfr_point(airport, row);
                }
            }
        }
    }
    Ok(())
}

fn push_vfr_point(airport: &mut Airport, record: &str) {
    let mut fields = record.split(';').map(str::trim);
    let (Some(name), Some(altitude), Some(lat), Some(lon)) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return;
    };
    let Some(position) = coordinates(lat, lon).filter(|_| !name.is_empty()) else {
        return;
    };
    airport.vfr_points.push(VfrPoint {
        name: name.to_owned(),
        lat_deg: position[1],
        lon_deg: position[0],
        position,
        altitude_ft: altitude.parse().ok(),
    });
}

fn load_airspace_boundaries(
    files: &mut PackageFiles,
    roots: &[PathBuf],
    manifest: &Path,
    declarations: Vec<(usize, &str)>,
) -> Result<Vec<AirspaceBoundary>, SectorError> {
    let mut boundaries = Vec::new();
    let mut inline = None;
    for (line, record) in declarations {
        let Some(value) = include_reference(record) else {
            push_boundary_vertex(&mut boundaries, &mut inline, record);
            continue;
        };
        finish_boundary(&mut boundaries, inline.take());
        let reference = relative_path(value, manifest, line)?;
        if let Some(source) = optional_include(&files.package, roots, &reference, manifest)? {
            if let Ok(contents) = files.read(&source) {
                let mut current = None;
                for (_, row) in records(contents) {
                    push_boundary_vertex(&mut boundaries, &mut current, row);
                }
                finish_boundary(&mut boundaries, current);
            }
        }
    }
    finish_boundary(&mut boundaries, inline);
    Ok(boundaries)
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

fn load_atc_positions(
    files: &mut PackageFiles,
    roots: &[PathBuf],
    manifest: &Path,
    declarations: Vec<(usize, &str)>,
    airports: &[Airport],
) -> Result<Vec<AtcPosition>, SectorError> {
    let mut positions = Vec::new();
    for (line, record) in declarations {
        if let Some(value) = include_reference(record) {
            let reference = relative_path(value, manifest, line)?;
            if let Some(source) = optional_include(&files.package, roots, &reference, manifest)? {
                if let Ok(contents) = files.read(&source) {
                    for (_, row) in records(contents) {
                        push_atc_position(&mut positions, row);
                    }
                }
            }
        } else {
            push_atc_position(&mut positions, record);
        }
    }

    if positions.is_empty() {
        for airport in airports {
            let base_icao = layout_icao(&airport.id).unwrap_or(airport.id.as_str());
            for fallback in fallback_atc_positions(base_icao) {
                if !positions
                    .iter()
                    .any(|existing| existing.callsign.as_str().eq_ignore_ascii_case(fallback.callsign.as_str()))
                {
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

fn discover_airport_file(
    package: &Path,
    roots: &[PathBuf],
    airport_id: &str,
    [lower_ext, upper_ext]: [&str; 2],
    manifest: &Path,
    candidate: &mut String,
) -> Result<Option<PathBuf>, SectorError> {
    let stems = [Some(airport_id), layout_icao(airport_id)];
    for stem in stems.into_iter().flatten() {
        for (lowercase_stem, ext) in [
            (true, lower_ext),
            (false, lower_ext),
            (false, upper_ext),
            (true, upper_ext),
        ] {
            candidate.clear();
            candidate.push_str(stem);
            if lowercase_stem {
                candidate.make_ascii_lowercase();
            }
            candidate.push_str(ext);
            if let Some(source) =
                optional_include(package, roots, Path::new(candidate.as_str()), manifest)?
            {
                return Ok(Some(source));
            }
        }
    }
    Ok(None)
}

fn include_reference(record: &str) -> Option<&str> {
    record
        .trim_end_matches(';')
        .split_once(';')
        .filter(|(tag, value)| tag.trim().eq_ignore_ascii_case("F") && !value.contains(';'))
        .map(|(_, value)| value.trim())
}

fn optional_include(
    package: &Path,
    roots: &[PathBuf],
    reference: &Path,
    manifest: &Path,
) -> Result<Option<PathBuf>, SectorError> {
    match resolve_include(package, roots, reference, false, manifest) {
        Ok(source) => Ok(Some(source)),
        Err(SectorError::MissingInclude { .. }) => Ok(None),
        Err(error) => Err(error),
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

fn compact_designator(raw: &str) -> Cow<'_, str> {
    if raw.bytes().any(|byte| byte.is_ascii_whitespace()) {
        Cow::Owned(raw.split_ascii_whitespace().collect())
    } else {
        Cow::Borrowed(raw)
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

fn push_threshold(airport: &mut Airport, name: &str, position: [f64; 2], reciprocal: [f64; 2]) {
    if name.is_empty()
        || position == reciprocal
        || airport
            .runway_thresholds
            .iter()
            .any(|existing| existing.runway.eq_ignore_ascii_case(name))
    {
        return;
    }
    airport.runway_thresholds.push(RunwayThreshold {
        runway: name.to_ascii_uppercase(),
        position,
        reciprocal_position: reciprocal,
    });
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

#[must_use]
pub fn matches_icao(airport: &Airport, icao: &str) -> bool {
    if airport.id.eq_ignore_ascii_case(icao) {
        return true;
    }
    // Airport layout variants can append a suffix to the geometry file's ICAO.
    layout_icao(&airport.id).is_some_and(|prefix| prefix.eq_ignore_ascii_case(icao))
}

fn layout_icao(id: &str) -> Option<&str> {
    let (prefix, _) = id.split_once('_')?;
    (prefix.len() == 4 && prefix.bytes().all(|byte| byte.is_ascii_alphabetic())).then_some(prefix)
}

#[expect(
    clippy::float_cmp,
    reason = "Only coordinates parsed to identical points are duplicate labels."
)]
fn push_label(airport: &mut Airport, kind: LabelKind, name: &str, lat: &str, lon: &str) {
    let Some(position) = coordinates(lat, lon).filter(|_| !name.is_empty()) else {
        return;
    };
    let exists = airport.labels.iter().any(|existing| {
        existing.kind == kind && existing.position == position && existing.text == name
    });
    if !exists {
        airport.labels.push(Label {
            text: name.to_owned(),
            position,
            kind,
        });
        if kind == LabelKind::Stand {
            airport.stands.push(Stand {
                name: name.to_owned(),
                lat_deg: position[1],
                lon_deg: position[0],
                position,
            });
        }
    }
}

fn airport_id(reference: &Path) -> String {
    reference
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_uppercase()
}

fn load_colors(
    files: &mut PackageFiles,
    roots: &[PathBuf],
    manifest: &Path,
    definitions: Vec<(usize, &str)>,
) -> Result<HashMap<String, u32>, SectorError> {
    let mut colors = HashMap::new();
    for (line, record) in definitions {
        let (label, value) = color_definition(manifest, line, record)?;
        if label.eq_ignore_ascii_case("F") {
            let reference = relative_path(value, manifest, line)?;
            let source = resolve_include(&files.package, roots, &reference, false, manifest)?;
            for (line, record) in records(files.read(&source)?) {
                let (label, value) = color_definition(&source, line, record)?;
                let color = rgb(value).ok_or_else(|| malformed(&source, line, "DEFINE color"))?;
                colors.insert(label.to_ascii_uppercase(), color);
            }
        } else {
            let color = rgb(value).ok_or_else(|| malformed(manifest, line, "DEFINE color"))?;
            colors.insert(label.to_ascii_uppercase(), color);
        }
    }
    Ok(colors)
}

fn color_definition<'a>(
    path: &Path,
    line: usize,
    record: &'a str,
) -> Result<(&'a str, &'a str), SectorError> {
    record
        .trim_end_matches(';')
        .split_once(';')
        .map(|(label, value)| (label.trim(), value.trim()))
        .ok_or_else(|| malformed(path, line, "DEFINE record"))
}

/// UTF-8 contents of every package file read during load, keyed by package-relative
/// path so the identity depends on content alone, not location or load order.
struct PackageFiles {
    package: PathBuf,
    entries: BTreeMap<PathBuf, String>,
}

impl PackageFiles {
    fn read(&mut self, path: &Path) -> Result<&str, SectorError> {
        let relative =
            path.strip_prefix(&self.package)
                .map_err(|_| SectorError::OutsidePackage {
                    path: path.to_owned(),
                })?;
        match self.entries.entry(relative.to_owned()) {
            Entry::Occupied(entry) => Ok(entry.into_mut().as_str()),
            Entry::Vacant(entry) => {
                let contents = read_utf8(path)?;
                Ok(entry.insert(contents).as_str())
            }
        }
    }

    fn identity(&self, manifest_bytes: &[u8], name: String) -> SectorIdentity {
        let mut hasher = Sha256::new();
        hasher.update(manifest_bytes);
        for (relative, contents) in &self.entries {
            hasher.update(relative.as_os_str().as_encoded_bytes());
            hasher.update([0]);
            hasher.update(contents.as_bytes());
            hasher.update([0]);
        }
        let digest = hasher.finalize();
        let mut sector_id = String::with_capacity("sector-".len() + 16);
        sector_id.push_str("sector-");
        for byte in &digest[..8] {
            let _ = write!(sector_id, "{byte:02x}");
        }
        SectorIdentity {
            sector_id: SectorId::new(sector_id),
            name,
        }
    }
}

fn read_utf8(path: &Path) -> Result<String, SectorError> {
    let bytes = fs::read(path).map_err(|source| SectorError::Read {
        path: path.to_owned(),
        source,
    })?;
    String::from_utf8(bytes).map_err(|_| SectorError::Read {
        path: path.to_owned(),
        source: io::Error::new(
            io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        ),
    })
}

fn canonicalize(path: &Path) -> Result<PathBuf, SectorError> {
    path.canonicalize().map_err(|source| SectorError::Read {
        path: path.to_owned(),
        source,
    })
}

fn records(contents: &str) -> impl Iterator<Item = (usize, &str)> {
    contents
        .trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .filter_map(|(row, line)| {
            let record = line.split("//").next().unwrap_or_default().trim();
            (!record.is_empty() && !record.starts_with(';')).then_some((row + 1, record))
        })
}

fn malformed(path: &Path, line: usize, record: &'static str) -> SectorError {
    SectorError::InvalidRecord {
        path: path.to_owned(),
        line,
        record,
    }
}

fn relative_path(value: &str, manifest: &Path, line: usize) -> Result<PathBuf, SectorError> {
    // A leading slash in a sector reference denotes the include root.
    let normalized: Cow<'_, str> = if value.contains('\\') {
        Cow::Owned(value.replace('\\', "/"))
    } else {
        Cow::Borrowed(value)
    };
    let relative = Path::new(normalized.trim_start_matches('/'));
    if relative.as_os_str().is_empty()
        || normalized.contains([':', '\0'])
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(SectorError::InvalidIncludePath {
            path: manifest.to_owned(),
            line,
            value: value.to_owned(),
        });
    }
    Ok(relative.to_owned())
}

fn resolve_include(
    package: &Path,
    roots: &[PathBuf],
    reference: &Path,
    root_fill_fallback: bool,
    manifest: &Path,
) -> Result<PathBuf, SectorError> {
    let relative = std::iter::once(reference);
    // The loader can discover ICAO-named TFL files at the include root.
    let root_fill = reference
        .file_name()
        .filter(|_| root_fill_fallback)
        .map(Path::new);
    for relative in relative.chain(root_fill) {
        for root in roots {
            let candidate = root.join(relative);
            match canonicalize(&candidate) {
                Ok(path) if path.starts_with(package) => return Ok(path),
                Ok(_) => return Err(SectorError::OutsidePackage { path: candidate }),
                Err(SectorError::Read { source, .. })
                    if source.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Err(SectorError::MissingInclude {
        reference: reference.to_owned(),
        manifest: manifest.to_owned(),
    })
}

fn classify_geo_line(class: &str) -> Option<(u32, bool)> {
    if class.eq_ignore_ascii_case("RUNWAY") {
        Some((0x00e8_e9e5, true))
    } else if class.eq_ignore_ascii_case("TAXIWAY") {
        Some((0x0087_8581, false))
    } else if class.eq_ignore_ascii_case("TAXI_CENTER") {
        Some((0x0065_634b, false))
    } else if class.eq_ignore_ascii_case("APRON")
        || class.eq_ignore_ascii_case("BUILDING")
        || class.eq_ignore_ascii_case("PIER")
        || class.eq_ignore_ascii_case("PARKING")
    {
        Some((0x0074_7674, false))
    } else if class.eq_ignore_ascii_case("STOPBAR") || class.eq_ignore_ascii_case("STOPLINE") {
        Some((0x00d0_be59, false))
    } else {
        None
    }
}

fn parse_lines(path: &Path, contents: &str) -> Result<Vec<Line>, SectorError> {
    let mut lines = Vec::new();
    for (number, record) in records(contents) {
        let mut fields = record.split(';').map(str::trim);
        let (Some(lat1), Some(lon1), Some(lat2), Some(lon2), Some(class)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(malformed(path, number, "GEO line"));
        };
        let Some((color, runway)) = classify_geo_line(class) else {
            continue;
        };
        let error = || malformed(path, number, "GEO coordinate");
        lines.push(Line {
            start: coordinates(lat1, lon1).ok_or_else(error)?,
            end: coordinates(lat2, lon2).ok_or_else(error)?,
            color,
            runway,
        });
    }
    Ok(lines)
}

fn lookup_color(colors: &HashMap<String, u32>, name: &str) -> Option<u32> {
    if name.is_ascii() && name.len() <= 64 {
        let mut buf = [0u8; 64];
        let slice = &mut buf[..name.len()];
        slice.copy_from_slice(name.as_bytes());
        slice.make_ascii_uppercase();
        let key = std::str::from_utf8(slice).ok()?;
        colors.get(key).copied()
    } else {
        colors.get(&name.to_ascii_uppercase()).copied()
    }
}

fn parse_fills(
    path: &Path,
    contents: &str,
    colors: &HashMap<String, u32>,
) -> Result<Vec<Fill>, SectorError> {
    let mut fills = Vec::new();
    let mut current: Option<(usize, Fill)> = None;
    let finish = |current: Option<(usize, Fill)>, fills: &mut Vec<Fill>| {
        if let Some((line, fill)) = current {
            if fill.vertices.len() < 3 {
                return Err(malformed(
                    path,
                    line,
                    "TFL polygon with fewer than three vertices",
                ));
            }
            fills.push(fill);
        }
        Ok(())
    };

    for (number, record) in records(contents) {
        let mut fields = record.trim_end_matches(';').split(';').map(str::trim);
        let f0 = fields.next();
        let f1 = fields.next();
        let f2 = fields.next();
        let f3 = fields.next();
        match (f0, f1, f2, f3) {
            (Some(lat), Some(lon), None, None) => {
                if let Some((_, fill)) = &mut current {
                    fill.vertices.push(
                        coordinates(lat, lon)
                            .ok_or_else(|| malformed(path, number, "TFL coordinate"))?,
                    );
                } else {
                    return Err(malformed(path, number, "TFL vertex without a polygon"));
                }
            }
            (Some(kind), Some(color), Some(_width), Some(_stroke))
                if kind.eq_ignore_ascii_case("STATIC") =>
            {
                finish(current.take(), &mut fills)?;
                current = Some((
                    number,
                    Fill {
                        vertices: Vec::new(),
                        color: rgb(color)
                            .or_else(|| lookup_color(colors, color))
                            .ok_or_else(|| malformed(path, number, "TFL fill color"))?,
                    },
                ));
            }
            _ => return Err(malformed(path, number, "TFL record")),
        }
    }
    finish(current, &mut fills)?;
    Ok(fills)
}

fn rgb(value: &str) -> Option<u32> {
    if let Some(digits) = value.strip_prefix('#') {
        if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        return Some(u32::from_str_radix(digits, 16).ok()? & 0x00FF_FFFF);
    }
    let mut channels = match value.strip_prefix('%') {
        Some(value) => value.split(':'),
        None => value.split(','),
    };
    let red = channels.next()?.trim().parse::<u8>().ok()?;
    let green = channels.next()?.trim().parse::<u8>().ok()?;
    let blue = channels.next()?.trim().parse::<u8>().ok()?;
    channels
        .next()
        .is_none()
        .then(|| u32::from_be_bytes([0, red, green, blue]))
}

fn coordinates(lat: &str, lon: &str) -> Option<[f64; 2]> {
    Some([
        angle(lon, b'E', b'W', 180.0)?,
        angle(lat, b'N', b'S', 90.0)?,
    ])
}

fn angle(value: &str, positive: u8, negative: u8, limit: f64) -> Option<f64> {
    let first = value.as_bytes().first()?.to_ascii_uppercase();
    let degrees = if first == positive || first == negative {
        let digits = &value[1..];
        let (degrees, minutes, seconds) =
            if digits.len() == 10 && digits.bytes().all(|byte| byte.is_ascii_digit()) {
                (
                    digits[..3].parse::<u32>().ok()?,
                    digits[3..5].parse::<u32>().ok()?,
                    f64::from(digits[5..].parse::<u32>().ok()?) / 1000.0,
                )
            } else {
                let mut parts = digits.splitn(3, '.');
                (
                    parts.next()?.parse::<u32>().ok()?,
                    parts.next()?.parse::<u32>().ok()?,
                    parts.next()?.parse::<f64>().ok()?,
                )
            };
        if minutes >= 60 || !(0.0..60.0).contains(&seconds) {
            return None;
        }
        let angle = f64::from(degrees) + f64::from(minutes) / 60.0 + seconds / 3600.0;
        if first == negative {
            -angle
        } else {
            angle
        }
    } else {
        value.parse::<f64>().ok()?
    };
    (-limit..=limit).contains(&degrees).then_some(degrees)
}

/// Converts the center of the projected linework back to degrees, so that the
/// bounding box stays correct for an airport across the anti-meridian.
fn linework_center(airport: &Airport) -> [f64; 2] {
    let mut points = airport.lines.iter().flat_map(|line| [line.start, line.end]);
    let Some(first) = points.next() else {
        return airport.origin_lon_lat;
    };
    let (min, max) = points.fold((first, first), |(min, max), [x, y]| {
        ([min[0].min(x), min[1].min(y)], [max[0].max(x), max[1].max(y)])
    });
    let [lon, lat] = airport.origin_lon_lat;
    [
        (lon + min[0].midpoint(max[0]) / airport.scale_x + 180.0).rem_euclid(360.0) - 180.0,
        lat + min[1].midpoint(max[1]) / METRES_PER_DEGREE,
    ]
}

fn project_position([lon, lat]: [f64; 2], scale_x: f64, [x, y]: [f64; 2]) -> [f64; 2] {
    // shortcut: local metric projection at airport scale, use a regional projection for wider charts.
    let longitude_delta = (x - lon + 180.0).rem_euclid(360.0) - 180.0;
    [longitude_delta * scale_x, (y - lat) * METRES_PER_DEGREE]
}

fn project(airport: &mut Airport) {
    let origin = airport.origin_lon_lat;
    let scale_x = airport.scale_x;
    let project = |position| project_position(origin, scale_x, position);
    for line in &mut airport.lines {
        line.start = project(line.start);
        line.end = project(line.end);
    }
    for fill in &mut airport.fills {
        for point in &mut fill.vertices {
            *point = project(*point);
        }
    }
    for label in &mut airport.labels {
        label.position = project(label.position);
    }
    for stand in &mut airport.stands {
        stand.position = project(stand.position);
    }
    for point in &mut airport.vfr_points {
        point.position = project(point.position);
    }
    for threshold in &mut airport.runway_thresholds {
        threshold.position = project(threshold.position);
        threshold.reciprocal_position = project(threshold.reciprocal_position);
    }
    if let Ok(anchors) = &mut airport.anchors {
        for anchor in anchors {
            anchor.position = project(anchor.position);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn fixture() -> (TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let include = directory.path().join("Include/Fixture/Airports");
        fs::create_dir_all(&include).unwrap();
        let manifest = directory.path().join("coast.isc");
        fs::write(
            &manifest,
            "\u{feff}[INFO]\r\nS033.00.00.000\r\nW071.00.00.000\r\n60\r\n40\r\n0.0\r\nFixture\r\n7.0\r\n\r\n[DEFINE]\r\nF;colors.def;\r\n[GEO]\r\nF;\\Airports\\zzxy.geo\r\n[FILLCOLOR]\r\nF;/Region_TMA.tfl\r\nF;/Airports/zzxy.tfl\r\n",
        )
        .unwrap();
        fs::write(
            include.parent().unwrap().join("colors.def"),
            "GRASS;%39:61:48;\r\n",
        )
        .unwrap();
        fs::write(
            include.join("zzxy.geo"),
            "// Runway and taxiway\r\nS033.00.00.000;W071.00.00.000;-32.999;-71.000;RUNWAY;\r\n-33.000;-71.000;S0330000000;W0705959000;TAXIWAY;\r\n",
        )
        .unwrap();
        fs::write(
            include.join("zzxy.tfl"),
            "STATIC;grass;1;#00273d30;\r\nS033.00.00.000;W071.00.00.000;\r\n-32.999;-71.000;\r\n-32.999;-70.999;\r\n-32.9995;-70.9995;\r\n-33.000;-70.999;\r\n",
        )
        .unwrap();
        (directory, manifest)
    }

    #[test]
    fn project_geo_matches_projected_linework_fills_and_stand_coordinates() {
        let (directory, manifest) = fixture();
        fs::write(
            directory.path().join("Include/Fixture/zzxy.gts"),
            "100;ZZXY;-32.9995;-70.9995;\n",
        )
        .unwrap();
        let sector = load(&manifest).unwrap();
        let airport = &sector.airports[0];

        assert_eq!(airport.origin_lon_lat, [-71.0, -33.0]);
        assert_eq!(airport.project_geo(-33.0, -71.0), airport.lines[0].start);
        assert_eq!(airport.project_geo(-32.999, -71.0), airport.lines[0].end);
        assert_eq!(
            airport.project_geo(-33.0, -70.999),
            airport.fills[0].vertices[4]
        );
        let [stand] = airport.stands.as_slice() else {
            panic!("expected one stand: {:?}", airport.stands);
        };
        assert_eq!(
            stand,
            &Stand {
                name: "100".into(),
                lat_deg: -32.9995,
                lon_deg: -70.9995,
                position: airport.project_geo(-32.9995, -70.9995),
            }
        );
        let stand_label = airport
            .labels
            .iter()
            .find(|label| label.kind == LabelKind::Stand && label.text == "100")
            .unwrap();
        assert_eq!(stand.position, stand_label.position);
    }

    #[test]
    fn resolve_stand_handles_unique_missing_and_ambiguous_stands() {
        let (directory, manifest) = fixture();
        fs::write(
            directory.path().join("Include/Fixture/zzxy.gts"),
            concat!(
                "100;ZZXY;-33.0;-71.0;\n",
                "A1;ZZXY;-32.9995;-70.9995;\n",
                "3;ZZXY;-33.0;-71.0;\n",
                "3;ZZXY;-32.999;-71.0;\n",
            ),
        )
        .unwrap();
        let sector = load(&manifest).unwrap();
        let airport = &sector.airports[0];

        assert_eq!(airport.resolve_stand("100"), Ok((-33.0, -71.0)));
        assert_eq!(airport.resolve_stand(" 100 "), Ok((-33.0, -71.0)));
        assert_eq!(airport.resolve_stand("a1"), Ok((-32.9995, -70.9995)));
        assert_eq!(
            airport.resolve_stand("3"),
            Err(StandLookupError::Ambiguous {
                stand: "3".into(),
                count: 2,
            })
        );
        assert_eq!(
            airport.resolve_stand("999"),
            Err(StandLookupError::NotFound {
                stand: "999".into(),
            })
        );
        assert_eq!(
            airport.resolve_stand("   "),
            Err(StandLookupError::NotFound {
                stand: String::new(),
            })
        );
    }

    #[test]
    fn find_airport_and_resolve_scenario_support_mixed_locations_and_layout_variants() {
        let (directory, manifest) = fixture();
        let include = directory.path().join("Include/Fixture");
        let airport_dir = include.join("Airports");
        let data = fs::read_to_string(&manifest)
            .unwrap()
            .replace("zzxy.", "zzxy_layout.");
        for extension in ["geo", "tfl"] {
            fs::rename(
                airport_dir.join(format!("zzxy.{extension}")),
                airport_dir.join(format!("zzxy_layout.{extension}")),
            )
            .unwrap();
        }
        fs::write(&manifest, data).unwrap();
        fs::write(
            include.join("zzxy_layout.gts"),
            concat!(
                "100;ZZXY;-33.0;-71.0;\n",
                "3;ZZXY;-33.0;-71.0;\n",
                "3;ZZXY;-32.999;-71.0;\n",
            ),
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        let (idx, found) = sector.find_airport("  zzxy  ").unwrap();
        assert_eq!(idx, 0);
        assert_eq!(found.id, "ZZXY_LAYOUT");
        assert!(sector.find_airport("UKBB").is_none());
        assert!(sector.find_airport("   ").is_none());

        let mut scenario = atc_shared::scenario::ScenarioFile::from_toml_str(include_str!(
            "../../../docs/scenarios/ukbb-ground-sample.toml"
        ))
        .unwrap();
        scenario.sector = "coast".into();
        scenario.airport = "zzxy".into();
        // Keep ac_001 (stand-only "100") and ac_004 (explicit lat/lon + duplicate stand "3").
        let mut explicit = scenario.aircraft[3].clone();
        explicit.physical.lat = Some(-32.9995);
        explicit.physical.lon = Some(-70.9995);
        explicit.physical.stand = Some("3".into());
        scenario.aircraft = vec![scenario.aircraft[0].clone(), explicit];

        let (resolved_idx, resolved) = sector.resolve_scenario(&scenario).unwrap();
        assert_eq!(resolved_idx, 0);
        assert_eq!(resolved.airport_icao, "ZZXY");
        assert_eq!(resolved.aircraft.len(), 2);
        assert_eq!(resolved.aircraft[0].physical.lat_deg, -33.0);
        assert_eq!(resolved.aircraft[0].physical.lon_deg, -71.0);
        assert_eq!(
            resolved.aircraft[0].physical.stand_label.as_deref(),
            Some("100")
        );
        assert_eq!(resolved.aircraft[1].physical.lat_deg, -32.9995);
        assert_eq!(resolved.aircraft[1].physical.lon_deg, -70.9995);
        assert_eq!(
            resolved.aircraft[1].physical.stand_label.as_deref(),
            Some("3")
        );
        let stand_100 = found.stands.iter().find(|s| s.name == "100").unwrap();
        assert_eq!(
            found.project_geo(
                resolved.aircraft[0].physical.lat_deg,
                resolved.aircraft[0].physical.lon_deg
            ),
            stand_100.position
        );

        let mut empty_sector = scenario.clone();
        empty_sector.sector = "  ".into();
        assert!(matches!(
            sector.resolve_scenario(&empty_sector),
            Err(ScenarioResolveError::Validation(
                ScenarioValidationError::EmptySector
            ))
        ));

        let mut empty_airport = scenario.clone();
        empty_airport.airport = "  ".into();
        assert!(matches!(
            sector.resolve_scenario(&empty_airport),
            Err(ScenarioResolveError::Validation(
                ScenarioValidationError::EmptyAirport
            ))
        ));

        let mut missing_airport = scenario;
        missing_airport.airport = "ukbb".into();
        assert!(matches!(
            sector.resolve_scenario(&missing_airport),
            Err(ScenarioResolveError::MissingAirport { ref airport, .. }) if airport == "UKBB"
        ));
    }

    #[test]
    fn find_airport_prefers_exact_icao_over_layout_variant() {
        let (directory, manifest) = fixture();
        let include = directory.path().join("Include/Fixture");
        let airport_dir = include.join("Airports");
        fs::copy(
            airport_dir.join("zzxy.geo"),
            airport_dir.join("zzxy_layout.geo"),
        )
        .unwrap();
        let data = fs::read_to_string(&manifest).unwrap().replace(
            "F;\\Airports\\zzxy.geo",
            "F;\\Airports\\zzxy_layout.geo\r\nF;\\Airports\\zzxy.geo",
        );
        fs::write(&manifest, data).unwrap();

        let sector = load(&manifest).unwrap();
        assert_eq!(sector.airports[0].id, "ZZXY_LAYOUT");
        assert_eq!(sector.airports[1].id, "ZZXY");
        let (idx, found) = sector.find_airport("zzxy").unwrap();
        assert_eq!(idx, 1);
        assert_eq!(found.id, "ZZXY");
    }

    #[test]
    fn scenario_resolves_only_unique_stands_in_the_matching_airport() {
        let (directory, manifest) = fixture();
        fs::write(
            directory.path().join("Include/Fixture/zzxy.gts"),
            "Stand A;ZZXY;-33.0;-71.0;\nStand B;ZZXY;-33.0;-71.0;\nStand B;ZZXY;-33.0;-71.01;\n",
        )
        .unwrap();
        let sector = load(&manifest).unwrap();
        let mut scenario = atc_shared::scenario::ScenarioFile::from_toml_str(include_str!(
            "../../../docs/scenarios/ukbb-ground-sample.toml"
        ))
        .unwrap();
        scenario.sector = "COAST".into();
        scenario.airport = "zzxy".into();
        scenario.aircraft.truncate(1);
        scenario.aircraft[0].physical.stand = Some("stand a".into());
        let (index, resolved) = sector.resolve_scenario(&scenario).unwrap();
        assert_eq!(sector.airports[index].id, "ZZXY");
        assert_eq!(resolved.aircraft[0].physical.lat_deg, -33.0);
        assert_eq!(resolved.aircraft[0].physical.lon_deg, -71.0);
        let physical = &resolved.aircraft[0].physical;
        let airport = &sector.airports[index];
        let stand = airport
            .labels
            .iter()
            .find(|label| label.text == "Stand A")
            .unwrap();
        assert_eq!(
            airport.project_geo(physical.lat_deg, physical.lon_deg),
            stand.position
        );

        scenario.aircraft[0].physical.stand = Some("Stand B".into());
        assert!(sector
            .resolve_scenario(&scenario)
            .unwrap_err()
            .to_string()
            .contains("ambiguous"));
        scenario.aircraft[0].physical.stand = Some("Unknown".into());
        assert!(sector
            .resolve_scenario(&scenario)
            .unwrap_err()
            .to_string()
            .contains("was not found"));
        scenario.airport = "UKBB".into();
        assert!(sector
            .resolve_scenario(&scenario)
            .unwrap_err()
            .to_string()
            .contains("airport UKBB"));
        scenario.sector = "UKBU".into();
        assert!(sector
            .resolve_scenario(&scenario)
            .unwrap_err()
            .to_string()
            .contains("requires sector UKBU"));
    }

    #[test]
    fn loads_local_airport_with_aligned_linework_and_concave_fill() {
        let (_directory, manifest) = fixture();
        let sector = load(&manifest).unwrap();
        let [airport] = sector.airports.as_slice() else {
            panic!("expected one airport: {sector:?}")
        };
        let [runway, taxiway] = airport.lines.as_slice() else {
            panic!("expected two lines: {:?}", airport.lines)
        };
        let [fill] = airport.fills.as_slice() else {
            panic!("expected one fill: {:?}", airport.fills)
        };

        assert_eq!(airport.id, "ZZXY");
        assert!(runway.runway);
        assert!(!taxiway.runway);
        assert_eq!(runway.start, [0.0, 0.0]);
        assert!(runway.end[1] > 100.0);
        assert!(taxiway.end[0] > 20.0);
        assert_eq!(fill.vertices.len(), 5);
        assert_eq!(fill.vertices[0], runway.start);
        assert_eq!(fill.vertices[1], runway.end);
        assert_eq!(fill.color, 0x27_3d_30);
    }

    #[test]
    fn loads_runway_thresholds_and_stands_in_the_same_coordinates_as_linework() {
        let (directory, manifest) = fixture();
        let include = directory.path().join("Include/Fixture");
        let mut data = fs::read_to_string(&manifest)
            .unwrap()
            .replace("zzxy.", "zzxy_layout.");
        let airport_dir = include.join("Airports");
        for extension in ["geo", "tfl"] {
            fs::rename(
                airport_dir.join(format!("zzxy.{extension}")),
                airport_dir.join(format!("zzxy_layout.{extension}")),
            )
            .unwrap();
        }
        data.push_str(concat!(
            "[RUNWAY]\r\nF;/thresholds.rwy\r\nF;/unavailable.rwy\r\n",
            "ZZXY;03;21;0;0;030;210;-33;-71;-32.999;-71;\r\n",
            "[GATES]\r\nF;ZZXY_LAYOUT.GTS\r\nF;zzxy;-33;-70.999;H;\r\n",
        ));
        fs::write(&manifest, data).unwrap();
        fs::write(
            include.join("thresholds.rwy"),
            "zzxy;01 L;19 R;0;0;010;190;-33;-71;-32.999;-71;\r\n",
        )
        .unwrap();
        fs::write(
            include.join("ZZXY_LAYOUT.GTS"),
            "3;ZZXY;-33;-71;\r\n3;ZZXY;-32.999;-71;\r\n",
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        let airport = &sector.airports[0];
        assert_eq!(airport.id, "ZZXY_LAYOUT");
        let labels: Vec<_> = airport
            .labels
            .iter()
            .map(|label| (label.text.as_str(), label.kind, label.position))
            .collect();
        let line = &airport.lines[0];
        assert_eq!(labels.len(), 7);
        assert!(labels.contains(&("01L", LabelKind::Runway, line.start)));
        assert!(labels.contains(&("19R", LabelKind::Runway, line.end)));
        assert!(labels.contains(&("03", LabelKind::Runway, line.start)));
        assert!(labels.contains(&("21", LabelKind::Runway, line.end)));
        assert!(labels.contains(&("3", LabelKind::Stand, line.start)));
        assert!(labels.contains(&("3", LabelKind::Stand, line.end)));
        assert!(labels.contains(&("F", LabelKind::Stand, airport.fills[0].vertices[4])));
    }

    #[test]
    fn names_missing_include_and_rejects_paths_outside_package() {
        let (directory, manifest) = fixture();
        fs::remove_file(directory.path().join("Include/Fixture/Airports/zzxy.geo")).unwrap();

        let error = load(&manifest).unwrap_err().to_string();
        assert!(error.contains("Airports/zzxy.geo"), "{error}");

        fs::write(&manifest, "[GEO]\nF;/../zzxy.geo\n").unwrap();
        let error = load(&manifest).unwrap_err().to_string();
        assert!(
            error.contains("include path") && error.contains(".."),
            "{error}"
        );
    }

    #[test]
    fn unreadable_optional_stand_file_does_not_hide_airport_geometry() {
        let (directory, manifest) = fixture();
        let stands = directory.path().join("Include/Fixture/zzxy.gts");
        fs::write(&stands, [0xFF, 0xFE]).unwrap();

        let sector = load(&manifest).unwrap();
        assert_eq!(sector.airports[0].id, "ZZXY");
        assert!(!sector.airports[0].lines.is_empty());
    }

    fn multi_airport_fixture() -> (TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let include = directory.path().join("Include/Artificial");
        let airports = include.join("Airports");
        fs::create_dir_all(&airports).unwrap();
        let manifest = directory.path().join("artificial.isc");
        fs::write(
            &manifest,
            concat!(
                "[INFO]\r\n",
                "N050.00.00.000\r\n",
                "E010.00.00.000\r\n",
                "60\r\n",
                "40\r\n",
                "0.0\r\n",
                "Artificial\r\n",
                "7.0\r\n",
                "\r\n",
                "[DEFINE]\r\n",
                "F;colors.def;\r\n",
                "[GEO]\r\n",
                "F;\\Airspace\\fir.geo\r\n",
                "F;\\Airports\\zzaa.geo\r\n",
                "F;\\Airports\\zzbb.geo\r\n",
                "[FILLCOLOR]\r\n",
                "F;/Airports/dynamic.fcl\r\n",
                "F;/Airports/zzbb.tfl\r\n",
                "[RUNWAY]\r\n",
                "F;/thresholds.rwy\r\n",
            ),
        )
        .unwrap();
        fs::write(include.join("colors.def"), "GRASS;%39:61:48;\r\n").unwrap();
        fs::write(
            airports.join("zzaa.geo"),
            "N051.00.00.000;E011.00.00.000;N051.01.00.000;E011.00.00.000;RUNWAY;\r\n",
        )
        .unwrap();
        // Eastern runway (36R/18L) at E010°00'00", western runway (36L/18R) ~1.4 km west at E009°58'48".
        fs::write(
            airports.join("zzbb.geo"),
            concat!(
                "N050.00.00.000;E010.00.00.000;N050.01.12.000;E010.00.00.000;RUNWAY;\r\n",
                "N050.00.00.000;E010.00.02.000;N050.01.12.000;E010.00.02.000;RUNWAY;\r\n",
                "N0500000000;E0095848000;N0500112000;E0095848000;RUNWAY;\r\n",
                "N0500000000;E0095850000;N0500112000;E0095850000;RUNWAY;\r\n",
                "N050.00.36.000;E009.58.48.000;N050.00.36.000;E010.00.00.000;TAXIWAY;\r\n",
            ),
        )
        .unwrap();
        // Placed directly under the include root to cover root-level TFL fallback resolution.
        fs::write(
            include.join("zzbb.tfl"),
            concat!(
                "STATIC;GRASS;1;#00273d30;\r\n",
                "N050.00.00.000;E009.58.48.000;\r\n",
                "N050.01.12.000;E009.58.48.000;\r\n",
                "N050.01.12.000;E010.00.00.000;\r\n",
                "N050.00.00.000;E010.00.00.000;\r\n",
            ),
        )
        .unwrap();
        fs::write(
            include.join("thresholds.rwy"),
            concat!(
                "ZZBB;36R;18L;0;0;360;180;N050.00.00.000;E010.00.00.000;N050.01.12.000;E010.00.00.000;\r\n",
                "ZZBB;36L;18R;0;0;360;180;N050.00.00.000;E009.58.48.000;N050.01.12.000;E009.58.48.000;\r\n",
            ),
        )
        .unwrap();
        // Auto-discovered without a [GATES] section in the manifest.
        fs::write(
            include.join("zzbb.gts"),
            "100;ZZBB;N050.00.36.000;E009.59.24.000;\r\n",
        )
        .unwrap();
        (directory, manifest)
    }

    #[test]
    fn loads_parallel_runways_with_northern_eastern_projection() {
        let (_directory, manifest) = multi_airport_fixture();
        let sector = load(&manifest).unwrap();
        assert_eq!(sector.airports.len(), 2);
        let airport = sector
            .airports
            .iter()
            .find(|airport| airport.id == "ZZBB")
            .unwrap();
        let runway_count = |x: std::ops::Range<f64>| {
            airport
                .lines
                .iter()
                .filter(|line| line.runway && x.contains(&line.start[0]))
                .count()
        };
        // The western runway is more than a kilometre west of the eastern one.
        assert_eq!(runway_count(-2_000.0..-1_000.0), 2);
        assert_eq!(runway_count(-30.0..300.0), 2);

        let threshold = |number: &str| {
            airport
                .labels
                .iter()
                .find(|label| label.kind == LabelKind::Runway && label.text == number)
                .unwrap()
                .position
        };
        assert!(threshold("36L")[0] < threshold("36R")[0]);
        assert!(threshold("18R")[0] < threshold("18L")[0]);
        assert!(threshold("18L")[1] > threshold("36R")[1]);
        assert!(threshold("18R")[1] > threshold("36L")[1]);
    }

    #[test]
    fn loads_anchors_for_their_own_airport_in_the_same_projection_as_stands() {
        let (directory, manifest) = multi_airport_fixture();
        let original = load(&manifest).unwrap();
        let anchors = directory.path().join("anchors");
        fs::create_dir(&anchors).unwrap();
        fs::write(
            anchors.join("ZZBB.toml"),
            concat!(
                "[[anchors]]\nid = \"STAND-100\"\nlat = 50.01\nlon = 9.99\n",
                "speed_class = \"main\"\ncapabilities = [\"TAXI\", \"PUSHBACK_FACING_360\"]\n",
            ),
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        assert_eq!(sector.identity, original.identity);
        let airport = sector
            .airports
            .iter()
            .find(|airport| airport.id == "ZZBB")
            .unwrap();
        let stand = airport
            .labels
            .iter()
            .find(|label| label.text == "100")
            .unwrap();
        let points = airport.anchors.as_ref().unwrap();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].id, "STAND-100");
        assert_eq!(points[0].speed_class, atc_shared::AnchorSpeedClass::Main);
        assert_eq!(
            points[0].capabilities,
            [
                atc_shared::AnchorCapability::Taxi,
                atc_shared::AnchorCapability::PushbackFacing(0),
            ]
        );
        let catalog = airport.ground_anchors().unwrap();
        assert_eq!(catalog[0].lat_deg, 50.01);
        assert_eq!(catalog[0].lon_deg, 9.99);
        assert_eq!(catalog[0].speed_class, atc_shared::AnchorSpeedClass::Main);
        assert_eq!(catalog[0].capabilities, points[0].capabilities);
        assert!((points[0].position[0] - stand.position[0]).abs() < 1e-6);
        assert!((points[0].position[1] - stand.position[1]).abs() < 1e-6);
        let other = sector
            .airports
            .iter()
            .find(|airport| airport.id == "ZZAA")
            .unwrap();
        assert!(other.anchors.as_ref().unwrap().is_empty());
    }

    #[test]
    fn scenario_anchor_resolves_to_the_exact_position_drawn_on_the_map() {
        let (directory, manifest) = multi_airport_fixture();
        let layout = directory.path().join("Include/Artificial/Airports");
        fs::rename(layout.join("zzbb.geo"), layout.join("zzbb_layout.geo")).unwrap();
        let data = fs::read_to_string(&manifest)
            .unwrap()
            .replace("zzbb.geo", "zzbb_layout.geo");
        fs::write(&manifest, data).unwrap();
        let anchors = directory.path().join("anchors");
        fs::create_dir(&anchors).unwrap();
        fs::write(
            anchors.join("ZZBB.toml"),
            "[[anchors]]\nid = \"HOLD-A\"\nlat = 50.01\nlon = 9.99\n",
        )
        .unwrap();
        let sector = load(&manifest).unwrap();
        let sample = include_str!("../../../docs/scenarios/ukbb-ground-sample.toml");
        let mut scenario = ScenarioFile::from_toml_str(
            &sample
                .replace("stand = \"100\"", "anchor = \" hold-a \"")
                .replace("sector = \"UKBU\"", "sector = \"Artificial\"")
                .replace("airport = \"UKBB\"", "airport = \"ZZBB\""),
        )
        .unwrap();
        scenario.aircraft.truncate(1);

        let (index, resolved) = sector.resolve_scenario(&scenario).unwrap();
        let airport = &sector.airports[index];
        let physical = &resolved.aircraft[0].physical;
        assert_eq!((physical.lat_deg, physical.lon_deg), (50.01, 9.99));
        assert_eq!(
            airport.project_geo(physical.lat_deg, physical.lon_deg),
            airport.anchors.as_ref().unwrap()[0].position
        );

        scenario.airport = "ZZAA".into();
        assert!(matches!(
            sector.resolve_scenario(&scenario),
            Err(ScenarioResolveError::Validation(
                ScenarioValidationError::AnchorLookup {
                    source: AnchorLookupError::NotFound { .. },
                    ..
                }
            ))
        ));
    }

    #[test]
    fn invalid_anchor_file_leaves_the_airport_map_available() {
        let (directory, manifest) = multi_airport_fixture();
        let anchors = directory.path().join("anchors");
        fs::create_dir(&anchors).unwrap();
        for (data, expected) in [
            (
                "[[anchors]]\nid = \"HOLD-A\"\nlat = 95.0\nlon = 0.0\n",
                "WGS84",
            ),
            (
                concat!(
                    "[[anchors]]\nid = \"HOLD-A\"\nlat = 50.0\nlon = 10.0\n",
                    "[[anchors]]\nid = \"hold-a\"\nlat = 50.0\nlon = 10.0\n",
                ),
                "unique ID",
            ),
            ("[[anchors]", "Cannot parse"),
        ] {
            fs::write(anchors.join("ZZBB.toml"), data).unwrap();
            let sector = load(&manifest).unwrap();
            let airport = sector
                .airports
                .iter()
                .find(|airport| airport.id == "ZZBB")
                .unwrap();
            assert!(!airport.lines.is_empty());
            let error = airport.anchors.as_ref().unwrap_err().to_string();
            assert!(
                error.contains("ZZBB.toml") && error.contains(expected),
                "{error}"
            );
        }
    }

    #[test]
    fn discovers_root_fills_and_stand_files_without_gates_section() {
        let (_directory, manifest) = multi_airport_fixture();
        let sector = load(&manifest).unwrap();
        let zzbb = sector
            .airports
            .iter()
            .find(|airport| airport.id == "ZZBB")
            .unwrap();
        let zzaa = sector
            .airports
            .iter()
            .find(|airport| airport.id == "ZZAA")
            .unwrap();

        assert!(zzbb.fills.iter().any(|fill| fill.color == 0x27_3d_30));
        assert!(zzbb
            .labels
            .iter()
            .any(|label| label.kind == LabelKind::Stand && label.text == "100"));
        assert_eq!(
            zzaa.labels.len(),
            0,
            "labels from the other include root must stay with its airport"
        );
    }

    #[test]
    fn identity_is_preserved_when_package_moves_directories() {
        let (_first, first_manifest) = fixture();
        let (_second, second_manifest) = fixture();
        let first = load(&first_manifest).unwrap();
        let second = load(&second_manifest).unwrap();
        assert_eq!(first.identity, second.identity);
        assert_eq!(first.identity.name, "coast");
        assert!(first.identity.sector_id.as_str().starts_with("sector-"));
    }

    #[test]
    fn editing_a_coordinate_changes_the_identity() {
        let (directory, manifest) = fixture();
        let before = load(&manifest).unwrap().identity;
        let geo = directory.path().join("Include/Fixture/Airports/zzxy.geo");
        let data = fs::read_to_string(&geo).unwrap();
        fs::write(&geo, data.replacen("-32.999", "-32.998", 1)).unwrap();

        let after = load(&manifest).unwrap().identity;
        assert_ne!(before.sector_id, after.sector_id);
        assert_eq!(before.name, after.name);
    }

    #[test]
    fn different_packages_have_different_identities() {
        let (_first, first_manifest) = fixture();
        let (second, second_manifest) = fixture();
        let airports = second.path().join("Include/Fixture/Airports");
        for extension in ["geo", "tfl"] {
            fs::rename(
                airports.join(format!("zzxy.{extension}")),
                airports.join(format!("zzyy.{extension}")),
            )
            .unwrap();
        }
        let data = fs::read_to_string(&second_manifest)
            .unwrap()
            .replace("zzxy", "zzyy");
        fs::write(&second_manifest, data).unwrap();

        let first = load(&first_manifest).unwrap();
        let other = load(&second_manifest).unwrap();
        assert_ne!(first.identity.sector_id, other.identity.sector_id);
    }

    #[test]
    fn loads_arbitrary_sector_with_multiple_roots_long_and_unicode_colors_and_duplicate_includes() {
        let directory = tempfile::tempdir().unwrap();
        let root_a = directory.path().join("Include/Pacific/Airports");
        let root_b = directory.path().join("Include/Shared");
        fs::create_dir_all(&root_a).unwrap();
        fs::create_dir_all(&root_b).unwrap();

        let long_color =
            "VERY_LONG_CUSTOM_SURFACE_COLOR_NAME_EXCEEDING_SIXTY_FOUR_ASCII_BYTES_1234";
        assert!(long_color.len() > 64);

        let manifest = directory.path().join("nzzz.isc");
        fs::write(
            &manifest,
            format!(
                concat!(
                    "[INFO]\n",
                    "S037.00.00.000\n",
                    "E174.47.00.000\n",
                    "60\n",
                    "40\n",
                    "0.0\n",
                    "Pacific;Shared\n",
                    "7.0\n\n",
                    "[DEFINE]\n",
                    "{long_color};12,34,56;\n",
                    "GRÜN;%65:66:67;\n",
                    "[GEO]\n",
                    "F;/Airports/nzaa.geo\n",
                    "F;/Airports/nzaa.geo\n",
                    "[FILLCOLOR]\n",
                    "F;/nzaa.tfl\n",
                    "[RUNWAY]\n",
                    "NZAA;05 R;23 L;0;0;050;230;-37.008;174.791;-37.001;174.812;extra_col;\n",
                    "[GATES]\n",
                    "A1;NZAA;-37.005;174.795;extra_col;\n",
                ),
                long_color = long_color,
            ),
        )
        .unwrap();
        fs::write(
            root_a.join("nzaa.geo"),
            concat!(
                "-37.008;174.791;-37.001;174.812;runway;trailing;\n",
                "-37.007;174.792;-37.006;174.793;Stopbar;\n",
                "-37.007;174.792;-37.006;174.793;UNKNOWN_CLASS;\n",
            ),
        )
        .unwrap();
        fs::write(
            root_b.join("nzaa.tfl"),
            format!(
                concat!(
                    "static;{long_color_lower};1;#000000;extra_field;\n",
                    "-37.008;174.791;\n",
                    "-37.001;174.812;\n",
                    "-37.005;174.800;\n",
                    "STATIC;GRÜN;1;#000000;\n",
                    "-37.008;174.791;\n",
                    "-37.005;174.795;\n",
                    "-37.004;174.800;\n",
                ),
                long_color_lower = long_color.to_ascii_lowercase(),
            ),
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        assert_eq!(sector.identity.name, "nzzz");
        assert!(sector.identity.sector_id.as_str().starts_with("sector-"));
        assert_eq!(
            sector.identity.sector_id.as_str().len(),
            "sector-".len() + 16
        );
        assert_eq!(sector.airports.len(), 1);

        let nzaa = &sector.airports[0];
        assert_eq!(nzaa.id, "NZAA");
        // Included twice, both parsed via PackageFiles cache without re-reading disk.
        assert_eq!(nzaa.lines.len(), 4);
        assert_eq!(nzaa.fills.len(), 2);
        assert_eq!(nzaa.fills[0].color, 0x000c_2238);
        assert_eq!(nzaa.fills[1].color, 0x0041_4243);
        assert!(nzaa
            .labels
            .iter()
            .any(|l| l.kind == LabelKind::Runway && l.text == "05R"));
        assert!(nzaa
            .labels
            .iter()
            .any(|l| l.kind == LabelKind::Runway && l.text == "23L"));
        assert!(nzaa
            .labels
            .iter()
            .any(|l| l.kind == LabelKind::Stand && l.text == "A1"));
    }

    #[test]
    fn parses_structured_runway_courses_normalizes_and_deduplicates() {
        let (directory, manifest) = multi_airport_fixture();
        let include = directory.path().join("Include/Artificial");
        fs::write(
            include.join("thresholds.rwy"),
            concat!(
                "ZZBB;18L;36R;410;422;183;003;N050.01.12.000;E010.00.00.000;N050.00.00.000;E010.00.00.000;\r\n",
                // Duplicate 18l/36r in lowercase should be deduplicated cleanly.
                "zzbb;18 l;36 r;410;422;183;003;N050.01.12.000;E010.00.00.000;N050.00.00.000;E010.00.00.000;\r\n",
                // Decimal courses and 360 normalization.
                "ZZBB;18R;36L;419;404;182.6;360.0;N050.01.12.000;E009.58.48.000;N050.00.00.000;E009.58.48.000;\r\n",
                // Missing course first, then backfilled by a later row; invalid course stays None.
                "ZZAA;08;26;454;473;;bad;N051.00.00.000;E011.00.00.000;N051.01.00.000;E011.00.00.000;\r\n",
                "ZZAA;08;26;454;473;90.0;400;N051.00.00.000;E011.00.00.000;N051.01.00.000;E011.00.00.000;\r\n",
                // Single-ended helipad row with empty reciprocal name and course.
                "ZZAA;HELI;;7;;237;;N051.00.30.000;E011.00.00.000;N051.00.30.000;E011.00.00.000;\r\n",
            ),
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        let zzbb = sector.find_airport("ZZBB").unwrap().1;
        assert_eq!(
            zzbb.runways,
            vec![
                RunwayEnd {
                    name: "18L".into(),
                    course_deg: Some(183),
                },
                RunwayEnd {
                    name: "36R".into(),
                    course_deg: Some(3),
                },
                RunwayEnd {
                    name: "18R".into(),
                    course_deg: Some(183),
                },
                RunwayEnd {
                    name: "36L".into(),
                    course_deg: Some(0),
                },
            ]
        );
        assert!(zzbb
            .labels
            .iter()
            .any(|label| label.kind == LabelKind::Runway && label.text == "36R"));

        let zzaa = sector.find_airport("ZZAA").unwrap().1;
        assert_eq!(
            zzaa.runways,
            vec![
                RunwayEnd {
                    name: "08".into(),
                    course_deg: Some(90),
                },
                RunwayEnd {
                    name: "26".into(),
                    course_deg: None,
                },
                RunwayEnd {
                    name: "HELI".into(),
                    course_deg: Some(237),
                },
            ]
        );
    }

    #[test]
    fn parses_auto_discovered_and_explicit_sid_files_deduplicates_and_updates_identity() {
        let (directory, manifest) = multi_airport_fixture();
        let include = directory.path().join("Include/Artificial");
        let procedures = include.join("Procedures");
        fs::create_dir_all(&procedures).unwrap();

        // Auto-discovered ukbb.sid-style file (5-field headers + waypoint rows).
        fs::write(
            include.join("zzbb.sid"),
            concat!(
                "ZZBB;36R;BASO1R;BASOR;BASOR;\r\n",
                "BB710;BB710;3940;\r\n",
                "BBN03;BBN03;;\r\n",
                "BASOR;BASOR;8040;\r\n",
                "\r\n",
                "ZZBB;36R;KAFE1R;KAFEL;KAFEL;\r\n",
                "KAFEL;KAFEL;12000;\r\n",
                // Duplicate in different case must be deduplicated.
                "zzbb;36 r;baso1r;BASOR;BASOR;\r\n",
                // Entry belonging to another airport in the same file is ignored for ZZBB.
                "ZZAA;08;OTHER1A;FIXA;FIXA;\r\n",
            ),
        )
        .unwrap();

        // Explicit [SID] include using ukdd.sid-style comments + 8-field headers + missing include.
        fs::write(
            procedures.join("zzaa_extra.sid"),
            concat!(
                "//BULIG 1K\r\n",
                "ZZAA;08;BULIG1K;BULIG;BULIG;\r\n",
                "BULIG;BULIG;9020+;\r\n",
                "\r\n",
                "//BULIG 1W\r\n",
                "ZZAA;08;BULIG1W;BULIG;BULIG;0;;1;\r\n",
                "N051.00.00.000;E011.00.00.000;\r\n",
                "DD510;DD510;2460+;\r\n",
                "DD530;DD530;\r\n",
                "BULIG;BULIG;9020+;\r\n",
            ),
        )
        .unwrap();

        // Pure auto-discovery without a [SID] section loads zzbb.sid only for ZZBB.
        let auto_only = load(&manifest).unwrap();
        let zzbb_auto = auto_only.find_airport("ZZBB").unwrap().1;
        assert_eq!(
            zzbb_auto.sids,
            vec![
                SidProcedure {
                    runway: "36R".into(),
                    name: "BASO1R".into(),
                    exit_fix: "BASOR".into(),
                },
                SidProcedure {
                    runway: "36R".into(),
                    name: "KAFE1R".into(),
                    exit_fix: "KAFEL".into(),
                },
            ]
        );
        assert!(auto_only.find_airport("ZZAA").unwrap().1.sids.is_empty());

        let mut data = fs::read_to_string(&manifest).unwrap();
        data.push_str(concat!(
            "[SID]\r\n",
            "F;/Procedures/zzaa_extra.sid\r\n",
            "F;/Procedures/missing.sid\r\n",
            "F;/zzbb.sid\r\n",
            "ZZAA;26;INLINE1A;FIXB;FIXB;\r\n",
        ));
        fs::write(&manifest, data).unwrap();

        let sector = load(&manifest).unwrap();
        let zzbb = sector.find_airport("ZZBB").unwrap().1;
        assert_eq!(
            zzbb.sids,
            vec![
                SidProcedure {
                    runway: "36R".into(),
                    name: "BASO1R".into(),
                    exit_fix: "BASOR".into(),
                },
                SidProcedure {
                    runway: "36R".into(),
                    name: "KAFE1R".into(),
                    exit_fix: "KAFEL".into(),
                },
            ]
        );

        let zzaa = sector.find_airport("ZZAA").unwrap().1;
        assert_eq!(
            zzaa.sids,
            vec![
                SidProcedure {
                    runway: "08".into(),
                    name: "BULIG1K".into(),
                    exit_fix: "BULIG".into(),
                },
                SidProcedure {
                    runway: "08".into(),
                    name: "BULIG1W".into(),
                    exit_fix: "BULIG".into(),
                },
                SidProcedure {
                    runway: "08".into(),
                    name: "OTHER1A".into(),
                    exit_fix: "FIXA".into(),
                },
                SidProcedure {
                    runway: "26".into(),
                    name: "INLINE1A".into(),
                    exit_fix: "FIXB".into(),
                },
            ]
        );

        // Editing an included/auto-discovered .sid file changes SectorIdentity deterministically,
        // and two identical packages in different directories produce the same identity.
        let (other_dir, other_manifest) = multi_airport_fixture();
        fs::write(
            other_dir.path().join("Include/Artificial/zzbb.sid"),
            fs::read_to_string(include.join("zzbb.sid")).unwrap(),
        )
        .unwrap();
        assert_eq!(load(&other_manifest).unwrap().identity, auto_only.identity);

        let before = sector.identity.clone();
        fs::write(
            include.join("zzbb.sid"),
            "ZZBB;36R;BASO1R;BASOR;BASOR;\r\nZZBB;36R;GOTA2R;GOTAP;GOTAP;\r\n",
        )
        .unwrap();
        let after = load(&manifest).unwrap().identity;
        assert_ne!(before.sector_id, after.sector_id);
        assert_eq!(before.name, after.name);
    }

    #[test]
    fn missing_or_unreadable_sid_files_leave_airport_sids_empty_and_reject_traversal() {
        let (directory, manifest) = fixture();
        let sector = load(&manifest).unwrap();
        assert!(sector.airports[0].sids.is_empty());
        assert!(sector.airports[0].runways.is_empty());

        // Corrupt UTF-8 in auto-discovered .sid does not break airport load.
        fs::write(
            directory.path().join("Include/Fixture/zzxy.sid"),
            [0xFF, 0xFE],
        )
        .unwrap();
        let sector = load(&manifest).unwrap();
        assert!(sector.airports[0].sids.is_empty());

        // Path traversal in explicit [SID] declaration is still rejected.
        let mut data = fs::read_to_string(&manifest).unwrap();
        data.push_str("[SID]\r\nF;/../escape.sid\r\n");
        fs::write(&manifest, data).unwrap();
        let error = load(&manifest).unwrap_err().to_string();
        assert!(
            error.contains("include path") && error.contains(".."),
            "{error}"
        );
    }

    #[test]
    fn layout_variant_airport_discovers_base_icao_sid_file() {
        let (directory, manifest) = fixture();
        let include = directory.path().join("Include/Fixture");
        let airport_dir = include.join("Airports");
        let data = fs::read_to_string(&manifest)
            .unwrap()
            .replace("zzxy.", "zzxy_layout.");
        for extension in ["geo", "tfl"] {
            fs::rename(
                airport_dir.join(format!("zzxy.{extension}")),
                airport_dir.join(format!("zzxy_layout.{extension}")),
            )
            .unwrap();
        }
        fs::write(&manifest, data).unwrap();
        fs::write(
            include.join("zzxy.sid"),
            "ZZXY;03;TEST1A;FIX1;FIX1;\r\nFIX1;FIX1;5000;\r\n",
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        let airport = sector.find_airport("ZZXY").unwrap().1;
        assert_eq!(airport.id, "ZZXY_LAYOUT");
        assert_eq!(
            airport.sids,
            vec![SidProcedure {
                runway: "03".into(),
                name: "TEST1A".into(),
                exit_fix: "FIX1".into(),
            }]
        );
    }

    #[test]
    fn airport_reference_is_the_linework_center_also_across_the_anti_meridian() {
        let directory = tempfile::tempdir().unwrap();
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        let manifest = directory.path().join("PACIFIC.isc");
        fs::write(&manifest, "[GEO]\nF;zzaa.geo\nF;zzbb.geo\n").unwrap();
        fs::write(include.join("zzaa.geo"), "50.00;30.00;50.02;30.04;RUNWAY;\n").unwrap();
        fs::write(
            include.join("zzbb.geo"),
            "-16.00;179.99;-16.02;-179.97;RUNWAY;\n",
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        let [lon, lat] = sector.find_airport("ZZAA").unwrap().1.reference_lon_lat;
        assert!((lon - 30.02).abs() < 1e-9 && (lat - 50.01).abs() < 1e-9);
        let [lon, lat] = sector.find_airport("ZZBB").unwrap().1.reference_lon_lat;
        assert!((lon + 179.99).abs() < 1e-9 && (lat + 16.01).abs() < 1e-9);
    }

    fn vertex(lat: &str, lon: &str) -> [f64; 2] {
        coordinates(lat, lon).unwrap()
    }

    #[test]
    fn parses_artcc_low_boundaries_from_includes_and_inline_rows() {
        let (directory, manifest) = multi_airport_fixture();
        let artcc = directory.path().join("Include/Artificial/Airspaces/artcc");
        fs::create_dir_all(&artcc).unwrap();
        fs::write(
            artcc.join("low.artcc"),
            concat!(
                "// ZZBB: ALPHA_CTR\r\n",
                "T;ALPHA_CTR;N050.05.00.000;E009.55.00.000;\r\n",
                "T;ALPHA_CTR;N050.05.00.000;E010.05.00.000;\r\n",
                "// T;ALPHA_CTR;N051.00.00.000;E011.00.00.000;\r\n",
                "T;ALPHA_CTR;N049.55.00.000;E010.05.00.000;\r\n",
                "T;ALPHA_CTR;N050.05.00.000;E009.55.00.000;\r\n",
                "\r\n",
                "T;BRAVO TMA EAST;N050.20.00.000;E010.20.00.000;\r\n",
                "T;BRAVO TMA EAST;N050.25.00.000;E010.30.00.000;extra;\r\n",
                "T;BRAVO TMA EAST;N050.20.00.000;E010.40.00.000;\r\n",
                "T;BROKEN;N0XX;E010;\r\n",
                "T;SOLO;N050.00.00.000;E010.00.00.000;\r\n",
            ),
        )
        .unwrap();

        let without_section = load(&manifest).unwrap();
        assert!(without_section.airspace_boundaries.is_empty());

        let mut data = fs::read_to_string(&manifest).unwrap();
        data.push_str(concat!(
            "[ARTCC LOW]\r\n",
            "F;/Airspaces/artcc/low.artcc\r\n",
            "F;/Airspaces/artcc/missing_l.artcc\r\n",
            "F;/Airspaces/artcc/low.artcc\r\n",
            "T;ATZ_ZZAA;S033.00.00.000;W071.00.00.000;\r\n",
            "T;ATZ_ZZAA;S033.01.00.000;W071.01.00.000;\r\n",
        ));
        fs::write(&manifest, data).unwrap();

        let sector = load(&manifest).unwrap();
        assert_eq!(
            sector.airspace_boundaries,
            vec![
                AirspaceBoundary {
                    name: "ALPHA_CTR".into(),
                    vertices: vec![
                        vertex("N050.05.00.000", "E009.55.00.000"),
                        vertex("N050.05.00.000", "E010.05.00.000"),
                        vertex("N049.55.00.000", "E010.05.00.000"),
                    ],
                    closed: true,
                },
                AirspaceBoundary {
                    name: "BRAVO TMA EAST".into(),
                    vertices: vec![
                        vertex("N050.20.00.000", "E010.20.00.000"),
                        vertex("N050.25.00.000", "E010.30.00.000"),
                        vertex("N050.20.00.000", "E010.40.00.000"),
                    ],
                    closed: false,
                },
                AirspaceBoundary {
                    name: "ATZ_ZZAA".into(),
                    vertices: vec![
                        vertex("S033.00.00.000", "W071.00.00.000"),
                        vertex("S033.01.00.000", "W071.01.00.000"),
                    ],
                    closed: false,
                },
            ]
        );

        let before = sector.identity.clone();
        fs::write(
            artcc.join("low.artcc"),
            "T;ALPHA_CTR;N050.05.00.000;E009.55.00.000;\r\nT;ALPHA_CTR;N050.06.00.000;E010.05.00.000;\r\n",
        )
        .unwrap();
        let after = load(&manifest).unwrap().identity;
        assert_ne!(before.sector_id, after.sector_id);
        assert_eq!(before.name, after.name);
    }

    #[test]
    fn discovers_airport_vfr_points_and_leaves_airports_without_vfi_empty() {
        let (directory, manifest) = multi_airport_fixture();
        let include = directory.path().join("Include/Artificial");
        fs::write(
            include.join("zzbb.vfi"),
            concat!(
                "// Reporting points\r\n",
                "BRAVO;3000;N050.02.00.000;E010.01.00.000;\r\n",
                "KILO;;N050.03.00.000;E009.57.00.000;\r\n",
                "BROKEN;3000;N0XX;E010;\r\n",
            ),
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        let zzbb = sector.find_airport("ZZBB").unwrap().1;
        let bravo = vertex("N050.02.00.000", "E010.01.00.000");
        let kilo = vertex("N050.03.00.000", "E009.57.00.000");
        assert_eq!(
            zzbb.vfr_points,
            vec![
                VfrPoint {
                    name: "BRAVO".into(),
                    lat_deg: bravo[1],
                    lon_deg: bravo[0],
                    position: zzbb.project_geo(bravo[1], bravo[0]),
                    altitude_ft: Some(3000),
                },
                VfrPoint {
                    name: "KILO".into(),
                    lat_deg: kilo[1],
                    lon_deg: kilo[0],
                    position: zzbb.project_geo(kilo[1], kilo[0]),
                    altitude_ft: None,
                },
            ]
        );
        assert!(sector.find_airport("ZZAA").unwrap().1.vfr_points.is_empty());

        let before = sector.identity.clone();
        fs::write(
            include.join("zzbb.vfi"),
            "BRAVO;2500;N050.02.00.000;E010.01.00.000;\r\n",
        )
        .unwrap();
        assert_ne!(
            load(&manifest).unwrap().identity.sector_id,
            before.sector_id
        );
    }

    #[test]
    fn layout_variant_airport_discovers_base_icao_vfi_and_ignores_corrupt_files() {
        let (directory, manifest) = fixture();
        let include = directory.path().join("Include/Fixture");
        fs::write(include.join("zzxy.vfi"), [0xFF, 0xFE]).unwrap();
        assert!(load(&manifest).unwrap().airports[0].vfr_points.is_empty());

        let airport_dir = include.join("Airports");
        let data = fs::read_to_string(&manifest)
            .unwrap()
            .replace("zzxy.", "zzxy_layout.");
        for extension in ["geo", "tfl"] {
            fs::rename(
                airport_dir.join(format!("zzxy.{extension}")),
                airport_dir.join(format!("zzxy_layout.{extension}")),
            )
            .unwrap();
        }
        fs::write(&manifest, data).unwrap();
        fs::write(
            include.join("zzxy.vfi"),
            "ECHO;1500;S033.00.30.000;W070.59.30.000;\r\n",
        )
        .unwrap();

        let sector = load(&manifest).unwrap();
        let airport = sector.find_airport("ZZXY").unwrap().1;
        assert_eq!(airport.id, "ZZXY_LAYOUT");
        let names: Vec<_> = airport
            .vfr_points
            .iter()
            .map(|point| point.name.as_str())
            .collect();
        assert_eq!(names, ["ECHO"]);
        assert!(airport.vfr_points[0].lat_deg < 0.0 && airport.vfr_points[0].lon_deg < 0.0);
    }

    #[test]
    fn local_ukbu_sector_smoke_loads_runways_sids_boundaries_and_vfr_points_when_present() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ukbu-aurora/UKBU.isc");
        if !manifest.exists() {
            return;
        }
        let sector = load(&manifest).unwrap();
        let ukbb = sector.find_airport("UKBB").unwrap().1;
        assert_eq!(
            ukbb.runways,
            vec![
                RunwayEnd {
                    name: "18L".into(),
                    course_deg: Some(183),
                },
                RunwayEnd {
                    name: "36R".into(),
                    course_deg: Some(3),
                },
                RunwayEnd {
                    name: "18R".into(),
                    course_deg: Some(183),
                },
                RunwayEnd {
                    name: "36L".into(),
                    course_deg: Some(3),
                },
            ]
        );
        for (name, exit_fix) in [
            ("BASO1R", "BASOR"),
            ("KAFE1R", "KAFEL"),
            ("GOTA2R", "GOTAP"),
        ] {
            assert!(
                ukbb.sids.iter().any(|sid| {
                    sid.runway == "36R" && sid.name == name && sid.exit_fix == exit_fix
                }),
                "missing UKBB 36R SID {name}"
            );
        }

        let ukdd = sector.find_airport("UKDD").unwrap().1;
        assert_eq!(
            ukdd.runways,
            vec![
                RunwayEnd {
                    name: "08".into(),
                    course_deg: Some(90),
                },
                RunwayEnd {
                    name: "26".into(),
                    course_deg: Some(270),
                },
            ]
        );
        assert!(ukdd
            .sids
            .iter()
            .any(|sid| sid.runway == "08" && sid.name == "BULIG1K" && sid.exit_fix == "BULIG"));
        assert!(ukdd
            .sids
            .iter()
            .any(|sid| sid.runway == "08" && sid.name == "BULIG1W" && sid.exit_fix == "BULIG"));

        // [ATC] positions from ukbu.atc load cleanly and skip commented-out entries.
        assert!(sector
            .atc_positions
            .iter()
            .any(|pos| pos.callsign.as_str() == "UKBU_CTR" && pos.frequency_mhz == "136.400"));
        assert!(sector
            .atc_positions
            .iter()
            .any(|pos| pos.callsign.as_str() == "UKBB_DEL" && pos.frequency_mhz == "130.275"));
        assert!(sector
            .atc_positions
            .iter()
            .any(|pos| pos.callsign.as_str() == "UKBB_GND" && pos.frequency_mhz == "118.050"));
        assert!(sector
            .atc_positions
            .iter()
            .any(|pos| pos.callsign.as_str() == "UKBB_1_TWR" && pos.frequency_mhz == "119.300"));
        assert!(!sector
            .atc_positions
            .iter()
            .any(|pos| pos.callsign.as_str() == "UKBB_2_APP"
                || pos.callsign.as_str() == "UKBB_A_GND"));

        // [ARTCC LOW] boundaries from all four FIR files, with identical duplicates merged.
        let boundary = |name: &str| {
            sector
                .airspace_boundaries
                .iter()
                .filter(|boundary| boundary.name == name)
                .collect::<Vec<_>>()
        };
        let boryspil = boundary("BORYSPIL_CTR");
        assert_eq!(boryspil.len(), 1);
        assert!(boryspil[0].closed);
        assert_eq!(boryspil[0].vertices.len(), 6);
        for name in [
            "KHARKIV_CTR",
            "ODESA_CTR",
            "LVIV_CTR",
            "UZHHOROD_CTR EAST",
            "CTR_UKHK",
        ] {
            assert_eq!(boundary(name).len(), 1, "{name}");
        }

        // VFR reporting points are discovered per airport and stay empty without a .vfi file.
        let ukbb_points: Vec<_> = ukbb
            .vfr_points
            .iter()
            .map(|point| (point.name.as_str(), point.altitude_ft))
            .collect();
        assert_eq!(ukbb_points.len(), 7);
        assert!(ukbb_points.contains(&("BRAVO", Some(3000))));
        let ukhh = sector.find_airport("UKHH").unwrap().1;
        assert!(ukhh
            .vfr_points
            .iter()
            .any(|point| point.name == "HOTEL" && point.altitude_ft == Some(2500)));
        assert!(sector.find_airport("UKBE").unwrap().1.vfr_points.is_empty());
    }

    #[test]
    fn parses_atc_include_and_inline_rows_deduplicates_skips_comments_and_updates_identity() {
        let (directory, manifest) = multi_airport_fixture();
        let include = directory.path().join("Include/Artificial");
        let artcc = include.join("Airspaces/artcc");
        fs::create_dir_all(&artcc).unwrap();

        fs::write(
            artcc.join("artificial.atc"),
            concat!(
                "ZZAR_CTR;136.400;\r\n",
                "// ZZAR_C_CTR;136.400;\r\n",
                "ZZBB_1_TWR;119.300;\r\n",
                "ZZBB_GND;118.050;\r\n",
                "//ZZBB_A_GND;127.925;\r\n",
                "zzbb_del;130.275;\r\n",
                "//\r\n",
                // Case-insensitive duplicate must keep first occurrence.
                "zzbb_gnd;121.900;\r\n",
                // Malformed rows (missing frequency, non-frequency path) are ignored.
                "INVALID_ONLY_CALLSIGN;\r\n",
                "F;/Airspaces/artcc/ignored.atc;extra;\r\n",
            ),
        )
        .unwrap();

        let mut data = fs::read_to_string(&manifest).unwrap();
        data.push_str(concat!(
            "[ATC]\r\n",
            "F;/Airspaces/artcc/artificial.atc\r\n",
            "F;/Airspaces/artcc/missing.atc\r\n",
            "ZZAA_TWR;120.700;\r\n",
            "zzbb_1_twr;119.999;\r\n",
        ));
        fs::write(&manifest, data).unwrap();

        let sector = load(&manifest).unwrap();
        assert_eq!(
            sector.atc_positions,
            vec![
                AtcPosition {
                    callsign: "ZZAR_CTR".into(),
                    frequency_mhz: "136.400".into(),
                },
                AtcPosition {
                    callsign: "ZZBB_1_TWR".into(),
                    frequency_mhz: "119.300".into(),
                },
                AtcPosition {
                    callsign: "ZZBB_GND".into(),
                    frequency_mhz: "118.050".into(),
                },
                AtcPosition {
                    callsign: "ZZBB_DEL".into(),
                    frequency_mhz: "130.275".into(),
                },
                AtcPosition {
                    callsign: "ZZAA_TWR".into(),
                    frequency_mhz: "120.700".into(),
                },
            ]
        );

        // Editing the included .atc file changes SectorIdentity deterministically.
        let before = sector.identity.clone();
        fs::write(artcc.join("artificial.atc"), "ZZBB_GND;118.055;\r\n").unwrap();
        let after = load(&manifest).unwrap().identity;
        assert_ne!(before.sector_id, after.sector_id);
        assert_eq!(before.name, after.name);
    }

    #[test]
    fn synthesizes_fallback_atc_positions_when_atc_section_absent_and_rejects_traversal() {
        let (directory, manifest) = fixture();
        let include = directory.path().join("Include/Fixture");
        let airport_dir = include.join("Airports");
        fs::copy(
            airport_dir.join("zzxy.geo"),
            airport_dir.join("zzxy_layout.geo"),
        )
        .unwrap();
        let data = fs::read_to_string(&manifest).unwrap().replace(
            "F;\\Airports\\zzxy.geo",
            "F;\\Airports\\zzxy_layout.geo\r\nF;\\Airports\\zzxy.geo",
        );
        fs::write(&manifest, data).unwrap();

        let sector = load(&manifest).unwrap();
        let callsigns: Vec<_> = sector
            .atc_positions
            .iter()
            .map(|p| p.callsign.as_str())
            .collect();
        assert_eq!(
            callsigns,
            ["ZZXY_DEL", "ZZXY_GND", "ZZXY_TWR", "ZZXY_APP"]
        );

        // Corrupt UTF-8 in optional .atc falls back cleanly to synthesized positions.
        fs::write(include.join("corrupt.atc"), [0xFF, 0xFE]).unwrap();
        let mut with_corrupt = fs::read_to_string(&manifest).unwrap();
        with_corrupt.push_str("[ATC]\r\nF;/corrupt.atc\r\n");
        fs::write(&manifest, &with_corrupt).unwrap();
        let sector = load(&manifest).unwrap();
        assert_eq!(sector.atc_positions.len(), 4);

        // Path traversal in [ATC] include is rejected.
        let mut with_traversal = fs::read_to_string(&manifest).unwrap();
        with_traversal.push_str("[ATC]\r\nF;/../escape.atc\r\n");
        fs::write(&manifest, with_traversal).unwrap();
        let error = load(&manifest).unwrap_err().to_string();
        assert!(
            error.contains("include path") && error.contains(".."),
            "{error}"
        );
    }
}
