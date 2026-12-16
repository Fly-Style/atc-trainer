use std::borrow::Cow;

use atc_shared::aircraft::{LabelControlState, StudentAircraftState};
use atc_shared::protocol::StudentAircraftChanges;
use atc_shared::validation::{
    is_valid_assigned_altitude, is_valid_squawk, validate_assigned_identifier, validate_scratchpad,
};

use crate::error::AppError;
use crate::sessions::SessionRecord;

/// Validate and apply student label-mark updates on an `Assumed` aircraft.
pub(super) fn update_aircraft(
    rec: &mut SessionRecord,
    idx: usize,
    changes: StudentAircraftChanges,
) -> Result<Cow<'static, str>, AppError> {
    let student = &mut rec.aircraft[idx].student;
    if student.label_control != LabelControlState::Assumed {
        return Err(AppError::Forbidden);
    }
    apply_student_changes(student, changes)?;
    Ok(Cow::Borrowed("Updated aircraft label marks"))
}

fn apply_student_changes(
    student: &mut StudentAircraftState,
    changes: StudentAircraftChanges,
) -> Result<(), AppError> {
    let normalized_runway = match changes.assigned_runway {
        Some(Some(raw)) => Some(Some(validate_assigned_identifier(&raw).map_err(
            |reason| AppError::BadRequest(format!("invalid assigned runway: {reason}")),
        )?)),
        Some(None) => Some(None),
        None => None,
    };
    let normalized_sid = match changes.assigned_sid {
        Some(Some(raw)) => Some(Some(validate_assigned_identifier(&raw).map_err(
            |reason| AppError::BadRequest(format!("invalid assigned SID: {reason}")),
        )?)),
        Some(None) => Some(None),
        None => None,
    };
    if let Some(Some(code)) = &changes.assigned_squawk {
        if !is_valid_squawk(code) {
            return Err(AppError::BadRequest("invalid assigned squawk".into()));
        }
    }
    if let Some(Some(altitude_ft)) = changes.assigned_altitude_ft {
        if !is_valid_assigned_altitude(altitude_ft) {
            return Err(AppError::BadRequest("invalid assigned altitude".into()));
        }
    }
    let normalized_scratchpad = match changes.scratchpad {
        Some(Some(raw)) => {
            Some(validate_scratchpad(&raw).map_err(|reason| AppError::BadRequest(reason.into()))?)
        }
        Some(None) => Some(None),
        None => None,
    };
    if let Some(status) = changes.status {
        student.status = status;
    }
    if let Some(runway) = normalized_runway {
        student.assigned_runway = runway;
    }
    if let Some(sid) = normalized_sid {
        student.assigned_sid = sid;
    }
    if let Some(squawk) = changes.assigned_squawk {
        student.assigned_squawk = squawk;
    }
    if let Some(altitude) = changes.assigned_altitude_ft {
        student.assigned_altitude_ft = altitude;
    }
    if let Some(scratchpad) = normalized_scratchpad {
        student.scratchpad = scratchpad;
    }
    Ok(())
}
