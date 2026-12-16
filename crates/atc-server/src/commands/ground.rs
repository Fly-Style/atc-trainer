use std::borrow::Cow;

use atc_shared::aircraft::MovementMode;
use atc_shared::rules;
use atc_shared::{AnchorCapability, GroundAnchorId, GroundState, PushbackPlan};

use crate::error::AppError;
use crate::sessions::SessionRecord;
use crate::sim::ground::{anchor_with, taxi_route};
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

fn describe_ground_command(command: &GroundCommand<'_>) -> Cow<'static, str> {
    match command {
        GroundCommand::MarkClearanceReceived => Cow::Borrowed("Marked clearance received"),
        GroundCommand::StartPushback {
            anchor_id,
            facing_deg,
            with_startup,
        } => {
            if *with_startup {
                Cow::Owned(format!(
                    "Started pushback & startup to {} facing {:03}°",
                    anchor_id.as_str(),
                    facing_deg % 360
                ))
            } else {
                Cow::Owned(format!(
                    "Started pushback to {} facing {:03}°",
                    anchor_id.as_str(),
                    facing_deg % 360
                ))
            }
        }
        GroundCommand::ApproveStartup => Cow::Borrowed("Approved engine startup"),
        GroundCommand::SetGroundRoute { anchor_ids } => {
            if anchor_ids.is_empty() {
                Cow::Borrowed("Cleared ground route")
            } else {
                let mut summary = String::with_capacity(24 + anchor_ids.len() * 10);
                summary.push_str("Assigned ground route ");
                for (idx, id) in anchor_ids.iter().enumerate() {
                    if idx > 0 {
                        summary.push_str(" -> ");
                    }
                    summary.push_str(id.as_str());
                }
                Cow::Owned(summary)
            }
        }
        GroundCommand::MoveGroundAircraft => Cow::Borrowed("Started ground movement"),
        GroundCommand::StopGroundAircraft => Cow::Borrowed("Stopped ground movement"),
        GroundCommand::MarkDepReady => Cow::Borrowed("Marked departure ready"),
        GroundCommand::MarkShutdown => Cow::Borrowed("Marked engine shutdown"),
    }
}

pub(super) fn apply(
    rec: &mut SessionRecord,
    idx: usize,
    command: GroundCommand<'_>,
) -> Result<Cow<'static, str>, AppError> {
    use GroundState::{Arrived, Cleared, DepReady, Pushback, Shutdown, Startup};

    let description = describe_ground_command(&command);
    let (before, rest) = rec.aircraft.split_at_mut(idx);
    let (aircraft, after) = rest.split_first_mut().ok_or(AppError::AircraftNotFound)?;
    let id = &aircraft.aircraft_id;
    let p = &mut aircraft.physical;
    let state = p.ground_state;
    match command {
        GroundCommand::MarkClearanceReceived => {
            rules::mark_clearance_received(p)?;
            p.ground_state = Cleared;
        }
        GroundCommand::StartPushback {
            anchor_id,
            facing_deg,
            with_startup,
        } => {
            rules::start_pushback(p)?;
            let anchor = anchor_with(
                &rec.catalog.anchors,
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
        }
        GroundCommand::ApproveStartup => {
            rules::approve_startup(p)?;
            p.ground_state = Startup;
            if state == Pushback {
                p.movement_mode = MovementMode::Holding;
            }
        }
        GroundCommand::SetGroundRoute { anchor_ids } => {
            rules::set_ground_route(p)?;
            let route = taxi_route(&rec.catalog.anchors, anchor_ids)?;
            if matches!(state, Startup | Arrived) {
                p.draft_ground_route.clear();
                p.draft_ground_route
                    .extend(route.iter().map(|anchor| anchor.id.clone()));
            } else {
                rec.motions
                    .entry(id.clone())
                    .or_default()
                    .replace_route(p, &route, &rec.catalog.anchors);
            }
        }
        GroundCommand::MoveGroundAircraft => {
            let next_state = rules::move_ground(p)?;
            let others = before
                .iter()
                .chain(after.iter())
                .map(|other| TrafficSnapshot::from(&other.physical));
            let starting = matches!(state, Startup | Arrived);
            let occupied =
                || AppError::BadRequest("Occupied anchor within 35 m on the ground route".into());
            if starting {
                let route = taxi_route(&rec.catalog.anchors, &p.draft_ground_route)?;
                let motion = AircraftMotion::start_taxi(p, &route, &rec.catalog.anchors, others)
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
            p.ground_state = next_state;
        }
        GroundCommand::StopGroundAircraft => {
            rules::stop_ground(p)?;
            if let Some(motion) = rec.motions.get_mut(id) {
                motion.request_stop();
            }
        }
        GroundCommand::MarkDepReady | GroundCommand::MarkShutdown => {
            let (target_state, target_mode) = match command {
                GroundCommand::MarkDepReady => {
                    rules::mark_dep_ready(p)?;
                    (DepReady, MovementMode::Holding)
                }
                GroundCommand::MarkShutdown => {
                    rules::mark_shutdown(p)?;
                    (Shutdown, MovementMode::Parked)
                }
                _ => unreachable!(),
            };
            rec.motions.remove(id);
            p.active_ground_route.clear();
            p.draft_ground_route.clear();
            p.active_ground_leg_speed_kt = None;
            p.auto_stopped_for_occupancy = false;
            p.ground_state = target_state;
            p.movement_mode = target_mode;
        }
    }
    Ok(description)
}
