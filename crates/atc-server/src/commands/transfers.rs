use atc_shared::aircraft::{LabelControlState, PendingTransfer};
use atc_shared::ids::AtcCallsign;
use atc_shared::role::StudentPositionType;
use atc_shared::session::AtcPosition;

use crate::error::AppError;
use crate::sessions::SessionRecord;

/// Resolve a callsign case-insensitively against the session's authoritative `[ATC]` catalog.
fn resolve_atc_position<'a>(
    rec: &'a SessionRecord,
    raw: &str,
) -> Result<&'a AtcPosition, AppError> {
    let wanted = raw.trim();
    if wanted.is_empty() {
        return Err(AppError::BadRequest(
            "ATC position callsign must not be empty".into(),
        ));
    }
    rec.atc_positions
        .iter()
        .find(|pos| pos.callsign.as_str().eq_ignore_ascii_case(wanted))
        .ok_or_else(|| AppError::BadRequest(format!("Unknown ATC position {wanted}")))
}

fn resolve_emulated_neighbor<'a>(
    emulated_neighbors: &'a [AtcCallsign],
    raw: &str,
) -> Result<&'a AtcCallsign, AppError> {
    let wanted = raw.trim();
    emulated_neighbors
        .iter()
        .find(|pos| pos.as_str().eq_ignore_ascii_case(wanted))
        .ok_or_else(|| AppError::BadRequest(format!("Neighbor position {wanted} is not online")))
}

fn is_emulated(emulated_neighbors: &[AtcCallsign], callsign: &AtcCallsign) -> bool {
    emulated_neighbors
        .iter()
        .any(|pos| pos.as_str().eq_ignore_ascii_case(callsign.as_str()))
}

fn cancel_pending_transfers_for_offline_neighbors(rec: &mut SessionRecord) {
    let mut cancelled_indices = Vec::new();
    for (idx, aircraft) in rec.aircraft.iter_mut().enumerate() {
        let should_cancel = match aircraft.student.pending_transfer.as_ref() {
            Some(PendingTransfer::Inbound { from_position }) => {
                !is_emulated(&rec.emulated_neighbors, from_position)
            }
            Some(PendingTransfer::Outbound { to_position }) => {
                !is_emulated(&rec.emulated_neighbors, to_position)
            }
            None => false,
        };
        if should_cancel {
            aircraft.student.pending_transfer = None;
            cancelled_indices.push(idx);
        }
    }
    for idx in cancelled_indices {
        let _ = super::queue_aircraft_updated(rec, idx);
    }
}

/// Student logs into a specific `[ATC]` position callsign from the session catalog.
///
/// Updates `student_position.{position_callsign, frequency_mhz, position_type}`, removes
/// any colliding entry from `emulated_neighbors` (auto-canceling pending transfers with
/// that callsign), and queues incremental `SessionUpdated` + affected `AircraftUpdated` events.
pub(super) fn select_position(
    rec: &mut SessionRecord,
    callsign: &str,
) -> Result<AtcCallsign, AppError> {
    if rec.student_position.is_none() {
        return Err(AppError::StudentPositionMissing);
    }
    let (canonical, frequency_mhz) = {
        let matched = resolve_atc_position(rec, callsign)?;
        (matched.callsign.clone(), matched.frequency_mhz.clone())
    };
    let derived_type = StudentPositionType::from_callsign(canonical.as_str());

    let updated_position = {
        let pos = rec
            .student_position
            .as_mut()
            .ok_or(AppError::StudentPositionMissing)?;
        pos.position_callsign = Some(canonical.clone());
        pos.frequency_mhz = Some(frequency_mhz);
        pos.position_type = derived_type;
        pos.clone()
    };

    let before_neighbors = rec.emulated_neighbors.len();
    rec.emulated_neighbors
        .retain(|neighbor| !neighbor.as_str().eq_ignore_ascii_case(canonical.as_str()));
    let neighbors_changed = rec.emulated_neighbors.len() != before_neighbors;
    let emulated_delta = neighbors_changed.then(|| rec.emulated_neighbors.clone());

    rec.queue_session_delta(Some(updated_position), emulated_delta);
    if neighbors_changed {
        cancel_pending_transfers_for_offline_neighbors(rec);
    }
    Ok(canonical)
}

/// Instructor sets the active list of emulated neighbor `[ATC]` positions.
///
/// Validates every callsign against the session catalog, rejects claiming the student's
/// active callsign, deduplicates case-insensitively preserving order, and auto-cancels
/// any pending transfers whose neighbor was taken offline.
pub(super) fn set_emulated_neighbors(
    rec: &mut SessionRecord,
    positions: &[AtcCallsign],
) -> Result<usize, AppError> {
    let student_callsign = rec
        .student_position
        .as_ref()
        .and_then(|pos| pos.position_callsign.as_ref())
        .map(AtcCallsign::as_str);

    let mut normalized: Vec<AtcCallsign> = Vec::with_capacity(positions.len());
    for raw in positions {
        let matched = resolve_atc_position(rec, raw.as_str())?;
        let callsign = &matched.callsign;
        if student_callsign.is_some_and(|student| student.eq_ignore_ascii_case(callsign.as_str())) {
            return Err(AppError::BadRequest(format!(
                "Cannot emulate student's active position {callsign}"
            )));
        }
        if !normalized
            .iter()
            .any(|existing| existing.as_str().eq_ignore_ascii_case(callsign.as_str()))
        {
            normalized.push(callsign.clone());
        }
    }

    let count = normalized.len();
    rec.emulated_neighbors.clone_from(&normalized);
    rec.queue_session_delta(None, Some(normalized));
    cancel_pending_transfers_for_offline_neighbors(rec);
    Ok(count)
}

/// Student assumes a `Free` aircraft that has no pending transfer.
pub(super) fn assume_aircraft(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<&'static str, AppError> {
    let student = &mut rec.aircraft[idx].student;
    if student.label_control != LabelControlState::Free || student.pending_transfer.is_some() {
        return Err(AppError::BadRequest(
            "Aircraft can only be assumed when Free with no pending transfer".into(),
        ));
    }
    student.label_control = LabelControlState::Assumed;
    student.transferred_to = None;
    Ok("assumed")
}

/// Student releases an `Assumed` aircraft that has no pending transfer back to `Free`.
pub(super) fn release_aircraft(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<&'static str, AppError> {
    let student = &mut rec.aircraft[idx].student;
    if student.label_control != LabelControlState::Assumed || student.pending_transfer.is_some() {
        return Err(AppError::BadRequest(
            "Aircraft can only be released when Assumed with no pending transfer".into(),
        ));
    }
    student.label_control = LabelControlState::Free;
    Ok("released")
}

/// Student accepts an inbound transfer offer from an emulated neighbor.
pub(super) fn accept_transfer(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<&'static str, AppError> {
    let student = &mut rec.aircraft[idx].student;
    if !matches!(
        student.pending_transfer,
        Some(PendingTransfer::Inbound { .. })
    ) {
        return Err(AppError::BadRequest(
            "Aircraft has no pending inbound transfer to accept".into(),
        ));
    }
    student.label_control = LabelControlState::Assumed;
    student.pending_transfer = None;
    student.transferred_to = None;
    Ok("transfer accepted")
}

fn clear_pending_inbound(
    rec: &mut SessionRecord,
    idx: usize,
    ok_msg: &'static str,
    err_msg: &'static str,
) -> Result<&'static str, AppError> {
    let student = &mut rec.aircraft[idx].student;
    if !matches!(
        student.pending_transfer,
        Some(PendingTransfer::Inbound { .. })
    ) {
        return Err(AppError::BadRequest(err_msg.into()));
    }
    student.pending_transfer = None;
    Ok(ok_msg)
}

fn clear_pending_outbound(
    rec: &mut SessionRecord,
    idx: usize,
    ok_msg: &'static str,
    err_msg: &'static str,
) -> Result<&'static str, AppError> {
    let student = &mut rec.aircraft[idx].student;
    if !matches!(
        student.pending_transfer,
        Some(PendingTransfer::Outbound { .. })
    ) {
        return Err(AppError::BadRequest(err_msg.into()));
    }
    student.pending_transfer = None;
    Ok(ok_msg)
}

/// Student rejects an inbound transfer offer, restoring prior `label_control` and `transferred_to`.
pub(super) fn reject_transfer(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<&'static str, AppError> {
    clear_pending_inbound(
        rec,
        idx,
        "transfer rejected",
        "Aircraft has no pending inbound transfer to reject",
    )
}

/// Student initiates an outbound transfer of an `Assumed` aircraft to an active emulated neighbor.
pub(super) fn initiate_outbound_transfer(
    rec: &mut SessionRecord,
    idx: usize,
    target_position: &str,
) -> Result<AtcCallsign, AppError> {
    let canonical = resolve_emulated_neighbor(&rec.emulated_neighbors, target_position)?.clone();
    let student = &mut rec.aircraft[idx].student;
    if student.label_control != LabelControlState::Assumed || student.pending_transfer.is_some() {
        return Err(AppError::BadRequest(
            "Outbound transfer requires an Assumed aircraft with no pending transfer".into(),
        ));
    }
    student.pending_transfer = Some(PendingTransfer::Outbound {
        to_position: canonical.clone(),
    });
    Ok(canonical)
}

/// Student cancels an outbound transfer offer while keeping the aircraft `Assumed`.
pub(super) fn cancel_outbound_transfer(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<&'static str, AppError> {
    clear_pending_outbound(
        rec,
        idx,
        "transfer cancelled",
        "Aircraft has no pending outbound transfer to cancel",
    )
}

/// Instructor initiates an inbound transfer from an active emulated neighbor to the student.
pub(super) fn initiate_inbound_transfer(
    rec: &mut SessionRecord,
    idx: usize,
    from_position: &str,
) -> Result<AtcCallsign, AppError> {
    let canonical = resolve_emulated_neighbor(&rec.emulated_neighbors, from_position)?.clone();
    let student = &mut rec.aircraft[idx].student;
    if student.label_control == LabelControlState::Assumed || student.pending_transfer.is_some() {
        return Err(AppError::BadRequest(
            "Inbound transfer requires a non-Assumed aircraft with no pending transfer".into(),
        ));
    }
    student.pending_transfer = Some(PendingTransfer::Inbound {
        from_position: canonical.clone(),
    });
    Ok(canonical)
}

/// Instructor cancels an inbound transfer offer, restoring prior `label_control` and `transferred_to`.
pub(super) fn cancel_inbound_transfer(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<&'static str, AppError> {
    clear_pending_inbound(
        rec,
        idx,
        "inbound transfer cancelled",
        "Aircraft has no pending inbound transfer to cancel",
    )
}

/// Instructor accepts a student's pending outbound transfer on behalf of the target neighbor.
pub(super) fn accept_outbound_transfer(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<AtcCallsign, AppError> {
    let student = &mut rec.aircraft[idx].student;
    let target = match student.pending_transfer.take() {
        Some(PendingTransfer::Outbound { to_position }) => to_position,
        other => {
            student.pending_transfer = other;
            return Err(AppError::BadRequest(
                "Aircraft has no pending outbound transfer to accept".into(),
            ));
        }
    };
    student.label_control = LabelControlState::Transferred;
    student.transferred_to = Some(target.clone());
    Ok(target)
}

/// Instructor rejects a student's pending outbound transfer; aircraft remains `Assumed`.
pub(super) fn reject_outbound_transfer(
    rec: &mut SessionRecord,
    idx: usize,
) -> Result<&'static str, AppError> {
    clear_pending_outbound(
        rec,
        idx,
        "outbound transfer rejected",
        "Aircraft has no pending outbound transfer to reject",
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use atc_shared::aircraft::{LabelControlState, PendingTransfer, StudentStatus};
    use atc_shared::ids::{AircraftId, PositionId, SectorId, SessionHash, SessionId, TrainerId};
    use atc_shared::protocol::{ServerEvent, StudentCommand, TrainerCommand};
    use atc_shared::role::StudentPositionType;
    use atc_shared::session::{
        AtcPosition, ConnectionState, SessionStatus, StudentPosition, TrainerInfo,
    };
    use tokio::sync::broadcast;

    use crate::commands::{handle_student_command, handle_trainer_command};
    use crate::config::ServerConfig;
    use crate::error::AppError;
    use crate::logging::SessionLog;
    use crate::sessions::{SessionRecord, SessionRegistry, SessionSeed};
    use atc_shared::ids::AtcCallsign;
    use atc_shared::session::SessionCatalog;

    fn sample_session() -> Arc<Mutex<SessionRecord>> {
        let (broadcaster, _) = broadcast::channel(16);
        let file = atc_shared::scenario::ScenarioFile::from_toml_str(include_str!(
            "../../../../docs/scenario-gnd-36-medium.toml"
        ))
        .unwrap();
        let mut resolved = crate::scenario::resolve_standalone_scenario(&file)
            .unwrap()
            .aircraft;
        let mut ac1 = resolved.remove(0);
        ac1.aircraft_id = AircraftId::new("ac_1");
        ac1.student.label_control = LabelControlState::Free;
        ac1.student.status = StudentStatus::Cleared;
        ac1.student.assigned_runway = Some("36R".into());
        ac1.student.assigned_squawk = Some("4123".into());
        ac1.student.scratchpad = Some("HP B".into());

        let mut ac2 = resolved.remove(0);
        ac2.aircraft_id = AircraftId::new("ac_2");
        ac2.student.label_control = LabelControlState::Assumed;
        ac2.student.status = StudentStatus::TaxiOut;
        ac2.student.assigned_runway = Some("36R".into());
        ac2.student.scratchpad = Some("TWY A".into());

        let atc_positions = vec![
            AtcPosition {
                callsign: "UKBB_DEL".into(),
                frequency_mhz: "130.275".into(),
            },
            AtcPosition {
                callsign: "UKBB_GND".into(),
                frequency_mhz: "118.050".into(),
            },
            AtcPosition {
                callsign: "UKBB_1_TWR".into(),
                frequency_mhz: "119.300".into(),
            },
            AtcPosition {
                callsign: "UKBU_CTR".into(),
                frequency_mhz: "136.400".into(),
            },
        ];

        Arc::new(Mutex::new(SessionRecord {
            anchors: Vec::new(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
            motions: Default::default(),
            session_id: SessionId::new("sess_trf"),
            session_hash: SessionHash::new("join-TRF"),
            name: "transfer-test".into(),
            status: SessionStatus::Running,
            sector_id: SectorId::new("sec_test"),
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
            atc_positions,
            emulated_neighbors: Vec::new(),
            student_position: Some(StudentPosition {
                position_id: PositionId::new("pos_trf"),
                position_type: StudentPositionType::Gnd,
                position_callsign: None,
                frequency_mhz: None,
                occupied: true,
                connection_state: ConnectionState::Connected,
            }),
            trainers: vec![TrainerInfo {
                trainer_id: TrainerId::new("tr_1"),
                connected: true,
            }],
            aircraft: vec![ac1, ac2],
            active_runway: "36R".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            revision: 1,
            broadcaster,
            log: Arc::new(SessionLog::new(SessionId::new("sess_trf"), None).unwrap()),
            sim_task: None,
            events: Default::default(),
            position_track_elapsed_secs: 0.0,
        }))
    }

    #[test]
    fn select_position_updates_callsign_frequency_type_and_clears_colliding_neighbor() {
        let arc = sample_session();
        let mut rx = arc.lock().unwrap().broadcaster.subscribe();

        // Unknown / empty position is rejected without mutating revision.
        assert!(matches!(
            handle_student_command(
                &arc,
                StudentCommand::SelectPosition {
                    callsign: "NOPE_GND".into(),
                },
            ),
            Err(AppError::BadRequest(_))
        ));
        assert_eq!(arc.lock().unwrap().revision, 1);

        // Enable DEL and TWR as emulated neighbors and start transfers with both.
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::SetEmulatedNeighbors {
                positions: vec!["ukbb_del".into(), "UKBB_1_TWR".into(), "UKBB_DEL".into()],
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().emulated_neighbors,
            [AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR")]
        );
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: AircraftId::new("ac_1"),
                from_position: "ukbb_del".into(),
            },
        )
        .unwrap();
        handle_student_command(
            &arc,
            StudentCommand::InitiateTransfer {
                aircraft_id: AircraftId::new("ac_2"),
                target_position: "UKBB_1_TWR".into(),
            },
        )
        .unwrap();
        while rx.try_recv().is_ok() {}

        // Student logs into UKBB_DEL: removes UKBB_DEL from emulated_neighbors and cancels ac_1's
        // inbound transfer while leaving ac_2's outbound transfer to UKBB_1_TWR untouched.
        handle_student_command(
            &arc,
            StudentCommand::SelectPosition {
                callsign: " ukbb_del ".into(),
            },
        )
        .unwrap();

        {
            let rec = arc.lock().unwrap();
            let pos = rec.student_position.as_ref().unwrap();
            assert_eq!(
                pos.position_callsign.as_ref().map(AtcCallsign::as_str),
                Some("UKBB_DEL")
            );
            assert_eq!(pos.frequency_mhz.as_deref(), Some("130.275"));
            assert_eq!(pos.position_type, StudentPositionType::Del);
            assert_eq!(rec.emulated_neighbors, [AtcCallsign::new("UKBB_1_TWR")]);
            assert_eq!(rec.aircraft[0].student.pending_transfer, None);
            assert_eq!(
                rec.aircraft[1].student.pending_transfer,
                Some(PendingTransfer::Outbound {
                    to_position: "UKBB_1_TWR".into(),
                })
            );
        }

        // SessionUpdated carries both student_position and updated emulated_neighbors,
        // followed by AircraftUpdated for ac_1.
        let ev1 = rx.try_recv().unwrap();
        let ServerEvent::SessionUpdated(update) = &*ev1 else {
            panic!("expected SessionUpdated, got {ev1:?}");
        };
        assert_eq!(
            update
                .student_position
                .as_ref()
                .and_then(|p| p.position_callsign.as_ref())
                .map(AtcCallsign::as_str),
            Some("UKBB_DEL")
        );
        assert_eq!(
            update.emulated_neighbors.as_deref(),
            Some(&[AtcCallsign::new("UKBB_1_TWR")][..])
        );
        let ev2 = rx.try_recv().unwrap();
        assert!(matches!(
            &*ev2,
            ServerEvent::AircraftUpdated(p) if p.aircraft.aircraft_id.as_str() == "ac_1"
        ));
        assert!(rx.try_recv().is_err());

        // Switching to TWR/CTR derives Twr.
        handle_student_command(
            &arc,
            StudentCommand::SelectPosition {
                callsign: "UKBU_CTR".into(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock()
                .unwrap()
                .student_position
                .as_ref()
                .unwrap()
                .position_type,
            StudentPositionType::Twr
        );
    }

    #[tokio::test]
    async fn select_position_uses_airport_fallback_when_atc_catalog_is_empty() {
        let registry = SessionRegistry::new();
        let arc = registry
            .create_seeded(
                &ServerConfig::test_default(),
                "fallback-test".into(),
                TrainerId::new("tr_1"),
                None,
                Some(SessionSeed {
                    airport_icao: Some("UKBB".into()),
                    aircraft: Vec::new(),
                    active_runway: "36R".into(),
                    metar: String::new(),
                    transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
                }),
                SessionCatalog::default(),
            )
            .unwrap();
        arc.lock().unwrap().student_position = Some(StudentPosition {
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Gnd,
            position_callsign: None,
            frequency_mhz: None,
            occupied: true,
            connection_state: ConnectionState::Connected,
        });

        handle_student_command(
            &arc,
            StudentCommand::SelectPosition {
                callsign: "ukbb_gnd".into(),
            },
        )
        .unwrap();
        let rec = arc.lock().unwrap();
        let pos = rec.student_position.as_ref().unwrap();
        assert_eq!(
            pos.position_callsign.as_ref().map(AtcCallsign::as_str),
            Some("UKBB_GND")
        );
        assert_eq!(pos.position_type, StudentPositionType::Gnd);
        assert!(pos.frequency_mhz.is_some());
    }

    #[test]
    fn set_emulated_neighbors_rejects_student_position_and_auto_cancels_offline_transfers() {
        let arc = sample_session();
        handle_student_command(
            &arc,
            StudentCommand::SelectPosition {
                callsign: "UKBB_GND".into(),
            },
        )
        .unwrap();
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::SetEmulatedNeighbors {
                positions: vec!["UKBB_DEL".into(), "UKBB_1_TWR".into()],
            },
        )
        .unwrap();

        // Attempting to claim the student's active position or an unknown callsign fails atomically.
        for invalid in [
            vec!["UKBB_DEL".into(), "ukbb_gnd".into()],
            vec!["UNKNOWN_TWR".into()],
        ] {
            let before_rev = arc.lock().unwrap().revision;
            assert!(matches!(
                handle_trainer_command(
                    &arc,
                    "tr_1",
                    TrainerCommand::SetEmulatedNeighbors { positions: invalid },
                ),
                Err(AppError::BadRequest(_))
            ));
            let rec = arc.lock().unwrap();
            assert_eq!(rec.revision, before_rev);
            assert_eq!(
                rec.emulated_neighbors,
                [AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR")]
            );
        }

        // Start inbound transfer from UKBB_DEL on ac_1 and outbound transfer to UKBB_1_TWR on ac_2.
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: AircraftId::new("ac_1"),
                from_position: "UKBB_DEL".into(),
            },
        )
        .unwrap();
        handle_student_command(
            &arc,
            StudentCommand::InitiateTransfer {
                aircraft_id: AircraftId::new("ac_2"),
                target_position: "UKBB_1_TWR".into(),
            },
        )
        .unwrap();

        let ac1_phys = arc.lock().unwrap().aircraft[0].physical.clone();
        let ac2_phys = arc.lock().unwrap().aircraft[1].physical.clone();

        // Take both neighbors offline -> both pending transfers auto-cancel cleanly.
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::SetEmulatedNeighbors {
                positions: Vec::new(),
            },
        )
        .unwrap();

        let rec = arc.lock().unwrap();
        assert!(rec.emulated_neighbors.is_empty());
        assert_eq!(
            rec.aircraft[0].student.label_control,
            LabelControlState::Free
        );
        assert_eq!(rec.aircraft[0].student.pending_transfer, None);
        assert_eq!(rec.aircraft[0].student.status, StudentStatus::Cleared);
        assert_eq!(rec.aircraft[0].student.scratchpad.as_deref(), Some("HP B"));
        assert_eq!(rec.aircraft[0].physical, ac1_phys);

        assert_eq!(
            rec.aircraft[1].student.label_control,
            LabelControlState::Assumed
        );
        assert_eq!(rec.aircraft[1].student.pending_transfer, None);
        assert_eq!(rec.aircraft[1].student.status, StudentStatus::TaxiOut);
        assert_eq!(rec.aircraft[1].student.scratchpad.as_deref(), Some("TWY A"));
        assert_eq!(rec.aircraft[1].physical, ac2_phys);
    }

    #[test]
    fn transfer_state_machine_enforces_every_legal_and_illegal_transition() {
        let arc = sample_session();
        let id = AircraftId::new("ac_1");
        let (phys_before, marks_before) = {
            let rec = arc.lock().unwrap();
            let ac = &rec.aircraft[0];
            (
                ac.physical.clone(),
                (
                    ac.student.status,
                    ac.student.assigned_runway.clone(),
                    ac.student.assigned_squawk.clone(),
                    ac.student.scratchpad.clone(),
                ),
            )
        };

        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::SetEmulatedNeighbors {
                positions: vec!["UKBB_DEL".into(), "UKBB_1_TWR".into()],
            },
        )
        .unwrap();

        // --- State: Free ---
        // Illegal in Free: ReleaseAircraft, AcceptTransfer, RejectTransfer, InitiateTransfer,
        // CancelTransfer, CancelInboundTransfer, AcceptOutboundTransfer, RejectOutboundTransfer,
        // offline inbound.
        for cmd in [
            StudentCommand::ReleaseAircraft {
                aircraft_id: id.clone(),
            },
            StudentCommand::AcceptTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::RejectTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::InitiateTransfer {
                aircraft_id: id.clone(),
                target_position: "UKBB_1_TWR".into(),
            },
            StudentCommand::CancelTransfer {
                aircraft_id: id.clone(),
            },
        ] {
            assert!(matches!(
                handle_student_command(&arc, cmd),
                Err(AppError::BadRequest(_))
            ));
        }
        for cmd in [
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBU_CTR".into(), // offline
            },
            TrainerCommand::CancelInboundTransfer {
                aircraft_id: id.clone(),
            },
            TrainerCommand::AcceptOutboundTransfer {
                aircraft_id: id.clone(),
            },
            TrainerCommand::RejectOutboundTransfer {
                aircraft_id: id.clone(),
            },
        ] {
            assert!(matches!(
                handle_trainer_command(&arc, "tr_1", cmd),
                Err(AppError::BadRequest(_))
            ));
        }

        // Free -> PendingInbound -> RejectTransfer -> Free
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_DEL".into(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.pending_transfer,
            Some(PendingTransfer::Inbound {
                from_position: "UKBB_DEL".into(),
            })
        );
        // Illegal in PendingInbound: AssumeAircraft, ReleaseAircraft, InitiateTransfer,
        // CancelTransfer, duplicate InitiateInboundTransfer, AcceptOutboundTransfer,
        // RejectOutboundTransfer.
        for cmd in [
            StudentCommand::AssumeAircraft {
                aircraft_id: id.clone(),
            },
            StudentCommand::ReleaseAircraft {
                aircraft_id: id.clone(),
            },
            StudentCommand::InitiateTransfer {
                aircraft_id: id.clone(),
                target_position: "UKBB_1_TWR".into(),
            },
            StudentCommand::CancelTransfer {
                aircraft_id: id.clone(),
            },
        ] {
            assert!(matches!(
                handle_student_command(&arc, cmd),
                Err(AppError::BadRequest(_))
            ));
        }
        for cmd in [
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_1_TWR".into(),
            },
            TrainerCommand::AcceptOutboundTransfer {
                aircraft_id: id.clone(),
            },
            TrainerCommand::RejectOutboundTransfer {
                aircraft_id: id.clone(),
            },
        ] {
            assert!(matches!(
                handle_trainer_command(&arc, "tr_1", cmd),
                Err(AppError::BadRequest(_))
            ));
        }
        handle_student_command(
            &arc,
            StudentCommand::RejectTransfer {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.label_control,
            LabelControlState::Free
        );
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.pending_transfer,
            None
        );

        // Free -> PendingInbound -> CancelInboundTransfer -> Free
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_DEL".into(),
            },
        )
        .unwrap();
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::CancelInboundTransfer {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.label_control,
            LabelControlState::Free
        );
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.pending_transfer,
            None
        );

        // Free -> PendingInbound -> AcceptTransfer -> Assumed
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_DEL".into(),
            },
        )
        .unwrap();
        handle_student_command(
            &arc,
            StudentCommand::AcceptTransfer {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.label_control,
            LabelControlState::Assumed
        );
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.pending_transfer,
            None
        );
        assert_eq!(arc.lock().unwrap().aircraft[0].student.transferred_to, None);

        // --- State: Assumed ---
        // Legal: Assumed -> ReleaseAircraft -> Free -> AssumeAircraft -> Assumed
        handle_student_command(
            &arc,
            StudentCommand::ReleaseAircraft {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.label_control,
            LabelControlState::Free
        );
        handle_student_command(
            &arc,
            StudentCommand::AssumeAircraft {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.label_control,
            LabelControlState::Assumed
        );

        // Illegal in Assumed: AssumeAircraft, AcceptTransfer, RejectTransfer, CancelTransfer,
        // InitiateTransfer to offline neighbor, InitiateInboundTransfer, CancelInboundTransfer,
        // AcceptOutboundTransfer, RejectOutboundTransfer.
        for cmd in [
            StudentCommand::AssumeAircraft {
                aircraft_id: id.clone(),
            },
            StudentCommand::AcceptTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::RejectTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::CancelTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::InitiateTransfer {
                aircraft_id: id.clone(),
                target_position: "UKBU_CTR".into(), // offline
            },
        ] {
            assert!(matches!(
                handle_student_command(&arc, cmd),
                Err(AppError::BadRequest(_))
            ));
        }
        for cmd in [
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_DEL".into(),
            },
            TrainerCommand::CancelInboundTransfer {
                aircraft_id: id.clone(),
            },
            TrainerCommand::AcceptOutboundTransfer {
                aircraft_id: id.clone(),
            },
            TrainerCommand::RejectOutboundTransfer {
                aircraft_id: id.clone(),
            },
        ] {
            assert!(matches!(
                handle_trainer_command(&arc, "tr_1", cmd),
                Err(AppError::BadRequest(_))
            ));
        }

        // Assumed -> PendingOutbound -> CancelTransfer -> Assumed
        handle_student_command(
            &arc,
            StudentCommand::InitiateTransfer {
                aircraft_id: id.clone(),
                target_position: "UKBB_1_TWR".into(),
            },
        )
        .unwrap();
        // Illegal in PendingOutbound: AssumeAircraft, ReleaseAircraft, AcceptTransfer,
        // RejectTransfer, duplicate InitiateTransfer, InitiateInboundTransfer,
        // CancelInboundTransfer.
        for cmd in [
            StudentCommand::AssumeAircraft {
                aircraft_id: id.clone(),
            },
            StudentCommand::ReleaseAircraft {
                aircraft_id: id.clone(),
            },
            StudentCommand::AcceptTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::RejectTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::InitiateTransfer {
                aircraft_id: id.clone(),
                target_position: "UKBB_DEL".into(),
            },
        ] {
            assert!(matches!(
                handle_student_command(&arc, cmd),
                Err(AppError::BadRequest(_))
            ));
        }
        for cmd in [
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_DEL".into(),
            },
            TrainerCommand::CancelInboundTransfer {
                aircraft_id: id.clone(),
            },
        ] {
            assert!(matches!(
                handle_trainer_command(&arc, "tr_1", cmd),
                Err(AppError::BadRequest(_))
            ));
        }
        handle_student_command(
            &arc,
            StudentCommand::CancelTransfer {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.label_control,
            LabelControlState::Assumed
        );
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.pending_transfer,
            None
        );

        // Assumed -> PendingOutbound -> RejectOutboundTransfer -> Assumed
        handle_student_command(
            &arc,
            StudentCommand::InitiateTransfer {
                aircraft_id: id.clone(),
                target_position: "UKBB_1_TWR".into(),
            },
        )
        .unwrap();
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::RejectOutboundTransfer {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.label_control,
            LabelControlState::Assumed
        );
        assert_eq!(
            arc.lock().unwrap().aircraft[0].student.pending_transfer,
            None
        );

        // Assumed -> PendingOutbound -> AcceptOutboundTransfer -> Transferred
        handle_student_command(
            &arc,
            StudentCommand::InitiateTransfer {
                aircraft_id: id.clone(),
                target_position: "ukbb_1_twr".into(),
            },
        )
        .unwrap();
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::AcceptOutboundTransfer {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        {
            let rec = arc.lock().unwrap();
            assert_eq!(
                rec.aircraft[0].student.label_control,
                LabelControlState::Transferred
            );
            assert_eq!(
                rec.aircraft[0]
                    .student
                    .transferred_to
                    .as_ref()
                    .map(AtcCallsign::as_str),
                Some("UKBB_1_TWR")
            );
            assert_eq!(rec.aircraft[0].student.pending_transfer, None);
        }

        // --- State: Transferred ---
        // Illegal in Transferred: AssumeAircraft, ReleaseAircraft, AcceptTransfer, RejectTransfer,
        // InitiateTransfer, CancelTransfer, CancelInboundTransfer, AcceptOutboundTransfer,
        // RejectOutboundTransfer.
        for cmd in [
            StudentCommand::AssumeAircraft {
                aircraft_id: id.clone(),
            },
            StudentCommand::ReleaseAircraft {
                aircraft_id: id.clone(),
            },
            StudentCommand::AcceptTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::RejectTransfer {
                aircraft_id: id.clone(),
            },
            StudentCommand::InitiateTransfer {
                aircraft_id: id.clone(),
                target_position: "UKBB_DEL".into(),
            },
            StudentCommand::CancelTransfer {
                aircraft_id: id.clone(),
            },
        ] {
            assert!(matches!(
                handle_student_command(&arc, cmd),
                Err(AppError::BadRequest(_))
            ));
        }
        for cmd in [
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBU_CTR".into(), // offline
            },
            TrainerCommand::CancelInboundTransfer {
                aircraft_id: id.clone(),
            },
            TrainerCommand::AcceptOutboundTransfer {
                aircraft_id: id.clone(),
            },
            TrainerCommand::RejectOutboundTransfer {
                aircraft_id: id.clone(),
            },
        ] {
            assert!(matches!(
                handle_trainer_command(&arc, "tr_1", cmd),
                Err(AppError::BadRequest(_))
            ));
        }

        // Transferred -> PendingInbound -> RejectTransfer -> Transferred (preserving transferred_to)
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_1_TWR".into(),
            },
        )
        .unwrap();
        handle_student_command(
            &arc,
            StudentCommand::RejectTransfer {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        {
            let rec = arc.lock().unwrap();
            assert_eq!(
                rec.aircraft[0].student.label_control,
                LabelControlState::Transferred
            );
            assert_eq!(
                rec.aircraft[0]
                    .student
                    .transferred_to
                    .as_ref()
                    .map(AtcCallsign::as_str),
                Some("UKBB_1_TWR")
            );
            assert_eq!(rec.aircraft[0].student.pending_transfer, None);
        }

        // Transferred -> PendingInbound -> CancelInboundTransfer -> Transferred (preserving transferred_to)
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_1_TWR".into(),
            },
        )
        .unwrap();
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::CancelInboundTransfer {
                aircraft_id: id.clone(),
            },
        )
        .unwrap();
        {
            let rec = arc.lock().unwrap();
            assert_eq!(
                rec.aircraft[0].student.label_control,
                LabelControlState::Transferred
            );
            assert_eq!(
                rec.aircraft[0]
                    .student
                    .transferred_to
                    .as_ref()
                    .map(AtcCallsign::as_str),
                Some("UKBB_1_TWR")
            );
        }

        // Transferred -> PendingInbound -> AcceptTransfer -> Assumed (clears transferred_to)
        handle_trainer_command(
            &arc,
            "tr_1",
            TrainerCommand::InitiateInboundTransfer {
                aircraft_id: id.clone(),
                from_position: "UKBB_1_TWR".into(),
            },
        )
        .unwrap();
        handle_student_command(&arc, StudentCommand::AcceptTransfer { aircraft_id: id }).unwrap();

        let rec = arc.lock().unwrap();
        let ac = &rec.aircraft[0];
        assert_eq!(ac.student.label_control, LabelControlState::Assumed);
        assert_eq!(ac.student.pending_transfer, None);
        assert_eq!(ac.student.transferred_to, None);
        assert_eq!(ac.physical, phys_before);
        assert_eq!(
            (
                ac.student.status,
                ac.student.assigned_runway.clone(),
                ac.student.assigned_squawk.clone(),
                ac.student.scratchpad.clone(),
            ),
            marks_before
        );
    }
}
