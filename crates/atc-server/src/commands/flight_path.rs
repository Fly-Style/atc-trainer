use std::borrow::Cow;

use atc_shared::aircraft::FlightPath;
use atc_shared::validation::is_valid_coordinates;

use crate::error::AppError;
use crate::sessions::SessionRecord;
use crate::sim::MotionStart;

/// Validate that every waypoint in `path` has finite in-range coordinates.
pub(super) fn validate_path(path: &FlightPath) -> Result<(), AppError> {
    if path
        .points
        .iter()
        .any(|point| !is_valid_coordinates(point.lat_deg, point.lon_deg))
    {
        return Err(AppError::BadRequest("invalid path coordinates".into()));
    }
    Ok(())
}

/// Store a validated unlaunched flight path draft on `rec.aircraft[idx]`.
pub(super) fn set_path(
    rec: &mut SessionRecord,
    idx: usize,
    mut path: FlightPath,
) -> Result<Cow<'static, str>, AppError> {
    validate_path(&path)?;
    let point_count = path.points.len();
    path.launched = false;
    rec.aircraft[idx].draft_path = Some(path);
    Ok(Cow::Owned(format!(
        "Drafted flight path ({point_count} points)"
    )))
}

/// Launch the aircraft's drafted flight path, clearing any prior mode-owned state.
pub(super) fn launch_path(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<Cow<'static, str>, AppError> {
    let path = rec.aircraft[idx]
        .draft_path
        .take()
        .ok_or_else(|| AppError::BadRequest("no draft path".into()))?;
    rec.start_motion(idx, MotionStart::FlightPath(path));
    Ok(Cow::Borrowed("Launched flight path"))
}
