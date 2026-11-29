use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use thiserror::Error;

#[derive(Debug)]
pub struct Anchor {
    pub id: String,
    pub lat_deg: f64,
    pub lon_deg: f64,
    /// East and north offsets in metres after airport projection.
    pub position: [f64; 2],
}

#[derive(Debug, Error)]
pub enum AnchorFileError {
    #[error("Cannot read anchor file {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("Cannot parse anchor file {path}: {source}")]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("Invalid anchor {id:?} in {path}: {reason}")]
    Invalid {
        path: PathBuf,
        id: String,
        reason: &'static str,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnchorFile {
    anchors: Vec<AnchorDefinition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnchorDefinition {
    id: String,
    lat: f64,
    lon: f64,
}

pub(super) fn load(
    directory: &Path,
    airport_id: &str,
    layout_icao: Option<&str>,
) -> Result<Vec<Anchor>, AnchorFileError> {
    let path = directory.join(format!("{airport_id}.toml"));
    if let Some(anchors) = load_file(&path)? {
        return Ok(anchors);
    }
    if let Some(icao) = layout_icao {
        let path = directory.join(format!("{icao}.toml"));
        return Ok(load_file(&path)?.unwrap_or_default());
    }
    Ok(Vec::new())
}

fn load_file(path: &Path) -> Result<Option<Vec<Anchor>>, AnchorFileError> {
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(AnchorFileError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let file: AnchorFile = toml::from_str(&data).map_err(|source| AnchorFileError::Parse {
        path: path.to_owned(),
        source,
    })?;
    let mut ids = HashSet::with_capacity(file.anchors.len());
    file.anchors
        .into_iter()
        .map(|anchor| {
            let id = anchor.id.trim();
            let invalid = |reason| AnchorFileError::Invalid {
                path: path.to_owned(),
                id: id.to_owned(),
                reason,
            };
            if id.is_empty() || id.chars().any(char::is_control) {
                return Err(invalid("use a non-empty ID without control characters"));
            }
            if !ids.insert(id.to_ascii_uppercase()) {
                return Err(invalid("use a unique ID within the airfield"));
            }
            if !atc_shared::validation::is_valid_coordinates(anchor.lat, anchor.lon) {
                return Err(invalid("use valid WGS84 latitude and longitude in degrees"));
            }
            Ok(Anchor {
                id: id.to_owned(),
                lat_deg: anchor.lat,
                lon_deg: anchor.lon,
                position: [anchor.lon, anchor.lat],
            })
        })
        .collect::<Result<_, _>>()
        .map(Some)
}
