//! Local airport linework and static surface polygons from Aurora sector packages.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write,
    fs, io,
    path::{Component, Path, PathBuf},
};

use atc_shared::scenario::{ResolvedScenario, ScenarioFile, StandLookupError};
use atc_shared::{ids::SectorId, sector::SectorIdentity};
use sha2::{Digest, Sha256};
use thiserror::Error;

mod anchors;

pub use anchors::{Anchor, AnchorFileError};

#[derive(Debug)]
pub struct Sector {
    pub identity: SectorIdentity,
    pub airports: Vec<Airport>,
}

impl Sector {
    pub(crate) fn resolve_scenario(
        &self,
        scenario: &ScenarioFile,
    ) -> anyhow::Result<(usize, ResolvedScenario)> {
        let sector = scenario.sector.trim();
        let airport = scenario.airport.trim();
        anyhow::ensure!(
            sector.eq_ignore_ascii_case(&self.identity.name),
            "Scenario requires sector {sector}, but {} is open.",
            self.identity.name
        );
        let (index, airport) = self
            .airports
            .iter()
            .enumerate()
            .find(|(_, entry)| entry.id.eq_ignore_ascii_case(airport))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Scenario airport {airport} is missing from {}.",
                    self.identity.name
                )
            })?;
        Ok((
            index,
            scenario.resolve(|stand| airport.resolve_stand(stand))?,
        ))
    }
}

#[derive(Debug)]
pub struct Airport {
    pub id: String,
    origin_lon_lat: [f64; 2],
    pub lines: Vec<Line>,
    pub fills: Vec<Fill>,
    pub labels: Vec<Label>,
    pub anchors: Result<Vec<Anchor>, AnchorFileError>,
}

impl Airport {
    pub(crate) fn project_geo(&self, lat: f64, lon: f64) -> [f64; 2] {
        project_position(self.origin_lon_lat, [lon, lat])
    }

    fn resolve_stand(&self, stand: &str) -> Result<(f64, f64), StandLookupError> {
        let mut matches = self.labels.iter().filter(|label| {
            label.kind == LabelKind::Stand && label.text.eq_ignore_ascii_case(stand)
        });
        let first = matches.next().ok_or_else(|| StandLookupError::NotFound {
            stand: stand.to_owned(),
        })?;
        let remaining = matches.count();
        if remaining != 0 {
            return Err(StandLookupError::Ambiguous {
                stand: stand.to_owned(),
                count: remaining + 1,
            });
        }
        let [lon, lat] = first.lon_lat;
        Ok((lat, lon))
    }
}

#[derive(Debug, PartialEq)]
pub struct Label {
    pub text: String,
    /// East and north offsets in metres, relative to the airport origin.
    pub position: [f64; 2],
    pub kind: LabelKind,
    lon_lat: [f64; 2],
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
pub enum AuroraError {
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

pub fn load(path: &Path) -> Result<Sector, AuroraError> {
    let (manifest, manifest_bytes) = read_file(path)?;
    let package = canonicalize(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut files = PackageFiles {
        package: package.clone(),
        manifest: manifest_bytes,
        entries: BTreeMap::new(),
    };
    let include = package.join("Include");
    let mut roots = Vec::new();
    let mut references = Vec::new();
    let mut definitions = Vec::new();
    let mut label_records = Vec::new();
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
        let lines = parse_lines(&source, &files.read(&source)?)?;
        if lines.is_empty() {
            continue;
        }
        let id = airport_id(reference);
        if let Some(airport) = airports.iter_mut().find(|airport| airport.id == id) {
            airport.lines.extend(lines);
        } else {
            // Anchor files belong to the instructor and stay outside the Aurora identity.
            airports.push(Airport {
                anchors: anchors::load(&package.join("anchors").join(format!("{id}.toml"))),
                id,
                origin_lon_lat: lines[0].start,
                lines,
                fills: Vec::new(),
                labels: Vec::new(),
            });
        }
    }

    if airports.is_empty() {
        return Err(AuroraError::NoAirports(path.to_owned()));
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
                .extend(parse_fills(&source, &files.read(&source)?, &colors)?);
        }
    }
    load_labels(&mut files, &roots, path, label_records, &mut airports)?;
    for airport in &mut airports {
        project(airport);
    }
    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    Ok(Sector {
        identity: files.identity(name),
        airports,
    })
}

fn load_labels(
    files: &mut PackageFiles,
    roots: &[PathBuf],
    manifest: &Path,
    declarations: Vec<(LabelKind, usize, &str)>,
    airports: &mut [Airport],
) -> Result<(), AuroraError> {
    for (kind, line, record) in declarations {
        let include = record
            .trim_end_matches(';')
            .split_once(';')
            .filter(|(tag, value)| tag.trim().eq_ignore_ascii_case("F") && !value.contains(';'));
        if let Some((_, value)) = include {
            let reference = relative_path(value.trim(), manifest, line)?;
            if let Some(source) = optional_label_file(&files.package, roots, &reference, manifest)?
            {
                if let Ok(contents) = files.read(&source) {
                    for (_, row) in records(&contents) {
                        attach_labels(airports, kind, row);
                    }
                }
            }
        } else {
            attach_labels(airports, kind, record);
        }
    }

    // Aurora discovers ICAO.gts in the include roots even without a GATES entry.
    for airport in airports {
        let icao = &airport.id;
        let lowercase = icao.to_ascii_lowercase();
        let names = [
            format!("{lowercase}.gts"),
            format!("{icao}.gts"),
            format!("{icao}.GTS"),
            format!("{lowercase}.GTS"),
        ];
        for name in names {
            if let Some(source) =
                optional_label_file(&files.package, roots, Path::new(&name), manifest)?
            {
                if let Ok(contents) = files.read(&source) {
                    for (_, row) in records(&contents) {
                        attach_labels(std::slice::from_mut(airport), LabelKind::Stand, row);
                    }
                }
                break;
            }
        }
    }
    Ok(())
}

fn optional_label_file(
    package: &Path,
    roots: &[PathBuf],
    reference: &Path,
    manifest: &Path,
) -> Result<Option<PathBuf>, AuroraError> {
    match resolve_include(package, roots, reference, false, manifest) {
        Ok(source) => Ok(Some(source)),
        Err(AuroraError::MissingInclude { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn attach_labels(airports: &mut [Airport], kind: LabelKind, record: &str) {
    let fields: Vec<_> = record.split(';').map(str::trim).collect();
    match (kind, fields.as_slice()) {
        (LabelKind::Runway, [icao, first, second, _, _, _, _, lat1, lon1, lat2, lon2, ..]) => {
            for airport in airports
                .iter_mut()
                .filter(|airport| matches_icao(airport, icao))
            {
                for (name, lat, lon) in [(first, lat1, lon1), (second, lat2, lon2)] {
                    let name = name.split_ascii_whitespace().collect::<String>();
                    push_label(airport, kind, &name, lat, lon);
                }
            }
        }
        (LabelKind::Stand, [name, icao, lat, lon, ..]) => {
            for airport in airports
                .iter_mut()
                .filter(|airport| matches_icao(airport, icao))
            {
                push_label(airport, kind, name, lat, lon);
            }
        }
        _ => {}
    }
}

fn matches_icao(airport: &Airport, icao: &str) -> bool {
    if airport.id.eq_ignore_ascii_case(icao) {
        return true;
    }
    // Airport layout variants can append a suffix to the geometry file's ICAO.
    airport.id.split_once('_').is_some_and(|(prefix, _)| {
        prefix.len() == 4
            && prefix.bytes().all(|byte| byte.is_ascii_alphabetic())
            && prefix.eq_ignore_ascii_case(icao)
    })
}

fn push_label(airport: &mut Airport, kind: LabelKind, name: &str, lat: &str, lon: &str) {
    let Some(position) = coordinates(lat, lon).filter(|_| !name.is_empty()) else {
        return;
    };
    let label = Label {
        text: name.to_owned(),
        position,
        kind,
        lon_lat: position,
    };
    if !airport.labels.contains(&label) {
        airport.labels.push(label);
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
) -> Result<HashMap<String, u32>, AuroraError> {
    let mut colors = HashMap::new();
    for (line, record) in definitions {
        let (label, value) = color_definition(manifest, line, record)?;
        if label.eq_ignore_ascii_case("F") {
            let reference = relative_path(value, manifest, line)?;
            let source = resolve_include(&files.package, roots, &reference, false, manifest)?;
            for (line, record) in records(&files.read(&source)?) {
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
) -> Result<(&'a str, &'a str), AuroraError> {
    record
        .trim_end_matches(';')
        .split_once(';')
        .map(|(label, value)| (label.trim(), value.trim()))
        .ok_or_else(|| malformed(path, line, "DEFINE record"))
}

/// Raw bytes of every package file read during load, keyed by package-relative
/// path so the identity depends on content alone, not location or load order.
struct PackageFiles {
    package: PathBuf,
    manifest: Vec<u8>,
    entries: BTreeMap<PathBuf, Vec<u8>>,
}

impl PackageFiles {
    fn read(&mut self, path: &Path) -> Result<String, AuroraError> {
        let (contents, bytes) = read_file(path)?;
        if let Ok(relative) = path.strip_prefix(&self.package) {
            self.entries.entry(relative.to_owned()).or_insert(bytes);
        }
        Ok(contents)
    }

    fn identity(&self, name: String) -> SectorIdentity {
        let mut hasher = Sha256::new();
        hasher.update(&self.manifest);
        for (relative, bytes) in &self.entries {
            hasher.update(relative.as_os_str().as_encoded_bytes());
            hasher.update([0]);
            hasher.update(bytes);
            hasher.update([0]);
        }
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            let _ = write!(hex, "{byte:02x}");
        }
        SectorIdentity {
            sector_id: SectorId::new(format!("aurora-{}", &hex[..16])),
            name,
        }
    }
}

fn read_file(path: &Path) -> Result<(String, Vec<u8>), AuroraError> {
    let bytes = fs::read(path).map_err(|source| AuroraError::Read {
        path: path.to_owned(),
        source,
    })?;
    let contents = std::str::from_utf8(&bytes)
        .map_err(|_| AuroraError::Read {
            path: path.to_owned(),
            source: io::Error::new(
                io::ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            ),
        })?
        .to_owned();
    Ok((contents, bytes))
}

fn canonicalize(path: &Path) -> Result<PathBuf, AuroraError> {
    path.canonicalize().map_err(|source| AuroraError::Read {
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

fn malformed(path: &Path, line: usize, record: &'static str) -> AuroraError {
    AuroraError::InvalidRecord {
        path: path.to_owned(),
        line,
        record,
    }
}

fn relative_path(value: &str, manifest: &Path, line: usize) -> Result<PathBuf, AuroraError> {
    // A leading slash in an Aurora reference denotes the include root.
    let normalized = value.replace('\\', "/");
    let relative = Path::new(normalized.trim_start_matches('/'));
    if relative.as_os_str().is_empty()
        || normalized.contains([':', '\0'])
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(AuroraError::InvalidIncludePath {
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
) -> Result<PathBuf, AuroraError> {
    let relative = std::iter::once(reference);
    // Aurora can discover ICAO-named TFL files at the include root.
    let root_fill = reference
        .file_name()
        .filter(|_| root_fill_fallback)
        .map(Path::new);
    for relative in relative.chain(root_fill) {
        for root in roots {
            let candidate = root.join(relative);
            match canonicalize(&candidate) {
                Ok(path) if path.starts_with(package) => return Ok(path),
                Ok(_) => return Err(AuroraError::OutsidePackage { path: candidate }),
                Err(AuroraError::Read { source, .. })
                    if source.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Err(AuroraError::MissingInclude {
        reference: reference.to_owned(),
        manifest: manifest.to_owned(),
    })
}

fn parse_lines(path: &Path, contents: &str) -> Result<Vec<Line>, AuroraError> {
    let mut lines = Vec::new();
    for (number, record) in records(contents) {
        let fields: Vec<_> = record.split(';').map(str::trim).collect();
        let [lat1, lon1, lat2, lon2, class, ..] = fields.as_slice() else {
            return Err(malformed(path, number, "GEO line"));
        };
        let (color, runway) = match class.to_ascii_uppercase().as_str() {
            "RUNWAY" => (0xe8e9e5, true),
            "TAXIWAY" => (0x878581, false),
            "TAXI_CENTER" => (0x65634b, false),
            "APRON" | "BUILDING" | "PIER" | "PARKING" => (0x747674, false),
            "STOPBAR" | "STOPLINE" => (0xd0be59, false),
            _ => continue,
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

fn parse_fills(
    path: &Path,
    contents: &str,
    colors: &HashMap<String, u32>,
) -> Result<Vec<Fill>, AuroraError> {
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
        let fields: Vec<_> = record
            .trim_end_matches(';')
            .split(';')
            .map(str::trim)
            .collect();
        match fields.as_slice() {
            [lat, lon] => {
                if let Some((_, fill)) = &mut current {
                    fill.vertices.push(
                        coordinates(lat, lon)
                            .ok_or_else(|| malformed(path, number, "TFL coordinate"))?,
                    );
                } else {
                    return Err(malformed(path, number, "TFL vertex without a polygon"));
                }
            }
            [kind, color, _width, _stroke, ..] if kind.eq_ignore_ascii_case("STATIC") => {
                finish(current.take(), &mut fills)?;
                current = Some((
                    number,
                    Fill {
                        vertices: Vec::new(),
                        color: rgb(color)
                            .or_else(|| colors.get(&color.to_ascii_uppercase()).copied())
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
        return Some(u32::from_str_radix(digits, 16).ok()? & 0xFFFFFF);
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
                    digits[5..].parse::<u32>().ok()? as f64 / 1000.0,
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

fn project_position([lon, lat]: [f64; 2], [x, y]: [f64; 2]) -> [f64; 2] {
    // shortcut: local metric projection at airport scale, use a regional projection for wider charts.
    let metres_per_degree = 6_371_000.0 * std::f64::consts::PI / 180.0;
    let longitude_delta = (x - lon + 180.0).rem_euclid(360.0) - 180.0;
    [
        longitude_delta * (metres_per_degree * lat.to_radians().cos()),
        (y - lat) * metres_per_degree,
    ]
}

fn project(airport: &mut Airport) {
    let origin = airport.origin_lon_lat;
    let project = |position| project_position(origin, position);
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
        assert_eq!(fill.color, 0x273d30);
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
            "[[anchors]]\nid = \"STAND-100\"\nlat = 50.01\nlon = 9.99\n",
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
    fn invalid_anchor_file_leaves_the_airport_map_available() {
        let (directory, manifest) = multi_airport_fixture();
        let anchors = directory.path().join("anchors");
        fs::create_dir(&anchors).unwrap();
        for (data, expected) in [
            ("[[anchors]]\nid = \"HOLD-A\"\nlat = 95.0\nlon = 0.0\n", "WGS84"),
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

        assert!(zzbb.fills.iter().any(|fill| fill.color == 0x273d30));
        assert!(zzbb
            .labels
            .iter()
            .any(|label| label.kind == LabelKind::Stand && label.text == "100"));
        assert!(zzaa.labels.is_empty());
    }

    #[test]
    fn identity_is_preserved_when_package_moves_directories() {
        let (_first, first_manifest) = fixture();
        let (_second, second_manifest) = fixture();
        let first = load(&first_manifest).unwrap();
        let second = load(&second_manifest).unwrap();
        assert_eq!(first.identity, second.identity);
        assert_eq!(first.identity.name, "coast");
        assert!(first.identity.sector_id.as_str().starts_with("aurora-"));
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
}
