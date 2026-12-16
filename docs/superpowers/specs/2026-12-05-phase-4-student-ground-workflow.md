# Phase 4 Specification: Student Ground Workflow, DEP/ARR Lists, and Artificial-Neighbor Transfers

Date: 2026-12-05

Status: Completed. This specification expands [design-doc.md](./design-doc.md) Sections 3, 4, 5, 8, 9, 10, and 11, and conforms to [client-architecture.md](./client-architecture.md).

**GitHub Tracking:** Epic [#73](https://github.com/Fly-Style/atc-trainer/issues/73) → Stories [#74](https://github.com/Fly-Style/atc-trainer/issues/74) ([#75](https://github.com/Fly-Style/atc-trainer/issues/75), [#76](https://github.com/Fly-Style/atc-trainer/issues/76), [#77](https://github.com/Fly-Style/atc-trainer/issues/77)), [#78](https://github.com/Fly-Style/atc-trainer/issues/78) ([#79](https://github.com/Fly-Style/atc-trainer/issues/79), [#80](https://github.com/Fly-Style/atc-trainer/issues/80), [#81](https://github.com/Fly-Style/atc-trainer/issues/81), [#82](https://github.com/Fly-Style/atc-trainer/issues/82)), [#83](https://github.com/Fly-Style/atc-trainer/issues/83) ([#84](https://github.com/Fly-Style/atc-trainer/issues/84), [#85](https://github.com/Fly-Style/atc-trainer/issues/85), [#86](https://github.com/Fly-Style/atc-trainer/issues/86)), [#87](https://github.com/Fly-Style/atc-trainer/issues/87) ([#88](https://github.com/Fly-Style/atc-trainer/issues/88), [#89](https://github.com/Fly-Style/atc-trainer/issues/89)).

Visual references:
- Student workspace, DEP/ARR lists, right-click menu & Flight Plan strip: ![Phase 4 Student Ground UI Mockup](./phase-4-student-ground-ui-mockup.png)
- Instructor read-only student marks, emulated `[ATC]` neighbors & Transfers HUD: ![Phase 4 Instructor Transfers UI Mockup](./phase-4-instructor-transfers-ui-mockup.png)

---

## 1. Purpose, Story Priority, and Scope

Phase 4 completes the Stage 1 Ground live-training workflow on top of Phase 3's instructor-operated ground simulation by delivering the student-side operational display, interactive clearance/status management, compact Departure & Arrival lists, sector-backed Runway-in-Use / SID selection, student position login, and instructor-emulated artificial-neighbor transfers.

### Prioritized Delivery Stories

Work is sequenced into four vertical stories so the shared domain/command contract lands before the list UI and bidirectional transfers layer cleanly onto both map labels and lists without rework:

1. **Story 1 — Student Aircraft Management & Instructor Read-Only View:**
   - Finalize decoupled `StudentAircraftState`, `StudentStatus`, `scratchpad` (max 8 chars), and strict `Assumed`-only `StudentCommand` validation in `atc-shared` and `atc-server`.
   - Wire `SendStudentCommand` and `StudentInteraction` in `atc-client` (three-layer architecture).
   - Deliver student aircraft selection, right-click context menu (`Assume`, `Release`, mark editing), and read-only `STUDENT MARKS` visibility inside the instructor's `AIRCRAFT CONTROL` overlay.
2. **Story 2 — Departure & Arrival Lists, Runway-in-Use Picker & Sector `.sid` Parsing:**
   - Extend `sector.rs` to parse structured `[RUNWAY]` courses and auto-discovered `<icao>.sid` procedures.
   - Implement `AircraftVisibilityPolicy` (`DEL`/`GND` hides `GroundState::Flight` on both map and lists beyond surface range; `GroundState`-based DEP/ARR bucketing; instructor always sees all traffic).
   - Deliver the top-bar **Runway-in-Use** button & compact toggle popover (Variant A: separate multi-select `DEP` and `ARR` switches per runway, local student state, source of SID filtering & coral mismatch warnings) and compact, toggleable, collapsible **Departures** and **Arrivals** overlay lists (editable inline for `Assumed` aircraft by students; read-only for instructors).
3. **Story 3 — Sector `[ATC]` Positions, Student Position Login, Emulated Neighbors & Bidirectional Transfers:**
   - Parse `[ATC]` stations (`CALLSIGN;FREQ;`) from `.isc` sector packages and pass the catalog to `atc-server` at session creation.
   - Upgrade student entry into a 2-step **Join → Position Login** flow where the student logs into a specific airport `[ATC]` position (strictly retaining the Student role).
   - Deliver instructor **multi-active emulated neighbor positions** (`ATC · EMULATED NEIGHBORS`), server-authoritative bidirectional transfer handshakes (`PendingInbound` / `PendingOutbound` / `Transferred`), student transfer controls, and instructor **Hybrid Transfer UX** (right-click submenu + `AIRCRAFT CONTROL` actions + `TRANSFERS` queue HUD).
4. **Story 4 — Flight Plan Inspector, Session Context Header & Phase 4 E2E Verification:**
   - Deliver the compact read-only **Flight Plan Strip** (both roles), the **Session Context Header** (position callsign/frequency, METAR, active count), sample scenario refinements, and end-to-end integration tests plus `client-architecture.md` compliance verification.

### Explicit Non-Goals & Deferred Scope

- **Strict §5 independence remains enforced in Phase 4:** Student informational marks and `label_control` / transfers never trigger, block, or gate physical aircraft movement, and instructor movement commands never mutate student marks. Any future gating of `physical.ground_state` on `student.status` remains deferred to a later polishing phase.
- **Co-instructor join strings, last-write-wins multi-instructor conflicts, disconnect slot takeover, and direct-IP hosting hardening** remain in **Phase 5**.
- **`.lnmperf` profiles, runway takeoff/landing roll, VFR traffic patterns, and airborne movement** remain in **Phase 6** (Phase 4 prepares the pluggable `AircraftVisibilityPolicy` hook for `TWR`/future `APP`/`CTR` distance + altitude filtering without adding airborne physics).
- **Flying SID/STAR trajectories** remains in **Phase 7** (Phase 4 parses `<icao>.sid` metadata—runway, SID name, exit fix—for student clearance assignment and mismatch highlighting only).
- **Persistence, crash recovery, and replay** remain in **Phase 9**.
- **Free-draggable floating window manager** for DEP/ARR/FPL panels is deferred; Phase 4 uses toggleable, collapsible corner overlays to keep map ergonomics clean and layout math minimal.
- **Separate `assigned_stand` field** is omitted; controllers record parking/taxi notes in the 8-character `RMK` scratchpad.
- **Final map label line-2 micro-tuning** will be refined during Story 1's label management task using the compact 2-line baseline defined in Section 7.

---

## 2. Domain Model & Protocol Contract (`atc-shared` & `atc-server`)

### 2.1 `StudentStatus` & `StudentAircraftState`

Extend `StudentStatus` (`crates/atc-shared/src/aircraft.rs`) to complete Ground/Tower clearance tracking:

| Variant | Wire value | Short code | Typical list |
| --- | --- | --- | --- |
| `None` | `none` | *(none / `---`)* | DEP / ARR |
| `Cleared` | `cleared` | `CLR` | DEP |
| `Pushback` | `pushback` | `PUSH` | DEP |
| `Startup` | `startup` | `STUP` | DEP |
| `TaxiOut` | `taxi_out` | `TXO` | DEP |
| `DepReady` | `dep_ready` | `RDY` | DEP |
| `Lineup` | `lineup` | `LNUP` | DEP |
| `Takeoff` | `takeoff` | `TKOF` | DEP |
| `TaxiIn` | `taxi_in` | `TXI` | ARR |
| `Parked` | `parked` | `PRKD` | ARR |

Update `StudentAircraftState`:

```rust
pub const MAX_SCRATCHPAD_CHARS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "direction", rename_all = "snake_case")]
pub enum PendingTransfer {
    /// Instructor (emulating an artificial neighbor) offered this aircraft to the student.
    Inbound { from_position: String },
    /// Student offered this assumed aircraft to an active artificial neighbor.
    Outbound { to_position: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StudentAircraftState {
    #[serde(default, skip_serializing_if = "is_default")]
    pub label_control: LabelControlState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_transfer: Option<PendingTransfer>,
    /// Artificial neighbor holding the aircraft after an accepted outbound transfer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transferred_to: Option<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub status: StudentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_runway: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_sid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_squawk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_altitude_ft: Option<i32>,
    /// Short free-text controller scratchpad (trimmed, max 8 Unicode scalar values, no control chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratchpad: Option<String>,
}
```

### 2.2 `StudentPositionType`, `AtcPosition`, and `SessionState`

- Extend `StudentPositionType` (`crates/atc-shared/src/role.rs`) with `Del` alongside `Gnd` and `Twr` (ready for future `App` / `Ctr`).
- Add `AtcPosition` (`crates/atc-shared/src/session.rs`):
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
  pub struct AtcPosition {
      pub callsign: String,
      pub frequency_mhz: String,
  }
  ```
- Extend `StudentPosition`:
  - `position_callsign: Option<String>` (e.g., `Some("UKBB_GND")` once logged onto a specific position; `None` while on the post-join position-selection screen)
  - `frequency_mhz: Option<String>` (e.g., `Some("118.050")`)
- Extend `SessionState` and `CreateSessionRequest`:
  - `atc_positions: Vec<AtcPosition>` — parsed from the host's loaded `.isc` `[ATC]` section at session creation (authoritative catalog for position login and transfer validation).
  - `emulated_neighbors: Vec<String>` — ordered list of currently active instructor-emulated neighbor callsigns from `atc_positions`.
- Extend `SessionUpdatedPayload` so position login (`student_position: Option<StudentPosition>`) and emulated-neighbor toggles (`emulated_neighbors: Option<Vec<String>>`) broadcast incrementally without resending the full aircraft list.

### 2.3 Validation & Strict Edit Guard Rules

1. **Strict `Assumed`-only editing (Q4 = A):**
   - `StudentCommand::UpdateAircraft` MUST be rejected (`AppError::Forbidden`) unless `aircraft.student.label_control == LabelControlState::Assumed`.
   - Remove `label_control` from `StudentAircraftChanges` so `UpdateAircraft` can never bypass the assume/release/transfer state machine.
2. **Field validation (`atc-shared/src/validation.rs`):**
   - `assigned_squawk`: 4-digit octal string (`0000`–`7777`).
   - `assigned_altitude_ft`: finite range `0..=60_000` ft.
   - `assigned_runway` / `assigned_sid`: trimmed non-empty ASCII (max 16 chars, no control chars); `Some(None)` clears the field.
   - `scratchpad`: trimmed, `chars().count() <= 8`, no control characters; empty string normalizes to `None`.
3. **Role isolation:**
   - Trainers sending any `StudentCommand` → `AppError::Forbidden`.
   - Students sending any `TrainerCommand` → `AppError::Forbidden`.
   - No `TrainerCommand` mutates `aircraft.student.{status, assigned_runway, assigned_sid, assigned_squawk, assigned_altitude_ft, scratchpad}`.
   - No `StudentCommand` mutates `aircraft.physical`.

---

## 3. Bidirectional Transfer & Label Control State Machine

```mermaid
stateDiagram-v2
    [*] --> Free
    Free --> Assumed : Student AssumeAircraft
    Assumed --> Free : Student ReleaseAircraft

    Free --> PendingInbound : Instructor InitiateInboundTransfer(from)
    Transferred --> PendingInbound : Instructor InitiateInboundTransfer(from)
    PendingInbound --> Assumed : Student AcceptTransfer
    PendingInbound --> Free : Student RejectTransfer / Instructor CancelInboundTransfer (if prior Free)
    PendingInbound --> Transferred : Student RejectTransfer / Instructor CancelInboundTransfer (if prior Transferred)

    Assumed --> PendingOutbound : Student InitiateTransfer(to)
    PendingOutbound --> Assumed : Student CancelTransfer / Instructor RejectOutboundTransfer
    PendingOutbound --> Transferred : Instructor AcceptOutboundTransfer
```

### 3.1 Exact Command & Guard Matrix

| Actor | Command | Preconditions | Resulting mutation |
| --- | --- | --- | --- |
| Student | `SelectPosition { callsign }` | Callsign exists in session's `atc_positions` (or fallback airport list when `[ATC]` is empty) | Sets `student_position.position_callsign`, `frequency_mhz`, and derived `position_type` (`Del`/`Gnd`/`Twr`); removes callsign from `emulated_neighbors` if present (canceling any pending transfers with that callsign); broadcasts `SessionUpdated` |
| Student | `AssumeAircraft { aircraft_id }` | `label_control == Free` and `pending_transfer.is_none()` | `label_control = Assumed`, `transferred_to = None` |
| Student | `ReleaseAircraft { aircraft_id }` | `label_control == Assumed` and `pending_transfer.is_none()` | `label_control = Free` |
| Student | `UpdateAircraft { aircraft_id, changes }` | `label_control == Assumed` | Applies validated mark changes only |
| Student | `AcceptTransfer { aircraft_id }` | `pending_transfer == Some(Inbound { .. })` | `label_control = Assumed`, `pending_transfer = None`, `transferred_to = None` |
| Student | `RejectTransfer { aircraft_id }` | `pending_transfer == Some(Inbound { .. })` | `pending_transfer = None` (restores prior `label_control` & `transferred_to`) |
| Student | `InitiateTransfer { aircraft_id, target_position }` | `label_control == Assumed`, `pending_transfer.is_none()`, `target_position` in `emulated_neighbors` | `pending_transfer = Some(Outbound { to_position })` |
| Student | `CancelTransfer { aircraft_id }` | `pending_transfer == Some(Outbound { .. })` | `pending_transfer = None` (remains `Assumed`) |
| Instructor | `SetEmulatedNeighbors { positions }` | Every callsign in `atc_positions` (case-insensitive normalized), deduplicated, and `!= student_position.position_callsign` | Replaces `emulated_neighbors`; auto-cancels any `PendingTransfer` whose `from_position`/`to_position` was taken offline; broadcasts `SessionUpdated` + any affected `AircraftUpdated` |
| Instructor | `InitiateInboundTransfer { aircraft_id, from_position }` | `from_position` in `emulated_neighbors`, `label_control != Assumed`, `pending_transfer.is_none()` | `pending_transfer = Some(Inbound { from_position })` |
| Instructor | `CancelInboundTransfer { aircraft_id }` | `pending_transfer == Some(Inbound { .. })` | `pending_transfer = None` |
| Instructor | `AcceptOutboundTransfer { aircraft_id }` | `pending_transfer == Some(Outbound { to_position })` | `label_control = Transferred`, `transferred_to = Some(to_position)`, `pending_transfer = None` |
| Instructor | `RejectOutboundTransfer { aircraft_id }` | `pending_transfer == Some(Outbound { .. })` | `pending_transfer = None` (remains `Assumed`) |

Invalid transitions return `AppError::BadRequest` (`CommandRejected` over WebSocket) without mutating state.

---

## 4. Sector Data Extensions (`crates/atc-client/src/sector.rs`)

All new sector parsers are arbitrary-sector compatible (zero hardcoded `UKBB`/`UKBU` assumptions) and read through `PackageFiles` so host and student compute identical `SectorIdentity` hashes.

### 4.1 Structured Airport Runways (`[RUNWAY]`)

In addition to existing `LabelKind::Runway` canvas labels, parse each `[RUNWAY]` row (`ICAO;RWY1;RWY2;ELEV1;ELEV2;CRS1;CRS2;LAT1;LON1;LAT2;LON2;`) into `Airport.runways: Vec<RunwayEnd>`:

```rust
pub struct RunwayEnd {
    pub name: String,             // e.g. "36R", "18L"
    pub course_deg: Option<u16>,  // parsed & normalized 0..=359, e.g. Some(3), Some(183)
}
```

### 4.2 Auto-Discovered & Included SIDs (`[SID]` / `<icao>.sid`)

- Support explicit `[SID]` `F;<path>` declarations AND automatic `<icao>.sid` discovery in the sector include roots (mirroring existing `<icao>.gts` discovery).
- Parse procedure header lines (`<ICAO>;<RUNWAY>;<SID_NAME>;<ENTRY_FIX>;<EXIT_FIX>;...`, ignoring `//` comments and 3-field waypoint lines) into `Airport.sids: Vec<SidProcedure>`:
  ```rust
  pub struct SidProcedure {
      pub runway: String,     // e.g. "36R"
      pub name: String,       // e.g. "BASO1R"
      pub exit_fix: String,   // e.g. "BASOR"
  }
  ```
- Deduplicate by `(runway, name)` case-insensitively. Missing `.sid` files are non-fatal (empty `sids` list; UI falls back gracefully to free-text SID input).

### 4.3 Sector `[ATC]` Positions

- Parse `[ATC]` section (both `F;<path>` includes like `F;/Airspaces/artcc/ukbu.atc` and inline rows) where each record has `CALLSIGN;FREQUENCY;...` (stripping `//` comments via `records()`).
- Store `Sector.atc_positions: Vec<AtcPosition>` in file order, deduplicated case-insensitively by callsign.
- Derive `StudentPositionType` from a callsign suffix:
  - `*_DEL` → `StudentPositionType::Del`
  - `*_GND` → `StudentPositionType::Gnd`
  - `*_TWR` (or other aerodrome position) → `StudentPositionType::Twr`
- If a sector package defines no `[ATC]` entries, synthesize standard airport fallback entries (`<ICAO>_DEL`, `<ICAO>_GND`, `<ICAO>_TWR`, `<ICAO>_APP`) so arbitrary minimal sectors remain playable.

---

## 5. Visibility Policy, DEP/ARR Lists & Runway-in-Use Picker

### 5.1 Pluggable `AircraftVisibilityPolicy` (`core/visibility.rs`)

Visibility is evaluated purely in Layer 1 (`core/`) from the participant's role, logged-in position type, airport origin, and each aircraft's `PhysicalAircraftState`:

| Viewer | Map & List Visibility Rule |
| --- | --- |
| **Instructor** | Always sees **all** aircraft (no state, distance, or altitude filter). |
| **Student (`Del` / `Gnd`)** | Uses `ControlledVolume::SURFACE`: shows **all** surface traffic (`physical.ground_state != GroundState::Flight`) at the session airport on both the map canvas and DEP/ARR lists without a horizontal distance cutoff (`range_nm: 5.0` is retained as metadata only). Airborne `Flight` aircraft are hidden from **both** the map canvas and DEP/ARR lists. |
| **Student (`Twr`)** | Uses `ControlledVolume::TOWER` (shared with server departure removal): shows ground + airborne traffic within `<= 15.0 NM` horizontal distance of the aerodrome reference point and `altitude_ft <= 5_000 ft` field-relative height. |

### 5.2 `GroundState`-Based DEP / ARR Classification (`core/lists.rs`)

For aircraft visible to the viewer:

- **Departure List:** `GroundState::{New, Cleared, Pushback, Startup, TaxiOut, DepReady}`
- **Arrival List:** `GroundState::{Arrived, TaxiIn, Shutdown}`
- **Airborne (`GroundState::Flight`):** Hidden for `Del`/`Gnd`. When visible (`Twr` or `Instructor`), classified by `flight_plan`: `departure_airfield == airport_icao` → DEP; `destination_airfield == airport_icao` → ARR (local flights appear in DEP while climbing/initial, or both if `ADEP == ADES`).

### 5.3 Departure & Arrival List Layout, Columns & Interactions

Both lists are compact, toggleable, collapsible corner overlays (top-left `DEPARTURES`, bottom-left `ARRIVALS`, toggled via `[DEP (N)]` / `[ARR (N)]` top-bar buttons; keeping the map unobstructed). **Preserve the existing GPUI application fonts during implementation**—do not bundle or switch font families (the condensed-bold typeface in the mockups is for mockup readability only).

- **Departures Columns (11 columns — no `STAND`, no `T`):**
  `CALLSIGN | ATYP | W | FR | ADES | RWY | SID | CLMB | aSSR | STS | RMK`
- **Arrivals Columns (8 columns — no `ADEP`, no `STAND`, no `T`):**
  `CALLSIGN | ATYP | W | FR | RWY | aSSR | STS | RMK`
- **Visual encodings:**
  - Left `3 px` row accent bar + `CALLSIGN` color reflects control/transfer state (`Free` neutral `#e0e4e1`, `Assumed` green `#71daa1`, `PendingInbound` amber `#ffc15c`, `PendingOutbound`/`Transferred` cyan `#67cde8`).
  - `FR` displays `I` (muted) for IFR and `V` (cyan) for VFR.
  - `W` highlights `L` and `H`/`J` in amber; `RWY` green; `SID` green (or **coral `#ff7b6b`** if the assigned SID is not valid for `assigned_runway` in `Airport.sids`, or neutral `VFR` for VFR flights); `CLMB` cyan (`A50` for `5000 ft`, `FL100` for `10000+ ft`, `---` for VFR/unset); `aSSR` amber.
  - `ALL` / `MINE` filter pills on the list header (`MINE` = `Assumed` or `pending_transfer.is_some()`).
- **Interactions:**
  - **Left-clicking a row** selects that aircraft (cross-highlighting its map halo/label and updating the Flight Plan strip for students, or `AIRCRAFT CONTROL` for instructors).
  - **Right-clicking a row** opens the same role-appropriate aircraft context menu as right-clicking the map label.
  - **Student inline cell editing (strictly `Assumed` only):**
    - Clicking `RWY`, `SID`, `CLMB`, `aSSR`, `STS`, or `RMK` on an `Assumed` row opens a compact anchored inline dropdown or input popover (`Esc` cancels, `Enter`/selection dispatches `StudentCommand::UpdateAircraft`).
    - Clicking an editable cell on a non-`Assumed` row does not mutate state and surfaces a concise cue (`"Assume aircraft to edit"`).
  - **Instructor read-only view:** Displays a `READ-ONLY` pill in the list header; all cell editors are disabled so instructors can inspect student marks live without ever mutating them.

### 5.4 Top-Bar Runway-in-Use Button & Picker (Variant A — Compact Multi-Select Popover)

- Placed in the student top toolbar as a single compact button summarizing active selections (e.g., `[RWY: 36R ▾]`, `[RWY: D 36R · A 36L ▾]`, or `[RWY: D 36R,36L · A 36R,36L ▾]`).
- Clicking the button opens a tight popover (`<ICAO> · RUNWAYS IN USE`) directly beneath the button:
  - One row per `RunwayEnd` in `Airport.runways` showing runway designator (`18L`, `36R`, `18R`, `36L`), magnetic course (`183°`/`003°`), and two **independent multi-select toggle buttons**: `[DEP]` (green when active) and `[ARR]` (cyan when active).
  - Multiple runways may be active simultaneously for **both** `DEP` and `ARR` (e.g., `36R` and `36L` both enabled for `DEP` and/or `ARR` at UKBB).
  - Footer displays the live active SID count loaded from `<icao>.sid` across all selected `DEP` runways (e.g., `SID source: DEP 36R, 36L · 32 SIDs (ukbb.sid)`).
- **State ownership & SID filtering:**
  - Active `DEP` and `ARR` runway sets (`dep_runways`, `arr_runways`) are **local student workspace state** seeded from `SessionState.active_runway` on session connect (never mutating server state or silently overwriting existing per-aircraft `assigned_runway` marks).
  - Opening the `SID` cell picker for a departure filters `Airport.sids` by `aircraft.student.assigned_runway` (falling back to the union of all student-selected active `DEP` runways if unset), floating SIDs whose `exit_fix` matches the first route token of `flight_plan.route` to the top.

---

## 6. Student Position Login, Emulated Neighbors & Instructor UI

### 6.1 2-Step Student Position Login

1. **Step 1 — Join Session:** Student enters `Host Address` + `Join String` (as today) and confirms matching local `.isc` sector.
2. **Step 2 — Position Login:** Before entering the live radar workspace (when `student_position.position_callsign.is_none()`), the student sees a focused **Select ATC Position** screen listing the session's `[ATC]` stations for the exercise airport first (e.g., `UKBB_DEL · 130.275`, `UKBB_GND · 118.050`, `UKBB_1_TWR · 119.300`, `UKBB_2_TWR · 119.650`), pre-selecting the first station matching the scenario's `student_position_type`. Clicking **Log In as `<CALLSIGN>`** sends `StudentCommand::SelectPosition { callsign }`.
3. Once acknowledged via `SessionUpdated`, the student enters the workspace with their logged-in callsign and frequency shown in the top bar (e.g., `STUDENT  UKBB_GND · 118.050`) and their matching `AircraftVisibilityPolicy` active.

### 6.2 Instructor Multi-Active Emulated Neighbors & Hybrid Transfer UX

All instructor additions MUST stay minimalistic and preserve the slim Phase 3 overlay footprint (`~280 px` panel width, existing GPUI fonts):

- **`EMULATED [ATC]` popover (top-bar toggle `[ATC: … ▾]`):**
  - Compact `~260 px` popover (zero footprint when closed) listing the sector's `[ATC]` positions grouped as **Airport (`<ICAO>_*`) → FIR (`*_CTR`) → inline filter for all sector `[ATC]`**.
  - Shows the student's logged-in position locked with a `STU` tag; single-line rows (`callsign · freq · ✓`) toggle one or more neighbor positions online (`TrainerCommand::SetEmulatedNeighbors`).
  - Only online emulated neighbors appear in the student's `Transfer to ▸` menu and the instructor's `Transfer as ▸` submenu.
- **Hybrid Transfer Controls (instructor):**
  1. **Right-click aircraft menu:** Appends transfer actions below existing Phase 3 ground actions (`Transfer as ▸` listing active emulated neighbors—1-click if only 1 neighbor is online; or `Accept Transfer (→ POS)` / `Reject Transfer` when outbound pending; or `Cancel Inbound Transfer` when inbound pending).
  2. **`AIRCRAFT CONTROL` overlay (slim Phase 3 width):** Adds a compact 3-line read-only **`STUDENT MARKS`** strip (`STS · RWY · SID · CLMB`, `aSSR · RMK · FPL summary`, `label_control / transfer`), a single-row contextual **`TRANSFER`** action bar (`Accept as <POS>` / `Reject` / `Cancel`), and a compact `Flight Plan` button.
  3. **Compact `TRANSFERS` strip (`[TRF (N)]` toggle):** Slim corner strip (`~280–310 px` wide) with single-line rows for `FROM STUDENT` outbound handoffs (`[✓]` / `[×]`) and `TO STUDENT` pending inbound offers (`[Cancel]`).

---

## 7. Flight Plan Strip, Session Context & Map Label Baseline

- **Read-Only Flight Plan Strip (`[FPL]` toggle, both roles):** Displays `CALLSIGN`, `TYPE/WTC`, `IFR`/`VFR`, `ADEP`, `ADES`, `ALTN`, `RFL` (`cruise_altitude_ft`), physical `STAND`, full `ROUTE`, and filed `RMK` for the currently selected aircraft.
- **Session Context Bar:** Displays `METAR` (from `SessionState.metar`) and live connection/aircraft count cleanly below the top toolbar.
- **Map Label Baseline (2-line compact box, refined during Story 1):**
  - Line 1: `CALLSIGN TYPE/WTC` (colored by control/transfer state).
  - Line 2: Compact tokens (`ADES RWY · STS · RMK · ←POS/→POS` for departures; `ADEP/ICAO RWY · STS · RMK · ←POS/→POS` for arrivals), keeping `SID`, `CLMB`, and `aSSR` in the DEP/ARR lists and inline editors.
- **Three-Layer Compliance (`client-architecture.md`):**
  - All state machines, visibility policies, list projections, runway/SID matchers, transfer guards, and view-model builders live in `crates/atc-client/src/core/` with zero `gpui::Context`/`Window`/`App`/`Entity`/`Render` or `tokio` imports and zero `is_student` boolean flags.
  - `shell/` owns GPUI widget handles (inline text inputs, scroll handles, focus handles) and dispatches `SendStudentCommand` / `SendTrainerCommand`.
  - `ui/` renders read-only props and emits semantic `UiEvent`s only.

---

## 8. Acceptance Criteria Summary

- [x] `StudentAircraftState` supports `DepReady`/`Parked`, `scratchpad` (<= 8 chars), `PendingTransfer` (`Inbound`/`Outbound`), and `transferred_to`; server enforces strict `Assumed`-only edits (`UpdateAircraft` cannot mutate `label_control`) and strict §5 role/physical-state decoupling.
- [x] Student can select aircraft, open the right-click menu, `Assume`/`Release`, and edit all informational marks on map labels and inline in DEP/ARR lists; instructor views all student marks read-only in `AIRCRAFT CONTROL` and in read-only DEP/ARR lists without ever mutating them.
- [x] `sector.rs` parses structured `[RUNWAY]` courses, auto-discovered `<icao>.sid` procedures, and `[ATC]` positions across arbitrary `.isc` packages while preserving deterministic `SectorIdentity`.
- [x] Student top-bar **Runway-in-Use** button (Variant A compact multi-select `DEP`/`ARR` popover) selects one or more active `DEP` and `ARR` runways locally, filters the SID picker by `assigned_runway` (falling back to active `DEP` runways with route exit-fix matching), and highlights mismatched SIDs in coral.
- [x] Compact **Departures** (`CALLSIGN | ATYP | W | FR | ADES | RWY | SID | CLMB | aSSR | STS | RMK`) and **Arrivals** (`CALLSIGN | ATYP | W | FR | RWY | aSSR | STS | RMK`) lists enforce `AircraftVisibilityPolicy` (`DEL`/`GND` hides `GroundState::Flight` on both map and lists and restricts surface visibility to `5 NM`; `GroundState`-based bucketing; instructor sees all traffic).
- [x] 2-step **Join → Position Login** lets a student log onto a specific airport `[ATC]` position (while enforcing Student role permissions), and instructor can toggle multiple emulated `[ATC]` neighbors online and execute full bidirectional `Initiate / Accept / Reject / Cancel` transfer handshakes via right-click menu, `AIRCRAFT CONTROL`, and `TRANSFERS` HUD.
- [x] Read-only **Flight Plan Strip** and **Session Context Bar** (`position · freq`, `METAR`, active count) work for both roles, all workspace tests + `phase4_student_workflow_e2e_test` pass, and all four `client-architecture.md` `rg` compliance checks return zero matches.
