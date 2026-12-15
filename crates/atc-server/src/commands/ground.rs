use atc_shared::aircraft::MovementMode;
use atc_shared::{AnchorCapability, GroundAnchor, GroundAnchorId, GroundState, PushbackPlan};

use crate::error::AppError;
use crate::sessions::SessionRecord;
use crate::sim::{AircraftMotion, TrafficSnapshot};

pub(super) enum GroundCommand<'a> {
    MarkClearanceReceived,
    StartPushback {
        anchor_id: &'a GroundAnchorId,
        facing_deg: u16,
        with_startup: bool,
    },
    ApproveStartup,
    SetGroundRoute {
        anchor_ids: &'a [GroundAnchorId],
    },
    MoveGroundAircraft,
    StopGroundAircraft,
    MarkDepReady,
    MarkShutdown,
}

fn unavailable(state: GroundState) -> AppError {
    AppError::BadRequest(format!("Ground command unavailable in state {state:?}"))
}

pub(super) fn anchor_with<'a>(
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

#[expect(
    clippy::too_many_lines,
    reason = "Legacy ground command handler; scheduled for split in post-Phase 5 cleanup (#146)."
)]
pub(super) fn apply(
    rec: &mut SessionRecord,
    idx: usize,
    command: GroundCommand<'_>,
) -> Result<&'static str, AppError> {
    use GroundState::{
        Arrived, Cleared, DepReady, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
    };

    let (before, rest) = rec.aircraft.split_at_mut(idx);
    let (aircraft, after) = rest.split_first_mut().ok_or(AppError::AircraftNotFound)?;
    let id = &aircraft.aircraft_id;
    let p = &mut aircraft.physical;
    let state = p.ground_state;
    match command {
        GroundCommand::MarkClearanceReceived => {
            if state != New {
                return Err(unavailable(state));
            }
            p.ground_state = Cleared;
            Ok("mark_clearance_received")
        }
        GroundCommand::StartPushback {
            anchor_id,
            facing_deg,
            with_startup,
        } => {
            if state != Cleared {
                return Err(unavailable(state));
            }
            let anchor = anchor_with(
                &rec.anchors,
                anchor_id,
                AnchorCapability::PushbackFacing(facing_deg),
            )?;
            let plan = PushbackPlan {
                anchor_id: anchor.id.clone(),
                facing_deg,
                with_startup,
            };
            rec.motions
                .entry(id.clone())
                .or_default()
                .start_pushback(p, anchor, plan);
            p.ground_state = Pushback;
            Ok("start_pushback")
        }
        GroundCommand::ApproveStartup => {
            if !(state == Cleared
                || (state == Pushback && p.active_pushback.is_none() && p.ground_speed_kt == 0.0))
            {
                return Err(unavailable(state));
            }
            p.ground_state = Startup;
            if state == Pushback {
                p.movement_mode = MovementMode::Holding;
            }
            Ok("approve_startup")
        }
        GroundCommand::SetGroundRoute { anchor_ids } => {
            if !matches!(state, Startup | Arrived | TaxiOut | TaxiIn) {
                return Err(unavailable(state));
            }
            let route = taxi_route(&rec.anchors, anchor_ids)?;
            if matches!(state, Startup | Arrived) {
                p.draft_ground_route.clear();
                p.draft_ground_route
                    .extend(route.iter().map(|anchor| anchor.id.clone()));
            } else {
                rec.motions
                    .entry(id.clone())
                    .or_default()
                    .replace_route(p, &route, &rec.anchors);
            }
            Ok("set_ground_route")
        }
        GroundCommand::MoveGroundAircraft => {
            if !matches!(state, Startup | Arrived | TaxiOut | TaxiIn) {
                return Err(unavailable(state));
            }
            if p.movement_mode == MovementMode::Taxiing {
                return Err(AppError::BadRequest("Aircraft is already taxiing".into()));
            }
            if matches!(
                p.movement_mode,
                MovementMode::Lineup | MovementMode::TakeoffRoll | MovementMode::LandingRoll
            ) {
                return Err(AppError::BadRequest("Aircraft is on a runway roll".into()));
            }
            let others = before
                .iter()
                .chain(after.iter())
                .map(|other| TrafficSnapshot::from(&other.physical));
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
                let motion = AircraftMotion::start_taxi(p, &route, &rec.anchors, others)
                    .ok_or_else(occupied)?;
                rec.motions.insert(id.clone(), motion);
                p.draft_ground_route.clear();
            } else {
                let motion = rec
                    .motions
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
        GroundCommand::StopGroundAircraft => {
            if !matches!(state, TaxiOut | TaxiIn) {
                return Err(unavailable(state));
            }
            if let Some(motion) = rec.motions.get_mut(id) {
                motion.request_stop();
            }
            Ok("stop_ground_aircraft")
        }
        GroundCommand::MarkDepReady | GroundCommand::MarkShutdown => {
            let (target_state, target_mode, action) = match (command, state) {
                (GroundCommand::MarkDepReady, TaxiOut) => {
                    (DepReady, MovementMode::Holding, "mark_dep_ready")
                }
                (GroundCommand::MarkShutdown, TaxiIn) => {
                    (Shutdown, MovementMode::Parked, "mark_shutdown")
                }
                _ => return Err(unavailable(state)),
            };
            if p.ground_speed_kt != 0.0
                || !matches!(
                    p.movement_mode,
                    MovementMode::Parked | MovementMode::Holding
                )
            {
                return Err(AppError::BadRequest("Aircraft must be stationary".into()));
            }
            rec.motions.remove(id);
            p.active_ground_route.clear();
            p.draft_ground_route.clear();
            p.active_ground_leg_speed_kt = None;
            p.auto_stopped_for_occupancy = false;
            p.ground_state = target_state;
            p.movement_mode = target_mode;
            Ok(action)
        }
    }
}
