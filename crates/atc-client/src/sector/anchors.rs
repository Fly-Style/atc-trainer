use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use atc_shared::{
    AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundAnchorId, TrafficPatternDefinition,
};
use super::projection::AirportProjection;
use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Clone)]
pub struct Anchor {
    pub ground: GroundAnchor,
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
    #[serde(default)]
    traffic_patterns: Vec<TrafficPatternDefinition>,
}

pub(super) struct LoadedAnchorCatalog {
    pub anchors: Vec<Anchor>,
    pub traffic_patterns: Vec<TrafficPatternDefinition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnchorDefinition {
    id: String,
    lat: f64,
    lon: f64,
    speed_class: Option<String>,
    capabilities: Option<Vec<String>>,
}

pub(super) fn load(
    directory: &Path,
    airport_id: &str,
    layout_icao: Option<&str>,
    projection: AirportProjection,
) -> Result<LoadedAnchorCatalog, AnchorFileError> {
    let path = directory.join(format!("{airport_id}.toml"));
    if let Some(catalog) = load_file(&path, projection)? {
        return Ok(catalog);
    }
    if let Some(icao) = layout_icao {
        let path = directory.join(format!("{icao}.toml"));
        return Ok(load_file(&path, projection)?.unwrap_or(LoadedAnchorCatalog {
            anchors: Vec::new(),
            traffic_patterns: Vec::new(),
        }));
    }
    Ok(LoadedAnchorCatalog {
        anchors: Vec::new(),
        traffic_patterns: Vec::new(),
    })
}

fn load_file(
    path: &Path,
    projection: AirportProjection,
) -> Result<Option<LoadedAnchorCatalog>, AnchorFileError> {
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
    let anchors = file
        .anchors
        .into_iter()
        .map(|anchor| {
            let id = anchor.id.trim();
            let invalid = |reason| AnchorFileError::Invalid {
                path: path.to_owned(),
                id: id.to_owned(),
                reason,
            };
            let speed_class = match anchor.speed_class.as_deref().unwrap_or("standard") {
                "standard" => AnchorSpeedClass::Standard,
                "main" => AnchorSpeedClass::Main,
                _ => return Err(invalid("set speed_class to \"standard\" or \"main\"")),
            };
            let capabilities = match anchor.capabilities {
                None => vec![AnchorCapability::Taxi],
                Some(tokens) => parse_capabilities(tokens).map_err(invalid)?,
            };
            let ground = GroundAnchor {
                id: GroundAnchorId::new(id),
                lat_deg: anchor.lat,
                lon_deg: anchor.lon,
                speed_class,
                capabilities,
            };
            ground.validate().map_err(invalid)?;
            if !ids.insert(id.to_ascii_uppercase()) {
                return Err(invalid("use a unique ID within the airfield"));
            }
            Ok(Anchor {
                ground,
                position: projection.project_lat_lon(anchor.lat, anchor.lon),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut pattern_runways = HashSet::with_capacity(file.traffic_patterns.len());
    let traffic_patterns = file
        .traffic_patterns
        .into_iter()
        .map(|pattern| {
            let invalid = |reason| AnchorFileError::Invalid {
                path: path.to_owned(),
                id: pattern.runway.clone(),
                reason,
            };
            let designator = pattern.validate().map_err(invalid)?;
            let runway = designator.to_string();
            if !pattern_runways.insert(designator) {
                return Err(invalid("use a unique traffic pattern entry per runway"));
            }
            Ok(TrafficPatternDefinition {
                runway,
                direction: pattern.direction,
                pattern_altitude_ft: pattern.pattern_altitude_ft,
                downwind_offset_nm: pattern.downwind_offset_nm,
                upwind_extension_nm: pattern.upwind_extension_nm,
                base_extension_nm: pattern.base_extension_nm,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Some(LoadedAnchorCatalog {
        anchors,
        traffic_patterns,
    }))
}

fn parse_capabilities(tokens: Vec<String>) -> Result<Vec<AnchorCapability>, &'static str> {
    let mut capabilities = Vec::with_capacity(tokens.len());
    let mut seen = HashSet::with_capacity(tokens.len());
    for token in tokens {
        let capability = match token.as_str() {
            "TAXI" => AnchorCapability::Taxi,
            "TORA" => AnchorCapability::Tora,
            "TDZ" => AnchorCapability::Tdz,
            _ => {
                let Some(heading) = token.strip_prefix("PUSHBACK_FACING_") else {
                    return Err("use TAXI, TORA, TDZ, or PUSHBACK_FACING_XXX capability tokens");
                };
                if heading.len() != 3 || !heading.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(
                        "use a three-digit PUSHBACK_FACING_XXX heading from 000 through 360",
                    );
                }
                let heading = heading
                    .parse::<u16>()
                    .map_err(|_| "use a PUSHBACK_FACING_XXX heading from 000 through 360")?;
                if heading > 360 {
                    return Err("use a PUSHBACK_FACING_XXX heading from 000 through 360");
                }
                AnchorCapability::PushbackFacing(heading % 360)
            }
        };
        if !seen.insert(capability) {
            return Err("use unique capability tokens on each anchor");
        }
        capabilities.push(capability);
    }
    Ok(capabilities)
}

impl Anchor {
    #[must_use]
    pub fn id(&self) -> &str {
        self.ground.id.as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_catalog(data: &str) -> Result<LoadedAnchorCatalog, AnchorFileError> {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("ZZBB.toml");
        fs::write(&path, data).expect("anchor fixture");
        let projection = AirportProjection::from_origin([0.0, 0.0]);
        Ok(load_file(&path, projection)?.unwrap_or(LoadedAnchorCatalog {
            anchors: Vec::new(),
            traffic_patterns: Vec::new(),
        }))
    }

    fn parse(data: &str) -> Result<Vec<Anchor>, AnchorFileError> {
        parse_catalog(data).map(|catalog| catalog.anchors)
    }

    #[test]
    fn parses_anchor_capabilities_and_defaults_into_shared_catalog_entries() {
        let anchor = parse(concat!(
            "[[anchors]]\nid = 'PB-100'\nlat = 50.0\nlon = 30.0\n",
            "speed_class = 'main'\ncapabilities = ['TAXI', 'PUSHBACK_FACING_000', 'PUSHBACK_FACING_270']\n",
        ))
        .expect("valid anchor");
        let anchor = &anchor[0];
        assert_eq!(anchor.ground.speed_class, AnchorSpeedClass::Main);
        assert_eq!(
            anchor.ground.capabilities,
            [
                AnchorCapability::Taxi,
                AnchorCapability::PushbackFacing(0),
                AnchorCapability::PushbackFacing(270),
            ]
        );
        let shared = &anchor.ground;
        assert_eq!(shared.id.as_str(), "PB-100");
        assert_eq!(shared.speed_class, AnchorSpeedClass::Main);
        let defaulted = parse("[[anchors]]\nid = 'HOLD-A'\nlat = 50.0\nlon = 30.0\n")
            .expect("defaults are valid");
        assert_eq!(defaulted[0].ground.speed_class, AnchorSpeedClass::Standard);
        assert_eq!(defaulted[0].ground.capabilities, [AnchorCapability::Taxi]);
    }

    #[test]
    fn rejects_invalid_anchor_speed_capabilities_and_toml_with_airport_path() {
        for (data, expected) in [
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\nspeed_class='fast'",
                "speed_class",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=[]",
                "at least one",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['NOPE']",
                "TAXI",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['tora']",
                "TORA",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['TORA_36R']",
                "TORA",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['TDZ_07']",
                "TDZ",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['PUSHBACK_FACING_361']",
                "000 through 360",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['PUSHBACK_FACING_090','PUSHBACK_FACING_090']",
                "unique",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['TORA','TORA']",
                "unique",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['TDZ','TDZ']",
                "unique",
            ),
            (
                "[[anchors]]\nid='A'\nlat=50.0\nlon=30.0\ncapabilities=['TAXI','TAXI']",
                "unique",
            ),
            ("[[anchors]", "ZZBB.toml"),
        ] {
            let error = parse(data).expect_err("invalid anchor data").to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn parses_tora_and_tdz_standalone_and_coexisting_with_taxi_and_pushback() {
        let anchors = parse(concat!(
            "[[anchors]]\nid = 'RWY-36R-TORA'\nlat = 50.3246194444\nlon = 30.9038333333\n",
            "speed_class = 'main'\ncapabilities = ['TAXI', 'TORA']\n",
            "[[anchors]]\nid = 'RWY-36R-TDZ'\nlat = 50.3273144486\nlon = 30.9040313268\n",
            "speed_class = 'main'\ncapabilities = ['TDZ']\n",
            "[[anchors]]\nid = 'COMBINED'\nlat = 50.33\nlon = 30.90\n",
            "capabilities = ['TAXI', 'PUSHBACK_FACING_360', 'TORA', 'TDZ']\n",
        ))
        .expect("valid runway anchors");
        assert_eq!(
            anchors[0].ground.capabilities,
            [AnchorCapability::Taxi, AnchorCapability::Tora]
        );
        assert_eq!(anchors[1].ground.capabilities, [AnchorCapability::Tdz]);
        assert_eq!(
            anchors[2].ground.capabilities,
            [
                AnchorCapability::Taxi,
                AnchorCapability::PushbackFacing(0),
                AnchorCapability::Tora,
                AnchorCapability::Tdz,
            ]
        );
    }

    #[test]
    fn ukbb_reference_catalog_has_main_taxiway_pushback_and_runway_anchors() {
        let catalog = parse_catalog(include_str!("../../../../docs/anchors/UKBB.toml"))
            .expect("UKBB anchor catalog");
        let anchors = &catalog.anchors;
        assert!(anchors.iter().any(|anchor| {
            anchor.id() == "HOLD-B-01" && anchor.ground.speed_class == AnchorSpeedClass::Main
        }));
        for id in ["PB-100", "PB-101", "PB-102", "PB-103", "PB-104"] {
            let anchor = anchors
                .iter()
                .find(|anchor| anchor.id() == id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(anchor.ground.capabilities.contains(&AnchorCapability::Taxi));
            assert!(anchor
                .ground
                .capabilities
                .contains(&AnchorCapability::PushbackFacing(90)));
            assert!(anchor
                .ground
                .capabilities
                .contains(&AnchorCapability::PushbackFacing(270)));
        }
        for rwy in ["18L", "36R", "18R", "36L"] {
            let tora_id = format!("RWY-{rwy}-TORA");
            let tora = anchors
                .iter()
                .find(|anchor| anchor.id() == tora_id)
                .unwrap_or_else(|| panic!("missing {tora_id}"));
            assert!(tora.ground.capabilities.contains(&AnchorCapability::Tora));
            assert!(tora.ground.capabilities.contains(&AnchorCapability::Taxi));
            assert_eq!(tora.ground.speed_class, AnchorSpeedClass::Main);

            let tdz_id = format!("RWY-{rwy}-TDZ");
            let tdz = anchors
                .iter()
                .find(|anchor| anchor.id() == tdz_id)
                .unwrap_or_else(|| panic!("missing {tdz_id}"));
            assert_eq!(tdz.ground.capabilities, [AnchorCapability::Tdz]);
            assert_eq!(tdz.ground.speed_class, AnchorSpeedClass::Main);
        }
        assert_eq!(catalog.traffic_patterns.len(), 2);
        assert_eq!(catalog.traffic_patterns[0].runway, "36L");
        assert_eq!(
            catalog.traffic_patterns[0].direction,
            atc_shared::PatternDirection::Left
        );
        assert_eq!(catalog.traffic_patterns[1].runway, "18R");
        assert_eq!(
            catalog.traffic_patterns[1].direction,
            atc_shared::PatternDirection::Right
        );
    }

    #[test]
    fn ukhh_reference_catalog_loads_with_runway_tora_and_tdz_anchors() {
        let anchors =
            parse(include_str!("../../../../docs/anchors/UKHH.toml")).expect("UKHH anchor catalog");
        for rwy in ["07", "25"] {
            let tora_id = format!("RWY-{rwy}-TORA");
            let tora = anchors
                .iter()
                .find(|anchor| anchor.id() == tora_id)
                .unwrap_or_else(|| panic!("missing {tora_id}"));
            assert!(tora.ground.capabilities.contains(&AnchorCapability::Tora));
            assert!(tora.ground.capabilities.contains(&AnchorCapability::Taxi));
            assert_eq!(tora.ground.speed_class, AnchorSpeedClass::Main);

            let tdz_id = format!("RWY-{rwy}-TDZ");
            let tdz = anchors
                .iter()
                .find(|anchor| anchor.id() == tdz_id)
                .unwrap_or_else(|| panic!("missing {tdz_id}"));
            assert_eq!(tdz.ground.capabilities, [AnchorCapability::Tdz]);
            assert_eq!(tdz.ground.speed_class, AnchorSpeedClass::Main);
        }
    }
}
