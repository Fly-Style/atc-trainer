use std::collections::HashSet;

use atc_shared::aircraft::AircraftState;
use atc_shared::ground::GroundAnchor;
use atc_shared::ids::AtcCallsign;
use atc_shared::pattern::{TrafficPatternDefinition, VfrReportingPoint};
use atc_shared::scenario::ScenarioFile;
use atc_shared::session::{fallback_atc_positions, AtcPosition, SessionCatalog};
use atc_shared::validation::{
    is_valid_atc_callsign, is_valid_atc_frequency, is_valid_coordinates, is_valid_squawk,
};

use crate::config::ServerConfig;
use crate::error::AppError;
use crate::scenario::resolve_standalone_scenario;

pub(crate) struct SessionSeed {
    pub airport_icao: Option<String>,
    pub aircraft: Vec<AircraftState>,
    pub active_runway: String,
    pub metar: String,
    pub transition_altitude_ft: i32,
}

pub(crate) fn validate_and_normalize_catalog(
    catalog: SessionCatalog,
    airport_icao: Option<&str>,
) -> Result<SessionCatalog, AppError> {
    let SessionCatalog {
        anchors,
        atc_positions,
        traffic_patterns,
        vfr_points,
    } = catalog;
    validate_anchors(&anchors)?;
    let traffic_patterns = normalize_traffic_patterns(traffic_patterns)?;
    let vfr_points = normalize_vfr_points(vfr_points)?;
    let mut atc_positions = normalize_atc_positions(atc_positions)?;
    if atc_positions.is_empty() {
        if let Some(icao) = airport_icao {
            atc_positions = fallback_atc_positions(icao);
        }
    }
    Ok(SessionCatalog {
        anchors,
        atc_positions,
        traffic_patterns,
        vfr_points,
    })
}

pub(crate) fn resolve_seed(
    cfg: &ServerConfig,
    seed: Option<SessionSeed>,
) -> Result<Option<SessionSeed>, AppError> {
    match seed {
        Some(seed) => {
            // HTTP callers can supply resolved state without going through the TOML resolver.
            let mut ids = HashSet::with_capacity(seed.aircraft.len());
            for aircraft in &seed.aircraft {
                let id = aircraft.aircraft_id.as_str();
                if id.trim().is_empty() || !ids.insert(id) {
                    return Err(AppError::BadRequest(format!(
                        "invalid or duplicate aircraft_id {id:?}"
                    )));
                }
                let physical = &aircraft.physical;
                if !is_valid_coordinates(physical.lat_deg, physical.lon_deg)
                    || !(0.0..=360.0).contains(&physical.heading_deg)
                {
                    return Err(AppError::BadRequest(format!(
                        "invalid position or heading for aircraft {id:?}"
                    )));
                }
                if [
                    physical.squawk_code.as_deref(),
                    aircraft.student.assigned_squawk.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|code| !is_valid_squawk(code))
                {
                    return Err(AppError::BadRequest(format!(
                        "invalid squawk for aircraft {id:?}"
                    )));
                }
                if aircraft.student.pending_transfer.is_some() {
                    return Err(AppError::BadRequest(format!(
                        "initial aircraft {id:?} must not have a pending_transfer"
                    )));
                }
            }
            Ok(Some(seed))
        }
        None => cfg
            .builtin_scenario_toml
            .as_deref()
            .map(|toml| {
                let scenario = ScenarioFile::from_toml_str(toml)
                    .map_err(|e| AppError::Internal(format!("scenario parse: {e}")))?;
                let resolved = resolve_standalone_scenario(&scenario)
                    .map_err(|e| AppError::Internal(format!("scenario validation: {e}")))?;
                Ok(SessionSeed {
                    airport_icao: Some(resolved.airport_icao),
                    aircraft: resolved.aircraft,
                    active_runway: resolved.initial_active_runway,
                    metar: resolved.metar,
                    transition_altitude_ft: resolved.transition_altitude_ft,
                })
            })
            .transpose(),
    }
}

fn validate_anchors(anchors: &[GroundAnchor]) -> Result<(), AppError> {
    let mut ids = HashSet::with_capacity(anchors.len());
    for anchor in anchors {
        anchor.validate().map_err(|reason| {
            AppError::BadRequest(format!(
                "Invalid ground anchor {:?}: {reason}",
                anchor.id.as_str()
            ))
        })?;
        if !ids.insert(anchor.id.as_str().to_ascii_uppercase()) {
            return Err(AppError::BadRequest(format!(
                "Duplicate ground anchor ID {:?}",
                anchor.id.as_str()
            )));
        }
    }
    Ok(())
}

fn normalize_atc_positions(positions: Vec<AtcPosition>) -> Result<Vec<AtcPosition>, AppError> {
    let mut out: Vec<AtcPosition> = Vec::with_capacity(positions.len());
    for pos in positions {
        let callsign = pos.callsign.as_str().trim();
        let frequency = pos.frequency_mhz.trim();
        if !is_valid_atc_callsign(callsign) || !is_valid_atc_frequency(frequency) {
            return Err(AppError::BadRequest(format!(
                "Invalid ATC position ({:?}, {:?})",
                pos.callsign, pos.frequency_mhz
            )));
        }
        if !out
            .iter()
            .any(|existing| existing.callsign.as_str().eq_ignore_ascii_case(callsign))
        {
            out.push(AtcPosition {
                callsign: AtcCallsign::new(callsign.to_ascii_uppercase()),
                frequency_mhz: frequency.to_owned(),
            });
        }
    }
    Ok(out)
}

fn normalize_traffic_patterns(
    patterns: Vec<TrafficPatternDefinition>,
) -> Result<Vec<TrafficPatternDefinition>, AppError> {
    let mut seen = HashSet::with_capacity(patterns.len());
    let mut normalized = Vec::with_capacity(patterns.len());
    for pattern in patterns {
        let designator = pattern.validate().map_err(|reason| {
            AppError::BadRequest(format!(
                "invalid traffic pattern {:?}: {reason}",
                pattern.runway
            ))
        })?;
        let runway = designator.to_string();
        if !seen.insert(designator) {
            return Err(AppError::BadRequest(format!(
                "duplicate traffic pattern for runway {runway}"
            )));
        }
        normalized.push(TrafficPatternDefinition {
            runway,
            direction: pattern.direction,
            pattern_altitude_ft: pattern.pattern_altitude_ft,
            downwind_offset_nm: pattern.downwind_offset_nm,
            upwind_extension_nm: pattern.upwind_extension_nm,
            base_extension_nm: pattern.base_extension_nm,
        });
    }
    Ok(normalized)
}

fn normalize_vfr_points(
    points: Vec<VfrReportingPoint>,
) -> Result<Vec<VfrReportingPoint>, AppError> {
    let mut seen = HashSet::with_capacity(points.len());
    let mut normalized = Vec::with_capacity(points.len());
    for point in points {
        let name = point.name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(AppError::BadRequest(
                "VFR reporting point name must not be empty".into(),
            ));
        }
        if !is_valid_coordinates(point.lat_deg, point.lon_deg) {
            return Err(AppError::BadRequest(format!(
                "invalid coordinates for VFR reporting point {name:?}"
            )));
        }
        if !seen.insert(name.to_ascii_uppercase()) {
            return Err(AppError::BadRequest(format!(
                "duplicate VFR reporting point {name:?}"
            )));
        }
        normalized.push(VfrReportingPoint {
            name: name.to_owned(),
            lat_deg: point.lat_deg,
            lon_deg: point.lon_deg,
            altitude_ft: point.altitude_ft,
        });
    }
    Ok(normalized)
}
