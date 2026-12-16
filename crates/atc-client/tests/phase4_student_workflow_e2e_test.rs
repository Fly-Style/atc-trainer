//! End-to-end Phase 4 verification driving the real embedded host (`host::spawn`),
//! dual WebSocket clients (instructor + student), and real `WorkspaceState`
//! transitions + core projections against the checked-in `ukbb-ground-sample.toml`
//! scenario and a self-contained synthetic UKBU sector package.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use atc_client::core::flight_plan::{self, EMPTY_FIELD};
use atc_client::core::instructor::action::AircraftAction;
use atc_client::core::instructor::context::OpsContext;
use atc_client::core::instructor::menu::MenuAction;
use atc_client::core::instructor::panel::{self as control_panel, ControlPanelAction};
use atc_client::core::instructor::transfer::{self as transfers, ControlVisualState};
use atc_client::core::lists::{self, ListFilter, ListQuery, SidMatch, TrafficListKind};
use atc_client::core::map::traffic;
use atc_client::core::role::{ClientRole, StudentRoleState};
use atc_client::core::student::marks::{EditableListCell, ASSUME_TO_EDIT_HINT};
use atc_client::core::student::menu::{self as student_menu, StudentMenuAction};
use atc_client::core::visibility::AircraftVisibilityPolicy;
use atc_client::core::workspace::{
    AtcNeighborsIntent, HostStartedPayload, ListIntent, RuntimeEvent, UserIntent, WorkspaceConfig,
    WorkspaceEffect, WorkspaceState,
};
use atc_client::host;
use atc_client::sector;
use atc_client::transport::{session as transport_session, ws::WsSession};
use atc_shared::aircraft::{
    AircraftState, FlightRuleType, LabelControlState, MovementMode, PendingTransfer, StudentStatus,
};
use atc_shared::ground::GroundState;
use atc_shared::ids::{AircraftId, AtcCallsign};
use atc_shared::protocol::{
    ClientEvent, ServerEvent, StudentAircraftChanges, StudentCommand, StudentCommandEnvelope,
    TrainerCommand, TrainerCommandEnvelope,
};
use atc_shared::role::Role;
use atc_shared::scenario::ScenarioFile;
use atc_shared::session::{SessionCatalog, SessionState};
use gpui::{point, px};
use tokio::time::timeout;

const EVENT_TIMEOUT: Duration = Duration::from_secs(4);
const SAMPLE_SCENARIO_TOML: &str = include_str!("../../../docs/scenarios/ukbb-ground-sample.toml");

/// Writes a deterministic self-contained `UKBU` sector package matching
/// `docs/scenarios/ukbb-ground-sample.toml` (`[RUNWAY]`, `[ATC]`, `.gts`, `.sid`, and anchors)
/// so the suite runs without external sector checkouts.
fn write_synthetic_ukbu_sector(root: &Path) -> PathBuf {
    let manifest = root.join("UKBU.isc");
    let include = root.join("Include");
    let anchors = root.join("anchors");
    fs::create_dir_all(&include).unwrap();
    fs::create_dir_all(&anchors).unwrap();

    fs::write(
        &manifest,
        concat!(
            "[GEO]\n",
            "F;ukbb.geo\n",
            "[RUNWAY]\n",
            "UKBB;18L;36R;0;0;183;003;50.362;30.896;50.326;30.896;\n",
            "UKBB;18R;36L;0;0;183;003;50.360;30.875;50.328;30.875;\n",
            "[ATC]\n",
            "UKBB_DEL;130.275;\n",
            "UKBB_GND;118.050;\n",
            "UKBB_1_TWR;119.300;\n",
            "UKBV_CTR;127.300;\n",
        ),
    )
    .unwrap();

    fs::write(
        include.join("ukbb.geo"),
        concat!(
            "50.326;30.896;50.362;30.896;RUNWAY;\n",
            "50.328;30.875;50.360;30.875;RUNWAY;\n",
        ),
    )
    .unwrap();

    // Unique stands 100/102/104 plus duplicate stand "1" (disambiguated by lat/lon in the scenario).
    fs::write(
        include.join("ukbb.gts"),
        concat!(
            "100;UKBB;50.3490;30.9060;\n",
            "102;UKBB;50.3480;30.9060;\n",
            "104;UKBB;50.3470;30.9060;\n",
            "1;UKBB;50.3398889;30.8933933;\n",
            "1;UKBB;50.3410000;30.8950000;\n",
        ),
    )
    .unwrap();

    // Auto-discovered ukbb.sid procedures across 36R, 36L, and 18L.
    fs::write(
        include.join("ukbb.sid"),
        concat!(
            "UKBB;36R;KEDUB1D;KEDUB;KEDUB;\n",
            "KEDUB;KEDUB;6000;\n",
            "\n",
            "UKBB;36R;SLV1D;SLV;SLV;\n",
            "SLV;SLV;6000;\n",
            "\n",
            "UKBB;36L;KEDUB1R;KEDUB;KEDUB;\n",
            "KEDUB;KEDUB;6000;\n",
            "\n",
            "UKBB;18L;KEDUB1L;KEDUB;KEDUB;\n",
            "KEDUB;KEDUB;6000;\n",
        ),
    )
    .unwrap();

    // Pushback anchor ~8 m north of stand 102 (ac_002 faces 180°) + taxi anchor ~16 m east.
    fs::write(
        anchors.join("UKBB.toml"),
        concat!(
            "[[anchors]]\n",
            "id = \"PB-102\"\n",
            "lat = 50.348072\n",
            "lon = 30.906000\n",
            "capabilities = [\"PUSHBACK_FACING_180\", \"TAXI\"]\n",
            "\n",
            "[[anchors]]\n",
            "id = \"TWY-A\"\n",
            "lat = 50.348072\n",
            "lon = 30.906225\n",
            "capabilities = [\"TAXI\"]\n",
        ),
    )
    .unwrap();

    manifest
}

async fn recv_event(ws: &mut WsSession) -> ServerEvent {
    timeout(EVENT_TIMEOUT, ws.events.recv())
        .await
        .expect("timed out waiting for a WebSocket event")
        .expect("WebSocket closed while waiting for an event")
}

async fn recv_initial_snapshot(ws: &mut WsSession, expected_role: Role) -> Box<SessionState> {
    let hello = recv_event(ws).await;
    assert!(
        matches!(hello, ServerEvent::Hello(ref payload) if payload.role == expected_role),
        "expected Hello for {expected_role:?}, got {hello:?}"
    );
    match recv_event(ws).await {
        ServerEvent::SessionState(state) => state,
        other => panic!("expected initial SessionState for {expected_role:?}, got {other:?}"),
    }
}

struct DualSessionHarness {
    _instructor_dir: tempfile::TempDir,
    _student_dir: tempfile::TempDir,
    instructor_ws: WsSession,
    student_ws: WsSession,
    instructor_workspace: WorkspaceState,
    student_workspace: WorkspaceState,
    correlation_seq: u64,
}

impl DualSessionHarness {
    async fn start() -> Self {
        let instructor_dir = tempfile::tempdir().unwrap();
        let instructor_manifest = write_synthetic_ukbu_sector(instructor_dir.path());
        let instructor_sector = sector::load(&instructor_manifest).unwrap();

        let student_dir = tempfile::tempdir().unwrap();
        let student_manifest = write_synthetic_ukbu_sector(student_dir.path());
        let student_sector = sector::load(&student_manifest).unwrap();

        let scenario = ScenarioFile::from_toml_str(SAMPLE_SCENARIO_TOML).unwrap();
        let (airport_idx, resolved) = instructor_sector.resolve_scenario(&scenario).unwrap();
        assert_eq!(instructor_sector.airports[airport_idx].id, "UKBB");
        assert_eq!(resolved.aircraft.len(), 6);

        let anchors = instructor_sector.airports[airport_idx]
            .ground_anchors()
            .unwrap();
        let atc_positions = instructor_sector.atc_positions.clone();

        let info = host::spawn(
            instructor_sector.identity.clone(),
            Some(resolved.clone()),
            SessionCatalog {
                anchors,
                atc_positions,
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
            },
        )
        .unwrap()
        .await
        .unwrap()
        .unwrap();

        let normalized_address = transport_session::host_address(&info.address).unwrap();
        let mut instructor_ws = transport_session::connect_ws(
            normalized_address.clone(),
            info.trainer_token.as_str().to_owned(),
            info.session_id.clone(),
        )
        .await
        .unwrap();
        let instructor_snapshot = recv_initial_snapshot(&mut instructor_ws, Role::Trainer).await;

        let admission =
            transport_session::join(normalized_address.clone(), info.join_string.clone())
                .await
                .unwrap();
        assert_eq!(admission.sector_id, student_sector.identity.sector_id);

        let mut student_ws = transport_session::connect_ws(
            normalized_address.clone(),
            admission.student_token.as_str().to_owned(),
            admission.session_id.clone(),
        )
        .await
        .unwrap();
        let student_snapshot = recv_initial_snapshot(&mut student_ws, Role::Student).await;

        // Drive instructor WorkspaceState into the live hosted session.
        let mut instructor_workspace = WorkspaceState::new(WorkspaceConfig::default());
        instructor_workspace.apply(RuntimeEvent::StartSectorLoad(instructor_manifest));
        instructor_workspace.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(instructor_sector)),
        });
        instructor_workspace.apply(RuntimeEvent::ScenarioLoaded(Ok((
            airport_idx,
            Box::new(resolved),
        ))));
        instructor_workspace.apply(RuntimeEvent::HostStarted(Ok(Box::new(
            HostStartedPayload {
                address: info.address.clone(),
                join_string: info.join_string.clone(),
                session_id: info.session_id,
                trainer_token: info.trainer_token.as_str().to_owned(),
            },
        ))));
        instructor_workspace.apply(RuntimeEvent::WebSocketConnected);
        instructor_workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(instructor_snapshot),
        )));

        // Drive student WorkspaceState into the post-join Position Login screen.
        let mut student_workspace = WorkspaceState::new(WorkspaceConfig::default());
        student_workspace.apply(RuntimeEvent::StartSectorLoad(student_manifest));
        student_workspace.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(student_sector)),
        });
        student_workspace.apply(UserIntent::ShowJoinForm);
        student_workspace.apply(UserIntent::SubmitJoin {
            address_result: Ok(normalized_address),
            raw_invitation: info.join_string,
        });
        student_workspace.apply(RuntimeEvent::JoinCompleted {
            address: info.address,
            result: Ok(Box::new(admission)),
        });
        student_workspace.apply(RuntimeEvent::WebSocketConnected);
        student_workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(student_snapshot),
        )));

        Self {
            _instructor_dir: instructor_dir,
            _student_dir: student_dir,
            instructor_ws,
            student_ws,
            instructor_workspace,
            student_workspace,
            correlation_seq: 0,
        }
    }

    fn next_correlation_id(&mut self, prefix: &str) -> String {
        self.correlation_seq += 1;
        format!("{prefix}-{}", self.correlation_seq)
    }

    fn send_student_command(&mut self, command: StudentCommand) -> String {
        let correlation_id = self.next_correlation_id("stu");
        self.student_ws
            .commands
            .send(ClientEvent::StudentCommand(StudentCommandEnvelope {
                correlation_id: correlation_id.clone(),
                command,
            }))
            .unwrap();
        correlation_id
    }

    fn send_trainer_command(&mut self, command: TrainerCommand) -> String {
        let correlation_id = self.next_correlation_id("trn");
        self.instructor_ws
            .commands
            .send(ClientEvent::TrainerCommand(TrainerCommandEnvelope {
                correlation_id: correlation_id.clone(),
                command,
            }))
            .unwrap();
        correlation_id
    }

    async fn sync_paired_event(&mut self) -> ServerEvent {
        let (instructor_ev, student_ev) = tokio::join!(
            recv_event(&mut self.instructor_ws),
            recv_event(&mut self.student_ws),
        );
        self.instructor_workspace
            .apply(RuntimeEvent::ServerEventReceived(Box::new(
                instructor_ev.clone(),
            )));
        self.student_workspace
            .apply(RuntimeEvent::ServerEventReceived(Box::new(student_ev)));
        instructor_ev
    }

    async fn apply_student_command_intent(&mut self, intent: UserIntent) -> ServerEvent {
        let transition = self.student_workspace.apply(intent);
        let command = transition
            .effects
            .into_iter()
            .find_map(|effect| match effect {
                WorkspaceEffect::SendStudentCommand(cmd) => Some(*cmd),
                _ => None,
            })
            .expect("student intent must emit SendStudentCommand");
        self.send_student_command(command);
        self.sync_paired_event().await
    }

    async fn apply_instructor_command_intent(&mut self, intent: UserIntent) -> ServerEvent {
        let transition = self.instructor_workspace.apply(intent);
        let command = transition
            .effects
            .into_iter()
            .find_map(|effect| match effect {
                WorkspaceEffect::SendTrainerCommand(cmd) => Some(*cmd),
                _ => None,
            })
            .expect("instructor intent must emit SendTrainerCommand");
        self.send_trainer_command(command);
        self.sync_paired_event().await
    }

    fn instructor_aircraft(&self, id: &str) -> &AircraftState {
        self.instructor_workspace
            .aircraft()
            .iter()
            .find(|ac| ac.aircraft_id.as_str() == id)
            .expect("aircraft must exist on instructor workspace")
    }

    fn student_aircraft(&self, id: &str) -> &AircraftState {
        self.student_workspace
            .aircraft()
            .iter()
            .find(|ac| ac.aircraft_id.as_str() == id)
            .expect("aircraft must exist on student workspace")
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Exercises the full Phase 4 workflow end-to-end on one live loopback session."
)]
#[tokio::test]
async fn phase4_student_ground_workflow_end_to_end() {
    let mut harness = DualSessionHarness::start().await;

    // -------------------------------------------------------------------------
    // 1. 2-step Position Login (Join -> SelectPosition -> UKBB_GND)
    // -------------------------------------------------------------------------
    assert!(
        matches!(
            harness.student_workspace.role(),
            ClientRole::Student(StudentRoleState::SelectPosition {
                selected_callsign: Some(callsign),
                ..
            }) if callsign.as_str() == "UKBB_GND"
        ),
        "student must land on SelectPosition with UKBB_GND pre-selected"
    );

    let login_ev = harness
        .apply_student_command_intent(UserIntent::ConfirmPositionLogin)
        .await;
    assert!(matches!(login_ev, ServerEvent::SessionUpdated(_)));
    assert!(
        matches!(
            harness.student_workspace.role(),
            ClientRole::Student(StudentRoleState::Admitted { .. })
        ),
        "student must enter Admitted workspace after SelectPosition succeeds"
    );
    let logged_in_position = harness
        .student_workspace
        .session()
        .unwrap()
        .state
        .student_position
        .as_ref()
        .unwrap();
    assert_eq!(
        logged_in_position
            .position_callsign
            .as_ref()
            .map(AtcCallsign::as_str),
        Some("UKBB_GND")
    );
    assert_eq!(logged_in_position.frequency_mhz.as_deref(), Some("118.050"));

    // -------------------------------------------------------------------------
    // 2. Ground Visibility Policy: DEL/GND hides GroundState::Flight; Instructor sees all
    // -------------------------------------------------------------------------
    assert_eq!(
        harness.student_workspace.visibility_policy(),
        AircraftVisibilityPolicy::SurfaceOnly
    );
    assert_eq!(
        harness.instructor_workspace.visibility_policy(),
        AircraftVisibilityPolicy::All
    );

    let student_airport = harness.student_workspace.airport().unwrap();
    let instructor_airport = harness.instructor_workspace.airport().unwrap();

    let student_map_ids: Vec<AircraftId> = traffic::build_render_items(
        Some("UKBB"),
        student_airport,
        harness.student_workspace.aircraft(),
        harness.student_workspace.visibility_policy(),
        atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
    )
    .map(|item| item.aircraft_id().clone())
    .collect();
    assert_eq!(student_map_ids.len(), 5);
    assert!(!student_map_ids.iter().any(|id| id.as_str() == "ac_006"));

    let instructor_map_ids: Vec<AircraftId> = traffic::build_render_items(
        Some("UKBB"),
        instructor_airport,
        harness.instructor_workspace.aircraft(),
        harness.instructor_workspace.visibility_policy(),
        atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
    )
    .map(|item| item.aircraft_id().clone())
    .collect();
    assert_eq!(instructor_map_ids.len(), 6);
    assert!(instructor_map_ids.iter().any(|id| id.as_str() == "ac_006"));

    let student_lists = lists::build_lists(&ListQuery {
        required_airport: Some("UKBB"),
        ..ListQuery::new(
            student_airport,
            harness.student_workspace.aircraft(),
            harness.student_workspace.visibility_policy(),
        )
    });
    assert_eq!(student_lists.total_departures, 4);
    assert_eq!(student_lists.total_arrivals, 1);
    assert!(!student_lists
        .arrivals
        .iter()
        .any(|row| row.aircraft_id.as_str() == "ac_006"));

    let instructor_lists = lists::build_lists(&ListQuery {
        required_airport: Some("UKBB"),
        ..ListQuery::new(
            instructor_airport,
            harness.instructor_workspace.aircraft(),
            harness.instructor_workspace.visibility_policy(),
        )
    });
    assert_eq!(instructor_lists.total_departures, 4);
    assert_eq!(instructor_lists.total_arrivals, 2);
    assert!(instructor_lists
        .arrivals
        .iter()
        .any(|row| row.aircraft_id.as_str() == "ac_006"));

    // -------------------------------------------------------------------------
    // 3. Unassumed edit guard (client + server), Assumed-only mark editing,
    //    SID/RWY mismatch, 8-char RMK validation, Instructor read-only sync, & Flight Plan strip
    // -------------------------------------------------------------------------
    let blocked = harness
        .student_workspace
        .apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_002"),
            cell: EditableListCell::Status,
        }));
    assert!(blocked.effects.is_empty());
    let list_hint = match harness.student_workspace.role() {
        ClientRole::Student(StudentRoleState::Admitted { interaction, .. }) => interaction
            .edit_hint
            .as_ref()
            .map(|(kind, msg)| (*kind, msg.as_ref())),
        other => panic!("expected Admitted student role, got {other:?}"),
    };
    assert_eq!(
        list_hint,
        Some((TrafficListKind::Departures, ASSUME_TO_EDIT_HINT))
    );

    let rej_corr = harness.send_student_command(StudentCommand::UpdateAircraft {
        aircraft_id: AircraftId::new("ac_002"),
        changes: StudentAircraftChanges {
            status: Some(StudentStatus::Cleared),
            ..StudentAircraftChanges::default()
        },
    });
    let rejected = recv_event(&mut harness.student_ws).await;
    assert!(
        matches!(
            rejected,
            ServerEvent::CommandRejected(ref payload)
                if payload.correlation_id == rej_corr && payload.code == "forbidden"
        ),
        "expected forbidden rejection on Free ac_002, got {rejected:?}"
    );
    assert!(
        timeout(
            Duration::from_millis(120),
            harness.instructor_ws.events.recv()
        )
        .await
        .is_err(),
        "rejected student command must not broadcast to instructor"
    );

    // Student assumes ac_002 via the right-click context menu.
    harness
        .student_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_002")),
            anchor: point(px(160.0), px(160.0)),
        });
    let assumed_ev = harness
        .apply_student_command_intent(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::Assume,
        ))
        .await;
    assert!(matches!(assumed_ev, ServerEvent::AircraftUpdated(_)));
    assert_eq!(
        harness.student_aircraft("ac_002").student.label_control,
        LabelControlState::Assumed
    );

    // Set RWY = 36R.
    harness
        .student_workspace
        .apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_002"),
            cell: EditableListCell::Runway,
        }));
    harness
        .apply_student_command_intent(UserIntent::List(ListIntent::ChooseCellOption(Some("36R".into()))))
        .await;

    // Assign a 18L SID (KEDUB1L) while RWY is 36R -> verify SidMatch::Mismatch.
    harness
        .student_workspace
        .apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_002"),
            cell: EditableListCell::Sid,
        }));
    harness
        .apply_student_command_intent(UserIntent::List(ListIntent::ChooseCellOption(Some(
            "KEDUB1L".into(),
        ))))
        .await;
    let selected_ac2 = AircraftId::new("ac_002");
    let mismatched_lists = lists::build_lists(&ListQuery {
        required_airport: Some("UKBB"),
        selected_aircraft: Some(&selected_ac2),
        ..ListQuery::new(
            harness.student_workspace.airport().unwrap(),
            harness.student_workspace.aircraft(),
            harness.student_workspace.visibility_policy(),
        )
    });
    let ac2_row = mismatched_lists
        .departures
        .iter()
        .find(|row| row.aircraft_id.as_str() == "ac_002")
        .unwrap();
    assert_eq!(ac2_row.sid_match, SidMatch::Mismatch);

    // Verify SID candidates for ac_002 float SLV1D (matching first route fix "SLV") to the top.
    let sid_candidates = harness
        .student_workspace
        .sid_candidates_for_aircraft(harness.student_aircraft("ac_002"));
    assert_eq!(
        sid_candidates.first().map(|sid| sid.name.as_str()),
        Some("SLV1D")
    );

    // Switch SID to SLV1D -> SidMatch::Valid.
    harness
        .student_workspace
        .apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_002"),
            cell: EditableListCell::Sid,
        }));
    harness
        .apply_student_command_intent(UserIntent::List(ListIntent::ChooseCellOption(Some("SLV1D".into()))))
        .await;

    // Set CLMB = 5000, aSSR = 4321, STS = Cleared.
    harness
        .student_workspace
        .apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_002"),
            cell: EditableListCell::Climb,
        }));
    harness
        .apply_student_command_intent(UserIntent::List(ListIntent::SubmitCellInput("5000".into())))
        .await;

    harness
        .student_workspace
        .apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_002"),
            cell: EditableListCell::Squawk,
        }));
    harness
        .apply_student_command_intent(UserIntent::List(ListIntent::SubmitCellInput("4321".into())))
        .await;

    harness
        .student_workspace
        .apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_002"),
            cell: EditableListCell::Status,
        }));
    harness
        .apply_student_command_intent(UserIntent::List(ListIntent::ChooseStatusOption(
            StudentStatus::Cleared,
        )))
        .await;

    // 9-char scratchpad rejected client-side; 8-char scratchpad accepted and synced via map menu.
    harness
        .student_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_002")),
            anchor: point(px(120.), px(120.)),
        });
    harness
        .student_workspace
        .apply(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::ToggleMarkEditor(EditableListCell::Remarks),
        ));
    let too_long = harness
        .student_workspace
        .apply(UserIntent::List(ListIntent::SubmitCellInput("VIA TWY A".into())));
    assert!(
        !too_long
            .effects
            .iter()
            .any(|effect| matches!(effect, WorkspaceEffect::SendStudentCommand(_))),
        "9-char scratchpad must be rejected client-side before sending a command"
    );
    harness
        .apply_student_command_intent(UserIntent::List(ListIntent::SubmitCellInput("TWY A 36".into())))
        .await;
    harness
        .student_workspace
        .apply(UserIntent::DismissAircraftMenu);

    // Instructor reflects every student mark live in ControlPanelProps & read-only DEP list.
    let instructor_ac2 = harness.instructor_aircraft("ac_002");
    let marks_props = control_panel::student_marks_props(instructor_ac2);
    assert_eq!(marks_props.line_one.as_ref(), "CLR · 36R · SLV1D · A50");
    assert_eq!(
        marks_props.line_two.as_ref(),
        "4321 · TWY A 36 · IFR UKBB→EDDF"
    );
    assert_eq!(marks_props.control_label.as_ref(), "ASSUMED");
    assert_eq!(marks_props.control_state, ControlVisualState::Assumed);

    let instructor_dep = lists::build_lists(&ListQuery {
        required_airport: Some("UKBB"),
        dep_filter: ListFilter::All,
        arr_filter: ListFilter::All,
        selected_aircraft: Some(&selected_ac2),
        ..ListQuery::new(
            harness.instructor_workspace.airport().unwrap(),
            harness.instructor_workspace.aircraft(),
            harness.instructor_workspace.visibility_policy(),
        )
    });
    let instructor_ac2_row = instructor_dep
        .departures
        .iter()
        .find(|row| row.aircraft_id.as_str() == "ac_002")
        .unwrap();
    assert_eq!(instructor_ac2_row.assigned_runway.as_deref(), Some("36R"));
    assert_eq!(instructor_ac2_row.assigned_sid.as_deref(), Some("SLV1D"));
    assert_eq!(instructor_ac2_row.sid_match, SidMatch::Valid);
    assert_eq!(instructor_ac2_row.climb_label.as_deref(), Some("A50"));
    assert_eq!(instructor_ac2_row.assigned_squawk.as_deref(), Some("4321"));
    assert_eq!(instructor_ac2_row.status, StudentStatus::Cleared);
    assert_eq!(instructor_ac2_row.scratchpad.as_deref(), Some("TWY A 36"));

    // Instructor cannot mutate student marks via list cell editing (strictly read-only).
    let instructor_edit = harness
        .instructor_workspace
        .apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_002"),
            cell: EditableListCell::Remarks,
        }));
    assert!(instructor_edit.effects.is_empty());

    // Flight Plan strip projects read-only filed data cleanly for both roles (IFR + VFR).
    harness
        .student_workspace
        .apply(UserIntent::SelectAircraft(Some(AircraftId::new(
            "ac_001",
        ))));
    harness
        .student_workspace
        .apply(UserIntent::ToggleFlightPlan);
    assert!(harness.student_workspace.flight_plan_open());
    let student_fpl = flight_plan::flight_plan_overlay_props(
        harness.student_workspace.flight_plan_open(),
        Some(harness.student_aircraft("ac_001")),
    )
    .unwrap()
    .plan
    .unwrap();
    assert_eq!(student_fpl.callsign.as_ref(), "AUI101");
    assert_eq!(student_fpl.type_and_wake.as_ref(), "B738/M");
    assert_eq!(student_fpl.flight_rules, FlightRuleType::Ifr);
    assert_eq!(student_fpl.adep.as_ref(), "UKBB");
    assert_eq!(student_fpl.ades.as_ref(), "EGLL");
    assert_eq!(student_fpl.altn.as_ref(), "EGKK");
    assert_eq!(student_fpl.rfl.as_ref(), "FL360");
    assert_eq!(student_fpl.stand.as_ref(), "100");
    assert_eq!(student_fpl.route.as_ref(), "KEDUB L984 SUI");
    assert_eq!(student_fpl.remarks.as_ref(), "PBN/A1B1C1D1L1O1S1");

    harness
        .instructor_workspace
        .apply(UserIntent::OpenFlightPlan);
    let vfr_fpl = flight_plan::flight_plan_overlay_props(
        harness.instructor_workspace.flight_plan_open(),
        Some(harness.instructor_aircraft("ac_004")),
    )
    .unwrap()
    .plan
    .unwrap();
    assert_eq!(vfr_fpl.callsign.as_ref(), "UR-VFR");
    assert_eq!(vfr_fpl.type_and_wake.as_ref(), "C172/L");
    assert_eq!(vfr_fpl.flight_rules, FlightRuleType::Vfr);
    assert_eq!(vfr_fpl.rfl.as_ref(), "2500 ft");
    assert_eq!(vfr_fpl.altn.as_ref(), EMPTY_FIELD);

    // -------------------------------------------------------------------------
    // 4. Concurrent Phase 3 Ground Movement (§5 Non-Interference)
    // -------------------------------------------------------------------------
    let expected_student_marks = harness.student_aircraft("ac_002").student.clone();

    // MarkClearanceReceived via instructor context menu.
    harness
        .instructor_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_002")),
            anchor: point(px(180.0), px(180.0)),
        });
    harness
        .apply_instructor_command_intent(UserIntent::ChooseAircraftMenuAction(MenuAction::Run(
            AircraftAction::ClearanceReceived,
        )))
        .await;
    assert_eq!(
        harness.instructor_aircraft("ac_002").physical.ground_state,
        GroundState::Cleared
    );
    assert_eq!(
        harness.student_aircraft("ac_002").student,
        expected_student_marks
    );

    // StartPushback (with_startup = true) to PB-102 and wait until Startup completes.
    harness.send_trainer_command(TrainerCommand::StartPushback {
        aircraft_id: AircraftId::new("ac_002"),
        anchor_id: "PB-102".into(),
        facing_deg: 180,
        with_startup: true,
    });
    let pushed = harness.sync_paired_event().await;
    assert!(matches!(pushed, ServerEvent::AircraftUpdated(_)));
    assert_eq!(
        harness.instructor_aircraft("ac_002").physical.ground_state,
        GroundState::Pushback
    );
    assert_eq!(
        harness.student_aircraft("ac_002").student,
        expected_student_marks
    );

    timeout(Duration::from_secs(12), async {
        loop {
            let ev = harness.sync_paired_event().await;
            assert!(matches!(ev, ServerEvent::AircraftUpdated(_)));
            assert_eq!(
                harness.instructor_aircraft("ac_002").student,
                expected_student_marks
            );
            assert_eq!(
                harness.student_aircraft("ac_002").student,
                expected_student_marks
            );
            if harness.instructor_aircraft("ac_002").physical.ground_state == GroundState::Startup {
                break;
            }
        }
    })
    .await
    .expect("ac_002 pushback did not reach Startup in time");
    let startup_lon = harness.instructor_aircraft("ac_002").physical.lon_deg;

    // SetGroundRoute -> MoveGroundAircraft and verify taxi progression while student marks hold.
    harness.send_trainer_command(TrainerCommand::SetGroundRoute {
        aircraft_id: AircraftId::new("ac_002"),
        anchor_ids: vec!["TWY-A".into()],
    });
    harness.sync_paired_event().await;

    harness
        .instructor_workspace
        .apply(UserIntent::SelectAircraft(Some(AircraftId::new(
            "ac_002",
        ))));
    harness
        .apply_instructor_command_intent(UserIntent::ControlPanelAction(
            ControlPanelAction::Run(AircraftAction::Move),
        ))
        .await;
    assert_eq!(
        harness.instructor_aircraft("ac_002").physical.ground_state,
        GroundState::TaxiOut
    );
    assert_eq!(
        harness.instructor_aircraft("ac_002").physical.movement_mode,
        MovementMode::Taxiing
    );

    // Wait for ac_002 to advance east and settle at TWY-A so no background sim ticks race with step 5.
    let mut moved_east = false;
    timeout(Duration::from_secs(12), async {
        loop {
            let ev = harness.sync_paired_event().await;
            assert!(matches!(ev, ServerEvent::AircraftUpdated(_)));
            let ac2_instructor = harness.instructor_aircraft("ac_002");
            let ac2_student = harness.student_aircraft("ac_002");
            assert_eq!(ac2_instructor.student, expected_student_marks);
            assert_eq!(ac2_student.student, expected_student_marks);
            moved_east |= ac2_instructor.physical.lon_deg > startup_lon;
            if ac2_instructor.physical.movement_mode == MovementMode::Holding
                && ac2_instructor.physical.active_ground_route.is_empty()
            {
                break;
            }
        }
    })
    .await
    .expect("ac_002 did not complete taxi leg to TWY-A in time");
    assert!(
        moved_east,
        "ac_002 must physically move east during TaxiOut"
    );
    assert_eq!(
        harness.instructor_aircraft("ac_002").physical.ground_state,
        GroundState::TaxiOut
    );
    assert_eq!(
        harness.instructor_aircraft("ac_002").student,
        expected_student_marks
    );
    assert_eq!(
        harness.student_aircraft("ac_002").student,
        expected_student_marks
    );

    // -------------------------------------------------------------------------
    // 5. Multi-Active Emulated Neighbors & Full Bidirectional Transfer Handshakes
    // -------------------------------------------------------------------------
    for callsign in ["UKBB_DEL", "UKBB_1_TWR"] {
        let ev = harness
            .apply_instructor_command_intent(UserIntent::AtcNeighbors(AtcNeighborsIntent::ToggleEmulated(
                AtcCallsign::new(callsign),
            )))
            .await;
        assert!(matches!(ev, ServerEvent::SessionUpdated(_)));
    }
    let active_neighbors = &harness
        .student_workspace
        .session()
        .unwrap()
        .state
        .emulated_neighbors;
    assert_eq!(
        active_neighbors,
        &vec![AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR"),]
    );

    // Student's Transfer to ▸ submenu on Assumed ac_001 lists only online emulated neighbors.
    let student_session = &harness.student_workspace.session().unwrap().state;
    let menu_rows = student_menu::student_menu_rows(
        harness.student_aircraft("ac_001"),
        harness.student_workspace.airport(),
        &student_session.emulated_neighbors,
        &student_session.atc_positions,
        true,
        None,
    );
    let transfer_targets: Vec<&str> = menu_rows
        .iter()
        .filter_map(|row| match &row.action {
            Some(StudentMenuAction::InitiateTransfer(pos)) => Some(pos.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(transfer_targets, vec!["UKBB_DEL", "UKBB_1_TWR"]);

    // 5a. Inbound transfer Accept: UKBB_1_TWR -> student on arrived ac_005.
    harness
        .instructor_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_005")),
            anchor: point(px(200.0), px(200.0)),
        });
    harness
        .apply_instructor_command_intent(UserIntent::ChooseAircraftMenuAction(MenuAction::Run(
            AircraftAction::InitiateInboundTransfer(AtcCallsign::new("UKBB_1_TWR")),
        )))
        .await;
    assert_eq!(
        harness.student_aircraft("ac_005").student.pending_transfer,
        Some(PendingTransfer::Inbound {
            from_position: AtcCallsign::new("UKBB_1_TWR"),
        })
    );
    let hud_inbound = transfers::transfers_hud_props(harness.instructor_workspace.aircraft(), None);
    assert_eq!(hud_inbound.to_student.len(), 1);
    assert_eq!(hud_inbound.to_student[0].aircraft_id.as_str(), "ac_005");
    assert_eq!(hud_inbound.to_student[0].position_tag.as_ref(), "TWR1");
    let inbound_bar = control_panel::transfer_action_bar_props(&OpsContext {
        emulated_neighbors: &harness
            .instructor_workspace
            .session()
            .unwrap()
            .state
            .emulated_neighbors,
        in_session: true,
        ..OpsContext::new(harness.instructor_aircraft("ac_005"), &[])
    })
    .unwrap();
    assert!(inbound_bar
        .buttons
        .iter()
        .any(|btn| btn.action == ControlPanelAction::Run(AircraftAction::CancelInboundTransfer)));

    harness
        .student_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_005")),
            anchor: point(px(200.0), px(200.0)),
        });
    harness
        .apply_student_command_intent(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::AcceptTransfer,
        ))
        .await;
    assert_eq!(
        harness.student_aircraft("ac_005").student.label_control,
        LabelControlState::Assumed
    );
    assert_eq!(
        harness.student_aircraft("ac_005").student.pending_transfer,
        None
    );

    // 5b. Outbound transfer Accept: student -> UKBB_1_TWR on departure ac_002.
    harness
        .student_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_002")),
            anchor: point(px(210.0), px(210.0)),
        });
    harness
        .apply_student_command_intent(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::InitiateTransfer(AtcCallsign::new("UKBB_1_TWR")),
        ))
        .await;
    assert_eq!(
        harness
            .instructor_aircraft("ac_002")
            .student
            .pending_transfer,
        Some(PendingTransfer::Outbound {
            to_position: AtcCallsign::new("UKBB_1_TWR"),
        })
    );
    let hud_outbound =
        transfers::transfers_hud_props(harness.instructor_workspace.aircraft(), None);
    assert_eq!(hud_outbound.from_student.len(), 1);
    assert_eq!(hud_outbound.from_student[0].aircraft_id.as_str(), "ac_002");
    assert_eq!(hud_outbound.from_student[0].position_tag.as_ref(), "TWR1");
    let outbound_bar = control_panel::transfer_action_bar_props(&OpsContext {
        emulated_neighbors: &harness
            .instructor_workspace
            .session()
            .unwrap()
            .state
            .emulated_neighbors,
        in_session: true,
        ..OpsContext::new(harness.instructor_aircraft("ac_002"), &[])
    })
    .unwrap();
    assert!(outbound_bar
        .buttons
        .iter()
        .any(|btn| btn.action == ControlPanelAction::Run(AircraftAction::AcceptOutboundTransfer)));
    assert!(outbound_bar
        .buttons
        .iter()
        .any(|btn| btn.action == ControlPanelAction::Run(AircraftAction::RejectOutboundTransfer)));

    harness
        .apply_instructor_command_intent(UserIntent::TransferHudAction {
            aircraft_id: AircraftId::new("ac_002"),
            action: AircraftAction::AcceptOutboundTransfer,
        })
        .await;
    let ac2_transferred = &harness.student_aircraft("ac_002").student;
    assert_eq!(
        ac2_transferred.label_control,
        LabelControlState::Transferred
    );
    assert_eq!(ac2_transferred.pending_transfer, None);
    assert_eq!(
        ac2_transferred.transferred_to,
        Some(AtcCallsign::new("UKBB_1_TWR"))
    );
    assert_eq!(ac2_transferred.scratchpad.as_deref(), Some("TWY A 36"));

    // 5c. Inbound Reject: UKBB_DEL -> student on Free ac_004, student rejects -> Free.
    harness
        .instructor_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_004")),
            anchor: point(px(220.0), px(220.0)),
        });
    harness
        .apply_instructor_command_intent(UserIntent::ChooseAircraftMenuAction(MenuAction::Run(
            AircraftAction::InitiateInboundTransfer(AtcCallsign::new("UKBB_DEL")),
        )))
        .await;
    harness
        .student_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_004")),
            anchor: point(px(220.0), px(220.0)),
        });
    harness
        .apply_student_command_intent(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::RejectTransfer,
        ))
        .await;
    assert_eq!(
        harness.student_aircraft("ac_004").student.label_control,
        LabelControlState::Free
    );
    assert_eq!(
        harness.student_aircraft("ac_004").student.pending_transfer,
        None
    );

    // 5d. Inbound Cancel: UKBB_DEL -> student on Free ac_004, instructor cancels via HUD -> Free.
    harness
        .instructor_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_004")),
            anchor: point(px(220.0), px(220.0)),
        });
    harness
        .apply_instructor_command_intent(UserIntent::ChooseAircraftMenuAction(MenuAction::Run(
            AircraftAction::InitiateInboundTransfer(AtcCallsign::new("UKBB_DEL")),
        )))
        .await;
    harness
        .apply_instructor_command_intent(UserIntent::TransferHudAction {
            aircraft_id: AircraftId::new("ac_004"),
            action: AircraftAction::CancelInboundTransfer,
        })
        .await;
    assert_eq!(
        harness.student_aircraft("ac_004").student.label_control,
        LabelControlState::Free
    );
    assert_eq!(
        harness.student_aircraft("ac_004").student.pending_transfer,
        None
    );

    // 5e. Outbound Reject: student -> UKBB_1_TWR on Assumed ac_001, instructor rejects -> Assumed.
    harness
        .student_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_001")),
            anchor: point(px(230.0), px(230.0)),
        });
    harness
        .apply_student_command_intent(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::InitiateTransfer(AtcCallsign::new("UKBB_1_TWR")),
        ))
        .await;
    harness
        .apply_instructor_command_intent(UserIntent::TransferHudAction {
            aircraft_id: AircraftId::new("ac_001"),
            action: AircraftAction::RejectOutboundTransfer,
        })
        .await;
    assert_eq!(
        harness.student_aircraft("ac_001").student.label_control,
        LabelControlState::Assumed
    );
    assert_eq!(
        harness.student_aircraft("ac_001").student.pending_transfer,
        None
    );

    // 5f. Outbound Cancel: student -> UKBB_DEL on Assumed ac_001, student cancels -> Assumed.
    harness
        .student_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_001")),
            anchor: point(px(230.0), px(230.0)),
        });
    harness
        .apply_student_command_intent(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::InitiateTransfer(AtcCallsign::new("UKBB_DEL")),
        ))
        .await;
    harness
        .student_workspace
        .apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_001")),
            anchor: point(px(230.0), px(230.0)),
        });
    harness
        .apply_student_command_intent(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::CancelTransfer,
        ))
        .await;
    assert_eq!(
        harness.student_aircraft("ac_001").student.label_control,
        LabelControlState::Assumed
    );
    assert_eq!(
        harness.student_aircraft("ac_001").student.pending_transfer,
        None
    );
}
