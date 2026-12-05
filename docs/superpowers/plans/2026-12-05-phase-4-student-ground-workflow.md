# Phase 4: Student Ground Workflow, DEP/ARR Lists, and Artificial-Neighbor Transfers — Implementation Plan

> **For agentic workers:** Follow strict TDD (write failing test first, verify failure, implement minimal code to pass, verify green, commit). Adhere strictly to `AGENTS.md`, `karpathy-guidelines`, `rust-best-practices`, `rust-async-patterns`, and the three-layer architecture in [client-architecture.md](../specs/client-architecture.md). Before opening any PR, run `atc-pr-review`.

**Specification:** [2026-12-05-phase-4-student-ground-workflow.md](../specs/2026-12-05-phase-4-student-ground-workflow.md)

**Visual References:**
- [phase-4-student-ground-ui-mockup.png](../specs/phase-4-student-ground-ui-mockup.png)
- [phase-4-instructor-transfers-ui-mockup.png](../specs/phase-4-instructor-transfers-ui-mockup.png)

**GitHub Tracking:** Epic [#73](https://github.com/Fly-Style/atc-trainer/issues/73) → Stories [#74](https://github.com/Fly-Style/atc-trainer/issues/74) ([#75](https://github.com/Fly-Style/atc-trainer/issues/75), [#76](https://github.com/Fly-Style/atc-trainer/issues/76), [#77](https://github.com/Fly-Style/atc-trainer/issues/77)), [#78](https://github.com/Fly-Style/atc-trainer/issues/78) ([#79](https://github.com/Fly-Style/atc-trainer/issues/79), [#80](https://github.com/Fly-Style/atc-trainer/issues/80), [#81](https://github.com/Fly-Style/atc-trainer/issues/81), [#82](https://github.com/Fly-Style/atc-trainer/issues/82)), [#83](https://github.com/Fly-Style/atc-trainer/issues/83) ([#84](https://github.com/Fly-Style/atc-trainer/issues/84), [#85](https://github.com/Fly-Style/atc-trainer/issues/85), [#86](https://github.com/Fly-Style/atc-trainer/issues/86)), [#87](https://github.com/Fly-Style/atc-trainer/issues/87) ([#88](https://github.com/Fly-Style/atc-trainer/issues/88), [#89](https://github.com/Fly-Style/atc-trainer/issues/89)).

- **Epic [#73](https://github.com/Fly-Style/atc-trainer/issues/73):** Phase 4 — Student ground workflow, DEP/ARR lists, and artificial-neighbor transfers
  - **Story 1 ([#74](https://github.com/Fly-Style/atc-trainer/issues/74)):** Student aircraft management & instructor read-only view (Tasks [#75](https://github.com/Fly-Style/atc-trainer/issues/75), [#76](https://github.com/Fly-Style/atc-trainer/issues/76), [#77](https://github.com/Fly-Style/atc-trainer/issues/77))
  - **Story 2 ([#78](https://github.com/Fly-Style/atc-trainer/issues/78)):** Departure & arrival lists, Variant A runway-in-use picker & sector `.sid` parsing (Tasks [#79](https://github.com/Fly-Style/atc-trainer/issues/79), [#80](https://github.com/Fly-Style/atc-trainer/issues/80), [#81](https://github.com/Fly-Style/atc-trainer/issues/81), [#82](https://github.com/Fly-Style/atc-trainer/issues/82))
  - **Story 3 ([#83](https://github.com/Fly-Style/atc-trainer/issues/83)):** Sector `[ATC]` positions, student position login, emulated neighbors & bidirectional transfers (Tasks [#84](https://github.com/Fly-Style/atc-trainer/issues/84), [#85](https://github.com/Fly-Style/atc-trainer/issues/85), [#86](https://github.com/Fly-Style/atc-trainer/issues/86))
  - **Story 4 ([#87](https://github.com/Fly-Style/atc-trainer/issues/87)):** Flight plan inspector, session context header & Phase 4 E2E verification (Tasks [#88](https://github.com/Fly-Style/atc-trainer/issues/88), [#89](https://github.com/Fly-Style/atc-trainer/issues/89))

**Tech Stack:** Rust (`rust-toolchain.toml`), GPUI `0.2.2`, Axum + Tokio + `tokio-tungstenite`, `serde` / `toml` / `thiserror`. Zero new crate dependencies required.

---

## Architecture & File Map

| Layer / Crate | Files | Action | Responsibility |
| --- | --- | --- | --- |
| `atc-shared` | `src/aircraft.rs`, `src/role.rs`, `src/session.rs`, `src/protocol.rs`, `src/validation.rs`, `src/scenario.rs` | Modify | Add `DepReady`/`Parked`, `PendingTransfer`, `transferred_to`, `scratchpad` (<= 8 chars), `StudentPositionType::Del`, `AtcPosition`, `emulated_neighbors`, `SelectPosition`, `ReleaseAircraft`, and transfer commands; remove `label_control` from `StudentAircraftChanges`. |
| `atc-server` | `src/sessions.rs`, `src/http.rs`, `src/commands.rs`, `src/commands/student.rs`, `src/commands/transfers.rs` | Modify / Create | Store `atc_positions` & `emulated_neighbors` on `SessionRecord`; enforce `Assumed`-only student mark edits, position login, emulated-neighbor management, bidirectional transfer handshake, and strict §5 independence. |
| `atc-client` (Sector) | `src/sector.rs`, `src/host.rs` | Modify | Parse structured `[RUNWAY]` courses (`RunwayEnd`), `<icao>.sid` / `[SID]` (`SidProcedure`), and `[ATC]` (`AtcPosition` with arbitrary-sector fallback); pass `atc_positions` when hosting. |
| `atc-client` (Layer 1 Core) | `src/core/{role,workspace,view_model,traffic,control_panel}.rs` + new `src/core/{student_menu,visibility,lists,runways,transfers,flight_plan}.rs` | Modify / Create | Pure Rust state machines & projections: `StudentInteraction`, `StudentRoleState::SelectPosition`, `AircraftVisibilityPolicy`, `GroundState` DEP/ARR list models, local active-runway & SID-mismatch engine, transfer HUD & neighbor picker models, Flight Plan strip props. Zero `gpui::Context`/`tokio` imports, zero `is_student` booleans. |
| `atc-client` (Layer 2 Shell) | `src/shell/{controller,effects}.rs` | Modify | Add `SendStudentCommand`, inline text-input entities (`CLMB`/`aSSR`/`RMK`/neighbor filter), pointer/click routing for student selection, list rows, inline cells, and popovers. |
| `atc-client` (Layer 3 Views) | `src/ui/{mod,toolbar,status_bar,map/mod,map/aircraft}.rs` + `src/ui/overlays/{context_menu,control_panel,traffic_lists,runway_picker,atc_neighbors,transfers_hud,flight_plan,position_login}.rs` | Modify / Create | Dumb GPUI views rendering read-only props and emitting semantic `UiEvent`s only. |
| Tests & Fixtures | `crates/atc-server/tests/student_workflow.rs`, `crates/atc-client/tests/phase4_student_workflow_e2e_test.rs`, `docs/scenarios/ukbb-ground-sample.toml` | Create / Modify | Full unit, loopback server, and host+student WS E2E verification. |

---

## Story 1: Student Aircraft Management & Instructor Read-Only View

**Observable Outcome:** A connected student can select aircraft on the map, right-click to `Assume` / `Release`, and edit all informational marks (`STS`, `RWY`, `SID`, `CLMB`, `aSSR`, `RMK` <= 8 chars) strictly when `Assumed`; edits broadcast live over WebSocket; instructors view all student marks read-only in `AIRCRAFT CONTROL` without ever mutating them or affecting physical movement.

### Task 1.1: Shared student mark types, scratchpad validation, and strict `StudentCommand` handler

**Files:**
- Modify: `crates/atc-shared/src/aircraft.rs`
- Modify: `crates/atc-shared/src/validation.rs`
- Modify: `crates/atc-shared/src/protocol.rs`
- Modify: `crates/atc-shared/src/scenario.rs`
- Modify: `crates/atc-server/src/commands.rs`
- Create: `crates/atc-server/src/commands/student.rs`
- Create: `crates/atc-server/tests/student_workflow.rs`

**Steps:**
- [ ] **Step 1 (Red):** Add unit tests in `atc-shared` verifying:
  - `StudentStatus` includes `DepReady` (`"RDY"`) and `Parked` (`"PRKD"`), round-tripping snake_case wire values.
  - `validate_scratchpad` accepts up to 8 Unicode scalar values, trims whitespace, maps empty to `None`, and rejects `> 8` chars or control characters.
  - `StudentAircraftChanges` supports `Option<Option<String>>` for `scratchpad` and **does not** contain `label_control`.
  - `ScenarioFile::resolve` validates `[aircraft.student] scratchpad` (rejecting > 8 chars).
- [ ] **Step 2 (Green):** Implement the `atc-shared` types and validators; verify `cargo test --locked -p atc-shared`.
- [ ] **Step 3 (Red):** Add unit and loopback integration tests in `atc-server` (`commands/student.rs` & `tests/student_workflow.rs`) verifying:
  - `AssumeAircraft` succeeds on `Free` (no pending transfer) and rejects when already `Assumed` or `Transferred`.
  - `ReleaseAircraft` succeeds on `Assumed` (no pending transfer) → `Free`, and rejects on `Free`/`Transferred`.
  - `UpdateAircraft` succeeds ONLY when `Assumed`, updates `status`/`assigned_runway`/`assigned_sid`/`assigned_squawk`/`assigned_altitude_ft`/`scratchpad` without mutating `physical`, rejects non-`Assumed` with `Forbidden`, and rejects invalid squawk/altitude/scratchpad (>8 chars) with `BadRequest`.
  - Trainers sending any `StudentCommand` receive `Forbidden`; trainer ground commands never mutate `aircraft.student`.
- [ ] **Step 4 (Green):** Extract `crates/atc-server/src/commands/student.rs`, wire `ReleaseAircraft` and strict guards in `commands.rs`, and pass `cargo test --locked -p atc-server`.

**Acceptance Criteria:**
- `UpdateAircraft` fails with `Forbidden` whenever `label_control != Assumed`, and cannot alter `label_control`.
- `scratchpad` is enforced at `<= 8` chars across scenario loading and live `StudentCommand::UpdateAircraft`.
- `physical` and `student` states remain strictly decoupled under concurrent commands.

---

### Task 1.2: Client student interaction core, `SendStudentCommand` shell wiring, and map label management

**Files:**
- Modify: `crates/atc-client/src/core/role.rs`
- Create: `crates/atc-client/src/core/student_menu.rs`
- Modify: `crates/atc-client/src/core/traffic.rs`
- Modify: `crates/atc-client/src/core/workspace.rs`
- Modify: `crates/atc-client/src/core/view_model.rs`
- Modify: `crates/atc-client/src/shell/controller.rs`
- Modify: `crates/atc-client/src/shell/effects.rs`
- Modify: `crates/atc-client/src/ui/mod.rs`
- Modify: `crates/atc-client/src/ui/map/mod.rs`
- Modify: `crates/atc-client/src/ui/overlays/context_menu.rs`
- Create: `crates/atc-client/src/ui/overlays/mark_editor.rs`

**Steps:**
- [ ] **Step 1 (Red):** Write pure `#[test]` unit tests in `core/student_menu.rs`, `core/role.rs`, and `core/traffic.rs` covering:
  - `StudentInteraction` selection, `retain_selection`, context menu open/dismiss, and inline editor focus/cancel.
  - `student_menu_rows(&AircraftState)` enabling `Assume` on `Free`, `Release` + mark-edit actions on `Assumed`, and showing disabled `"Assume to edit"` cues on non-`Assumed` aircraft.
  - `choose_student_menu_action` emitting `StudentCommand::{AssumeAircraft, ReleaseAircraft, UpdateAircraft}` or opening an inline field editor popover (never constructing `TrainerCommand`).
  - Label line-2 formatting in `core/traffic.rs` appending compact `scratchpad` (`EGLL 36R · TXO · HP B`) and transfer cues cleanly (with final label line-2 details confirmed with user during this task per Q12).
  - `WorkspaceState` emitting `WorkspaceEffect::SendStudentCommand` for student intents and never enabling instructor overlays/anchors in student mode.
- [ ] **Step 2 (Green):** Implement `StudentInteraction` inside `StudentRoleState::Admitted`, `core/student_menu.rs`, `WorkspaceEffect::SendStudentCommand`, and `WorkspaceController::send_student_command` in `shell/effects.rs`.
- [ ] **Step 3 (UI):** Update `ui/map/mod.rs` so student left-click selects aircraft (preserving label drag vs click arbitration) and right-click opens the role-appropriate context menu; add dumb `ui/overlays/mark_editor.rs` for compact inline field popovers (`STS`, `RWY`, `SID`, `CLMB`, `aSSR`, `RMK` with 8-char cap).
- [ ] **Step 4 (Verify):** Run `cargo test --locked -p atc-client` and all four `client-architecture.md` `rg` checks.

**Acceptance Criteria:**
- Student can left-click to select (showing selection halo) and right-click any map label/silhouette to `Assume`, `Release`, and edit marks (`Assumed` only) without seeing any instructor anchors/routes/controls.
- `WorkspaceState` and `student_menu.rs` are 100% pure Rust with unit tests covering all transitions.

---

### Task 1.3: Instructor read-only `STUDENT MARKS` section in `AIRCRAFT CONTROL`

**Files:**
- Modify: `crates/atc-client/src/core/control_panel.rs`
- Modify: `crates/atc-client/src/ui/overlays/control_panel.rs`

**Steps:**
- [ ] **Step 1 (Red):** Add unit tests in `core/control_panel.rs` verifying `ControlPanelProps` includes `student_marks: StudentMarksReadOnlyProps` (`control_summary`, `status_code`, `assigned_runway`, `assigned_sid`, `climb_label`, `assigned_squawk`, `scratchpad`, `flight_plan_summary`) formatted accurately for populated, VFR, and unset fields, and hidden in student mode.
- [ ] **Step 2 (Green):** Add `StudentMarksReadOnlyProps` projection to `core/control_panel.rs` and render the compact 3-line read-only `STUDENT MARKS` strip (keeping `CONTROL_PANEL_WIDTH` slim at Phase 3 proportions and preserving existing GPUI fonts) in `ui/overlays/control_panel.rs` matching [phase-4-instructor-transfers-ui-mockup.png](../specs/phase-4-instructor-transfers-ui-mockup.png).
- [ ] **Step 3 (Verify):** Run `cargo test --locked -p atc-client --lib control_panel::`.

**Acceptance Criteria:**
- Selecting any aircraft as instructor displays every student mark live and read-only inside `AIRCRAFT CONTROL` with zero edit controls.

---

## Story 2: Departure & Arrival Lists, Runway-in-Use Picker & Sector `.sid` Parsing

**Observable Outcome:** The client parses airport runways and `<icao>.sid` procedures from any `.isc` package; Ground (`DEL`/`GND`) hides airborne `Flight` aircraft and out-of-range traffic from both map and lists; students configure one or more active `DEP` and `ARR` runways via a compact top-bar **Runway-in-Use** button & toggle popover (Variant A) that filters the SID picker and flags mismatched SIDs in coral; both roles can toggle compact, collapsible **Departures** and **Arrivals** lists (editable inline for `Assumed` aircraft by students, strictly read-only for instructors).

### Task 2.1: Sector `[RUNWAY]` course & `<icao>.sid` procedure parsing

**Files:**
- Modify: `crates/atc-client/src/sector.rs`

**Steps:**
- [ ] **Step 1 (Red):** Add unit tests in `sector::tests` using isolated `tempfile` fixtures (matching both `ukbb.sid` and `ukdd.sid` formats) verifying:
  - `[RUNWAY]` populates `Airport.runways: Vec<RunwayEnd>` with runway names (`18L`, `36R`) and normalized courses (`183`, `3`), deduplicated cleanly.
  - Auto-discovered `<icao>.sid` AND explicit `[SID] F;<path>` parse `Airport.sids: Vec<SidProcedure>` (`runway`, `name`, `exit_fix`), ignoring `//` comments and waypoint lines, deduplicating by `(runway, name)`.
  - Missing `.sid` files succeed cleanly with empty `sids`.
  - Optional local smoke check against `ukbu-aurora/UKBU.isc` when present (skipped cleanly on CI if absent).
- [ ] **Step 2 (Green):** Implement `RunwayEnd`, `SidProcedure`, and `.sid` discovery/parsing through `PackageFiles` (keeping `SectorIdentity` deterministic across host & student).
- [ ] **Step 3 (Verify):** Run `cargo test --locked -p atc-client --lib sector::`.

**Acceptance Criteria:**
- Arbitrary `.isc` packages load structured runways and SIDs without hardcoded ICAO assumptions; `UKBB` loads all four runways (`18L`/`36R`/`18R`/`36L`) and `36R` SIDs (`BASO1R`, `KAFE1R`, `GOTA2R`, etc.).

---

### Task 2.2: Pluggable `AircraftVisibilityPolicy` and `GroundState` DEP/ARR list projections

**Files:**
- Create: `crates/atc-client/src/core/visibility.rs`
- Create: `crates/atc-client/src/core/lists.rs`
- Modify: `crates/atc-client/src/core/traffic.rs`
- Modify: `crates/atc-client/src/core/mod.rs`

**Steps:**
- [ ] **Step 1 (Red):** Write pure `#[test]` unit tests covering:
  - `AircraftVisibilityPolicy::for_role(role, position_type)`:
    - `Instructor` → visible for all `GroundState`s and distances.
    - `Del` / `Gnd` → hides `GroundState::Flight` and any aircraft `> 5.0 NM` (`9_260 m`) from airport origin.
    - `Twr` → shows ground + airborne within aerodrome envelope (`<= 15.0 NM`, `<= 5_000 ft`), cleanly structured for future `APP`/`CTR` rules.
  - `build_render_items` in `core/traffic.rs` applies `AircraftVisibilityPolicy` so Ground students never see hidden `Flight` aircraft on the map canvas.
  - `core/lists.rs`:
    - `GroundState::{New, Cleared, Pushback, Startup, TaxiOut, DepReady}` → Departures; `GroundState::{Arrived, TaxiIn, Shutdown}` → Arrivals; `Flight` (when visible on `Twr`/Instructor) falls back to `flight_plan` ICAO match.
    - `ListFilter::All` vs `ListFilter::Mine` (`Assumed` or `pending_transfer.is_some()`).
    - `sid_status(&aircraft, &airport.sids)` returning `SidMatch::Vfr`, `SidMatch::Valid`, `SidMatch::Mismatch` (coral warning when `assigned_sid` does not exist for `assigned_runway` while `airport.sids` has entries for that runway), or `SidMatch::Unverified` (when sector has no `.sid` file).
    - `candidate_sids(runway_filter, route, &airport.sids)` prioritizing SIDs whose `exit_fix` matches the first route token.
    - `format_climb_altitude(Option<i32>, FlightRuleType)` (`5000` → `A50`, `10000` → `FL100`, VFR → `---`).
- [ ] **Step 2 (Green):** Implement `core/visibility.rs`, `core/lists.rs`, and integrate `AircraftVisibilityPolicy` into `core/traffic.rs`.
- [ ] **Step 3 (Verify):** Run `cargo test --locked -p atc-client --lib`.

**Acceptance Criteria:**
- On a Ground position, an airborne `GroundState::Flight` aircraft is absent from both `build_render_items` (map) and `build_lists` (DEP & ARR), while the instructor sees it on both.
- SID mismatch detection and route exit-fix SID ordering work deterministically on arbitrary airports.

---

### Task 2.3: Top-bar Runway-in-Use button & compact multi-select popover (Variant A)

**Files:**
- Create: `crates/atc-client/src/core/runways.rs`
- Modify: `crates/atc-client/src/core/role.rs`
- Modify: `crates/atc-client/src/core/workspace.rs`
- Modify: `crates/atc-client/src/core/view_model.rs`
- Create: `crates/atc-client/src/ui/overlays/runway_picker.rs`
- Modify: `crates/atc-client/src/ui/toolbar.rs`
- Modify: `crates/atc-client/src/ui/mod.rs`

**Steps:**
- [ ] **Step 1 (Red):** Add unit tests in `core/runways.rs` covering:
  - Seeding `ActiveRunways` (`dep_runways`, `arr_runways`) locally from `SessionState.active_runway` (without sending any server command).
  - Independent multi-select toggling of `DEP` and `ARR` switches per runway (single runway, split `DEP`/`ARR`, and multiple runways active simultaneously for both `DEP` and `ARR` such as `36R` + `36L`, plus deselecting).
  - Compact top-bar summary label formatting (`RWY: 36R ▾`, `RWY: D 36R · A 36L ▾`, `RWY: D 36R,36L · A 36R,36L ▾`, `RWY: None ▾`) and live SID count across all selected `DEP` runways from `Airport.sids`.
  - Confirming changing active runways never mutates any aircraft's `student.assigned_runway`.
- [ ] **Step 2 (Green):** Implement `core/runways.rs`, wire `ToggleRunwayPicker` / `ToggleActiveRunway { runway, kind }` intents into `WorkspaceState`, and render the dumb Variant A top-bar button and compact `<ICAO> · RUNWAYS IN USE` popover (one row per runway with course + separate `[DEP]` / `[ARR]` multi-select toggle buttons + footer SID count) in `ui/toolbar.rs` and `ui/overlays/runway_picker.rs`.
- [ ] **Step 3 (Verify):** Run `cargo test --locked -p atc-client`.

**Acceptance Criteria:**
- Clicking the top-bar `RWY` button opens the compact Variant A popover where multiple runways can be toggled independently for `DEP` and `ARR` (e.g., `36R` + `36L` active for both).
- Active `DEP` runways filter the Departure List's SID picker whenever an aircraft has no `assigned_runway` yet, and never overwrite existing aircraft marks.

---

### Task 2.4: Compact GPUI Departures & Arrivals lists with inline `Assumed`-only editing & instructor read-only mode

**Files:**
- Create: `crates/atc-client/src/ui/overlays/traffic_lists.rs`
- Modify: `crates/atc-client/src/core/workspace.rs`
- Modify: `crates/atc-client/src/core/view_model.rs`
- Modify: `crates/atc-client/src/shell/controller.rs`
- Modify: `crates/atc-client/src/ui/mod.rs`
- Modify: `crates/atc-client/src/ui/toolbar.rs`
- Modify: `crates/atc-client/src/ui/theme.rs`

**Steps:**
- [ ] **Step 1 (Red):** Add pure Core unit tests in `core/lists.rs` & `core/workspace.rs` verifying:
  - Toggle open/close and collapse/expand for DEP and ARR overlays (`[DEP (N)]`, `[ARR (N)]`).
  - Left-clicking a list row selects that aircraft in both Student and Instructor roles.
  - Clicking an editable cell (`RWY`, `SID`, `CLMB`, `aSSR`, `STS`, `RMK`) in Student mode opens the inline cell editor ONLY when `label_control == Assumed`; clicking an unassumed row sets a non-blocking hint (`"Assume aircraft to edit"`) and emits zero commands.
  - Clicking cells in Instructor mode emits zero commands and opens zero editors (`read_only = true`).
  - Submitting inline cell edits emits `WorkspaceEffect::SendStudentCommand(StudentCommand::UpdateAircraft { .. })` with normalized values (`A50` → `5000`, `FL100` → `10000`, `RMK` capped at 8 chars, octal squawk validation).
- [ ] **Step 2 (Green):** Implement dumb `ui/overlays/traffic_lists.rs` matching [phase-4-student-ground-ui-mockup.png](../specs/phase-4-student-ground-ui-mockup.png) exact columns and compact proportions while **preserving the existing GPUI application fonts** (no custom font-family swap):
  - **Departures:** `CALLSIGN | ATYP | W | FR | ADES | RWY | SID | CLMB | aSSR | STS | RMK`
  - **Arrivals:** `CALLSIGN | ATYP | W | FR | RWY | aSSR | STS | RMK`
- [ ] **Step 3 (Wire):** Connect row left-click, row right-click (opening role context menu), header `ALL`/`MINE` pills, collapse/close buttons, and inline cell pickers/inputs in `shell/controller.rs`.
- [ ] **Step 4 (Verify):** Run `cargo test --locked -p atc-client` and all four `client-architecture.md` `rg` checks.

**Acceptance Criteria:**
- Both lists match the approved column sets (no `STAND`, no `T`, no `ADEP` on Arrivals, `FR` = `I`/`V`) and stay compact and toggleable in the left corners.
- Students edit `Assumed` rows inline with instant WS sync; instructors view live student edits in `READ-ONLY` mode and click rows to focus aircraft in `AIRCRAFT CONTROL`.

---

## Story 3: Sector `[ATC]` Positions, Student Position Login, Emulated Neighbors & Bidirectional Transfers

**Observable Outcome:** Sector `[ATC]` positions load from `.isc`; students join via a 2-step **Join → Position Login** screen onto a specific airport `[ATC]` position; instructors toggle multiple emulated neighbor positions online; both sides execute full bidirectional `Initiate / Accept / Reject / Cancel` transfer handshakes across map labels, context menus, `AIRCRAFT CONTROL`, and the instructor `TRANSFERS` queue HUD.

### Task 3.1: Sector `[ATC]` parsing, session catalog propagation, and authoritative transfer/login server engine

**Files:**
- Modify: `crates/atc-shared/src/role.rs`
- Modify: `crates/atc-shared/src/session.rs`
- Modify: `crates/atc-shared/src/protocol.rs`
- Modify: `crates/atc-client/src/sector.rs`
- Modify: `crates/atc-client/src/host.rs`
- Modify: `crates/atc-server/src/sessions.rs`
- Modify: `crates/atc-server/src/http.rs`
- Modify: `crates/atc-server/src/commands.rs`
- Create: `crates/atc-server/src/commands/transfers.rs`
- Modify: `crates/atc-server/tests/student_workflow.rs`

**Steps:**
- [ ] **Step 1 (Red):** Write unit & integration tests across `sector.rs`, `atc-shared`, and `atc-server` covering:
  - Parsing `[ATC]` (`F;/Airspaces/artcc/ukbu.atc` and inline rows `CALLSIGN;FREQ;`), skipping `//` comments, and synthesizing airport fallback positions when `[ATC]` is absent.
  - `StudentCommand::SelectPosition { callsign }`: validates callsign against `SessionRecord.atc_positions`, sets `position_callsign`, `frequency_mhz`, and derived `StudentPositionType` (`Del`/`Gnd`/`Twr`), removes callsign from `emulated_neighbors` (canceling conflicting pending transfers), and broadcasts `SessionUpdated`.
  - `TrainerCommand::SetEmulatedNeighbors { positions }`: validates callsigns against `atc_positions`, rejects claiming student's own `position_callsign`, deduplicates, and auto-cancels pending transfers for any position taken offline.
  - Full bidirectional transfer state machine (`InitiateInboundTransfer`, `CancelInboundTransfer`, `AcceptTransfer`, `RejectTransfer`, `InitiateTransfer`, `CancelTransfer`, `AcceptOutboundTransfer`, `RejectOutboundTransfer`), verifying all valid transitions, rejecting every invalid state/offline-neighbor transition (`BadRequest`), preserving prior `label_control`/`transferred_to` on inbound reject/cancel, and never mutating student marks or `physical` state.
- [ ] **Step 2 (Green):** Implement `[ATC]` parsing in `sector.rs`, propagate `atc_positions` through `host.rs` and `CreateSessionRequest` into `SessionRecord`, and implement `commands/transfers.rs` + `SelectPosition` / `SetEmulatedNeighbors`.
- [ ] **Step 3 (Verify):** Run `cargo test --locked -p atc-shared -p atc-server` and `cargo test --locked -p atc-client --lib sector::`.

**Acceptance Criteria:**
- Every transfer transition in Spec §3.1 is enforced authoritatively on the server; offline or invalid positions are rejected cleanly without mutating state.
- Student role permissions cannot be elevated by choosing any `[ATC]` position callsign.

---

### Task 3.2: 2-step Student Position Login screen & student transfer controls

**Files:**
- Modify: `crates/atc-client/src/core/role.rs`
- Create: `crates/atc-client/src/core/transfers.rs`
- Modify: `crates/atc-client/src/core/student_menu.rs`
- Modify: `crates/atc-client/src/core/traffic.rs`
- Modify: `crates/atc-client/src/core/workspace.rs`
- Modify: `crates/atc-client/src/core/view_model.rs`
- Create: `crates/atc-client/src/ui/overlays/position_login.rs`
- Modify: `crates/atc-client/src/ui/mod.rs`
- Modify: `crates/atc-client/src/ui/overlays/context_menu.rs`

**Steps:**
- [ ] **Step 1 (Red):** Add unit tests in `core/transfers.rs`, `core/student_menu.rs`, and `core/workspace.rs` verifying:
  - After WebSocket snapshot arrives with `student_position.position_callsign == None`, `WorkspaceViewModel` projects `ScreenViewModel::PositionLogin` listing airport `[ATC]` positions first (with frequencies) and pre-selecting the first station matching `student_position.position_type`.
  - Confirming login emits `SendStudentCommand(StudentCommand::SelectPosition { callsign })`; once `SessionUpdated` populates `position_callsign`, workspace transitions smoothly to the live radar view with the position's `AircraftVisibilityPolicy`.
  - Student right-click menu offers:
    - `Accept Transfer (← POS)` + `Reject Transfer` on `PendingInbound`
    - `Transfer to ▸` listing **only** active `emulated_neighbors` on `Assumed` (disabled cue `"No online neighbors"` if empty)
    - `Cancel Transfer (→ POS)` on `PendingOutbound`
  - Label accent color & line-2 transfer badge (`←DEL`, `→TWR1`) reflect `PendingInbound` (amber) and `PendingOutbound`/`Transferred` (cyan).
- [ ] **Step 2 (Green):** Implement `core/transfers.rs`, `PositionLoginProps`, dumb `ui/overlays/position_login.rs`, and student transfer menu/label rendering.
- [ ] **Step 3 (Verify):** Run `cargo test --locked -p atc-client`.

**Acceptance Criteria:**
- Student joins → selects e.g. `UKBB_GND (118.050)` → enters workspace as `UKBB_GND`, sees only active emulated neighbors in `Transfer to ▸`, and can accept/reject inbound and initiate/cancel outbound transfers.

---

### Task 3.3: Instructor multi-active `ATC · EMULATED NEIGHBORS` selector & Hybrid Transfer UX

**Files:**
- Modify: `crates/atc-client/src/core/transfers.rs`
- Modify: `crates/atc-client/src/core/context_menu.rs`
- Modify: `crates/atc-client/src/core/control_panel.rs`
- Modify: `crates/atc-client/src/core/workspace.rs`
- Modify: `crates/atc-client/src/core/view_model.rs`
- Create: `crates/atc-client/src/ui/overlays/atc_neighbors.rs`
- Create: `crates/atc-client/src/ui/overlays/transfers_hud.rs`
- Modify: `crates/atc-client/src/ui/overlays/context_menu.rs`
- Modify: `crates/atc-client/src/ui/overlays/control_panel.rs`
- Modify: `crates/atc-client/src/ui/toolbar.rs`

**Steps:**
- [ ] **Step 1 (Red):** Add unit tests in `core/transfers.rs`, `core/context_menu.rs`, and `core/control_panel.rs` verifying:
  - `atc_neighbors_props` projects a compact top-bar popover (`EMULATED [ATC]`, zero footprint when closed) grouping `[ATC]` stations into Airport (`<ICAO>_*`) → FIR (`*_CTR`) → inline filter for all sector stations, locks the student's logged-in callsign with a `STU` tag, and toggles positions via `TrainerCommand::SetEmulatedNeighbors`.
  - Instructor right-click menu appends transfer actions cleanly below Phase 3 ground actions (`Transfer as <POS>` directly if 1 neighbor online, or compact submenu if >= 2 online; `Accept Transfer (→ POS)` / `Reject Transfer` on `PendingOutbound`; `Cancel Inbound Transfer` on `PendingInbound`).
  - `ControlPanelProps` includes a single-row contextual `TRANSFER` action bar (`Accept as <POS>` / `Reject` / `Cancel`) keeping the slim Phase 3 panel footprint and existing GPUI fonts.
  - `TransfersHudProps` renders a slim single-line-row `TRANSFERS` strip (`[TRF (N)]` toggle) listing `FROM STUDENT` outbound handoffs (`[✓]` / `[×]`) and `TO STUDENT` pending inbound offers (`[Cancel]`).
- [ ] **Step 2 (Green):** Implement `atc_neighbors.rs`, `transfers_hud.rs`, and update `context_menu.rs` and `control_panel.rs` matching [phase-4-instructor-transfers-ui-mockup.png](../specs/phase-4-instructor-transfers-ui-mockup.png).
- [ ] **Step 3 (Verify):** Run `cargo test --locked -p atc-client` and all four `client-architecture.md` `rg` checks.

**Acceptance Criteria:**
- Instructor can toggle multiple `[ATC]` neighbors online (e.g., `UKBB_DEL` + `UKBB_1_TWR`), offer inbound transfers as a chosen neighbor, and accept/reject student outbound handoffs from either the aircraft menu, `AIRCRAFT CONTROL`, or the `TRANSFERS` queue HUD.

---

## Story 4: Flight Plan Inspector, Session Context Header & Phase 4 E2E Verification

**Observable Outcome:** Both roles can inspect the full read-only Flight Plan Strip for any selected aircraft and see the session context bar (`position · freq`, `METAR`, aircraft count); full end-to-end tests prove every Phase 4 workflow alongside active Phase 3 ground movement, and all workspace quality/architecture gates pass.

### Task 4.1: Read-only Flight Plan Strip & Session Context Header

**Files:**
- Create: `crates/atc-client/src/core/flight_plan.rs`
- Modify: `crates/atc-client/src/core/view_model.rs`
- Modify: `crates/atc-client/src/core/workspace.rs`
- Create: `crates/atc-client/src/ui/overlays/flight_plan.rs`
- Modify: `crates/atc-client/src/ui/toolbar.rs`
- Modify: `crates/atc-client/src/ui/status_bar.rs`
- Modify: `crates/atc-client/src/ui/mod.rs`

**Steps:**
- [ ] **Step 1 (Red):** Add unit tests in `core/flight_plan.rs` & `core/view_model.rs` verifying:
  - `flight_plan_props(selected_aircraft)` formats `CALLSIGN`, `TYPE/WTC`, `IFR`/`VFR`, `ADEP`, `ADES`, `ALTN` (or `---`), `RFL` (`FL360` / `2500 ft` / `---`), `STAND`, `ROUTE`, and `RMK` cleanly for both Student and Instructor roles.
  - `[FPL]` toolbar toggle and `View Flight Plan` menu action open/focus the strip; `×` closes it.
  - Top toolbar & Session Context Bar display student's logged-in `position_callsign · frequency_mhz`, Variant A `RWY` button, `METAR`, `[DEP (N)]`, `[ARR (N)]`, `[FPL]`, and (instructor-only) `[ATC (N)]` / `[Transfers (N)]`.
  - Bottom status bar displays role-accurate hints (student hints never mention anchors/routes).
- [ ] **Step 2 (Green):** Implement `core/flight_plan.rs`, dumb `ui/overlays/flight_plan.rs`, and update `toolbar.rs` / `status_bar.rs`.
- [ ] **Step 3 (Verify):** Run `cargo test --locked -p atc-client`.

**Acceptance Criteria:**
- Selecting an aircraft and opening `[FPL]` (or `View Flight Plan`) displays the complete filed flight plan read-only in the bottom-right strip for both student and instructor.

---

### Task 4.2: Sample scenario refresh, Phase 4 E2E suite, and full verification gate

**Files:**
- Modify: `docs/scenarios/ukbb-ground-sample.toml`
- Create: `crates/atc-client/tests/phase4_student_workflow_e2e_test.rs`
- Modify: `docs/superpowers/specs/2026-12-05-phase-4-student-ground-workflow.md` (mark completed once verified)

**Steps:**
- [ ] **Step 1 (Fixtures):** Update `docs/scenarios/ukbb-ground-sample.toml` (ensuring existing `atc-shared` scenario tests stay updated) to include a representative mix of IFR/VFR departures, arrived traffic, an airborne `ground_state = "flight"` aircraft (to verify Ground visibility filtering), and distinct initial `physical` vs `student` marks including an 8-char `scratchpad`.
- [ ] **Step 2 (E2E Tests):** Write `crates/atc-client/tests/phase4_student_workflow_e2e_test.rs` using `host::spawn` + dual WebSocket clients (instructor + student) driving `WorkspaceState` end-to-end:
  1. Host starts session with `[ATC]` positions and resolved scenario; student joins, enters `SelectPosition`, logs into `UKBB_GND`.
  2. Assert Ground student's `AircraftVisibilityPolicy` hides the `GroundState::Flight` aircraft from both map items and DEP/ARR lists while instructor sees it.
  3. Assert unassumed mark edit is blocked client-side and rejected (`Forbidden`) server-side; student `Assume`s departure, sets `RWY`, `SID` (verifying mismatch detection when `SID` disagrees with `RWY`), `CLMB`, `aSSR`, `STS`, and 8-char `RMK`; assert instructor's `ControlPanelProps` and read-only DEP list reflect every mark live.
  4. Instructor executes Phase 3 ground movement (`MarkClearanceReceived` → `StartPushback` → `SetGroundRoute` → `MoveGroundAircraft`) concurrently and verifies student marks remain untouched (§5 independence).
  5. Instructor enables `UKBB_DEL` and `UKBB_1_TWR` via `SetEmulatedNeighbors`, initiates inbound transfer (`UKBB_1_TWR` → student on arrival), student accepts → `Assumed`; student initiates outbound transfer (`→ UKBB_1_TWR` on departure), instructor accepts → `Transferred` (`transferred_to = Some("UKBB_1_TWR")`); also cover reject and cancel paths.
- [ ] **Step 3 (Verification Gate):** Run:
  ```sh
  cargo test --workspace --locked
  cargo clippy --workspace --all-targets --locked
  rg 'gpui::.*(Context|Window|App|Entity|IntoElement|Render|Element|Task|FocusHandle|ScrollHandle|div|canvas)' crates/atc-client/src/core/
  rg '\b(tokio|reqwest|tokio_tungstenite|axum|atc_server|std::net|std::env|crate::host|crate::transport|crate::shell|crate::ui)\b' crates/atc-client/src/core/
  rg '\b(TrainerCommand|StudentCommand|WsHandle|WsCommandSender|HttpClient|crate::host|crate::transport|crate::shell|tokio::)\b' crates/atc-client/src/ui/
  rg '\b(is_student|self\.student\.is_some)\b' crates/atc-client/src/
  ```
  Run `atc-pr-review` on the branch diff before creating PRs.

**Acceptance Criteria:**
- All workspace unit, integration, and Phase 4 E2E tests pass; zero Clippy warnings; all four `client-architecture.md` `rg` checks return zero matches.
