use atc_shared::aircraft::MovementMode;
use atc_shared::{
    AnchorCapability, GroundAnchor, GroundAnchorId, GroundState, PushbackPlan, TrainerCommand,
};

use crate::error::AppError;
use crate::ground_sim::GroundMotion;
use crate::sessions::SessionRecord;

fn anchor_with<'a>(
    catalog: &'a [GroundAnchor],
    id: &GroundAnchorId,
    capability: AnchorCapability,
) -> Result<&'a GroundAnchor, AppError> {
    let anchor = catalog
        .iter()
        .find(|a| a.id.as_str().eq_ignore_ascii_case(id.as_str()))
        .ok_or_else(|| AppError::BadRequest(format!("Unknown ground anchor {id}")))?;
    if !anchor.capabilities.contains(&capability) {
        return Err(AppError::BadRequest(format!(
            "Anchor {id} does not support {capability:?}"
        )));
    }
    Ok(anchor)
}

pub(crate) fn taxi_route<'a>(
    catalog: &'a [GroundAnchor],
    ids: &[GroundAnchorId],
) -> Result<Vec<&'a GroundAnchor>, AppError> {
    ids.iter()
        .map(|id| anchor_with(catalog, id, AnchorCapability::Taxi))
        .collect()
}

pub(super) fn apply(
    rec: &mut SessionRecord,
    idx: usize,
    command: &TrainerCommand,
) -> Result<&'static str, AppError> {
    use GroundState::{
        Arrived, Cleared, DepReady, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
    };

    let (before, rest) = rec.aircraft.split_at_mut(idx);
    let (aircraft, after) = rest.split_first_mut().ok_or(AppError::AircraftNotFound)?;
    let id = &aircraft.aircraft_id;
    let p = &mut aircraft.physical;
    let state = p.ground_state;
    match (command, state) {
        (TrainerCommand::MarkClearanceReceived { .. }, New) => {
            p.ground_state = Cleared;
            Ok("mark_clearance_received")
        }
        (
            TrainerCommand::StartPushback {
                anchor_id,
                facing_deg,
                with_startup,
                ..
            },
            Cleared,
        ) => {
            let anchor = anchor_with(
                &rec.anchors,
                anchor_id,
                AnchorCapability::PushbackFacing(*facing_deg),
            )?;
            let plan = PushbackPlan {
                anchor_id: anchor.id.clone(),
                facing_deg: *facing_deg,
                with_startup: *with_startup,
            };
            rec.ground_motions
                .entry(id.clone())
                .or_default()
                .start_pushback(p, anchor, plan);
            p.ground_state = Pushback;
            Ok("start_pushback")
        }
        (TrainerCommand::ApproveStartup { .. }, Cleared | Pushback)
            if state == Cleared || (p.active_pushback.is_none() && p.ground_speed_kt == 0.0) =>
        {
            p.ground_state = Startup;
            if state == Pushback {
                p.movement_mode = MovementMode::Holding;
            }
            Ok("approve_startup")
        }
        (
            TrainerCommand::SetGroundRoute { anchor_ids, .. },
            Startup | Arrived | TaxiOut | TaxiIn,
        ) => {
            let route = taxi_route(&rec.anchors, anchor_ids)?;
            if matches!(state, Startup | Arrived) {
                p.draft_ground_route.clear();
                p.draft_ground_route
                    .extend(route.iter().map(|anchor| anchor.id.clone()));
            } else {
                rec.ground_motions
                    .entry(id.clone())
                    .or_default()
                    .replace_route(p, &route, &rec.anchors);
            }
            Ok("set_ground_route")
        }
        (TrainerCommand::MoveGroundAircraft { .. }, Startup | Arrived | TaxiOut | TaxiIn) => {
            if p.movement_mode == MovementMode::Taxiing {
                return Err(AppError::BadRequest("Aircraft is already taxiing".into()));
            }
            let others = before
                .iter()
                .chain(after.iter())
                .map(|other| &other.physical);
            let starting = matches!(state, Startup | Arrived);
            let ids = if starting {
                &p.draft_ground_route
            } else {
                &p.active_ground_route
            };
            if ids.is_empty() {
                return Err(AppError::BadRequest("No remaining ground route".into()));
            }
            let occupied =
                || AppError::BadRequest("Occupied anchor within 35 m on the ground route".into());
            if starting {
                let route = taxi_route(&rec.anchors, ids)?;
                let motion = GroundMotion::start_taxi(p, &route, &rec.anchors, others)
                    .ok_or_else(occupied)?;
                rec.ground_motions.insert(id.clone(), motion);
                p.draft_ground_route.clear();
            } else {
                let motion = rec
                    .ground_motions
                    .get_mut(id)
                    .ok_or_else(|| AppError::BadRequest("No active taxi route".into()))?;
                if !motion.resume(p, others) {
                    return Err(occupied());
                }
            }
            p.ground_state = if matches!(state, Startup | TaxiOut) {
                TaxiOut
            } else {
                TaxiIn
            };
            Ok("move_ground_aircraft")
        }
        (TrainerCommand::StopGroundAircraft { .. }, TaxiOut | TaxiIn) => {
            if let Some(motion) = rec.ground_motions.get_mut(id) {
                motion.request_stop();
            }
            Ok("stop_ground_aircraft")
        }
        (TrainerCommand::MarkDepReady { .. }, TaxiOut)
        | (TrainerCommand::MarkShutdown { .. }, TaxiIn) => {
            if p.ground_speed_kt != 0.0
                || !matches!(
                    p.movement_mode,
                    MovementMode::Parked | MovementMode::Holding
                )
            {
                return Err(AppError::BadRequest("Aircraft must be stationary".into()));
            }
            rec.ground_motions.remove(id);
            p.active_ground_route.clear();
            p.draft_ground_route.clear();
            p.auto_stopped_for_occupancy = false;
            if state == TaxiOut {
                p.ground_state = DepReady;
                p.movement_mode = MovementMode::Holding;
                Ok("mark_dep_ready")
            } else {
                p.ground_state = Shutdown;
                p.movement_mode = MovementMode::Parked;
                Ok("mark_shutdown")
            }
        }
        _ => Err(AppError::BadRequest(format!(
            "Ground command unavailable in state {state:?}"
        ))),
    }
}
