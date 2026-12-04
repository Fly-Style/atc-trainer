# Phase 3 Specification: Ground Anchors, Instructor Ground State Machine, and 1 Hz Ground Movement

Date: 2026-11-30

Status: Agreed baseline specification for Phase 3 (**Ground anchors & instructor ground movement**), expanding [design-doc.md](./design-doc.md) Sections 4, 6, 8, 9, 10, and 11.

**GitHub Tracking:** Epic [#35](https://github.com/Fly-Style/atc-trainer/issues/35) → Stories [#36](https://github.com/Fly-Style/atc-trainer/issues/36) ([#40](https://github.com/Fly-Style/atc-trainer/issues/40), [#41](https://github.com/Fly-Style/atc-trainer/issues/41)), [#37](https://github.com/Fly-Style/atc-trainer/issues/37) ([#42](https://github.com/Fly-Style/atc-trainer/issues/42), [#43](https://github.com/Fly-Style/atc-trainer/issues/43), [#44](https://github.com/Fly-Style/atc-trainer/issues/44)), [#38](https://github.com/Fly-Style/atc-trainer/issues/38) ([#45](https://github.com/Fly-Style/atc-trainer/issues/45), [#46](https://github.com/Fly-Style/atc-trainer/issues/46), [#47](https://github.com/Fly-Style/atc-trainer/issues/47), [#48](https://github.com/Fly-Style/atc-trainer/issues/48)), [#39](https://github.com/Fly-Style/atc-trainer/issues/39) ([#49](https://github.com/Fly-Style/atc-trainer/issues/49)).

Visual reference: ![Phase 3 Instructor Ground Control UI Mockup](./phase-3-instructor-ground-ui-mockup.png)

---

## 1. Purpose and Scope

Phase 3 delivers instructor-operated ground movement on top of Phase 2's scenario loading, WebSocket state synchronization, and GPUI sector viewer:

- Extended per-airport ground anchor format (`anchors/<ICAO>.toml`) with taxi-speed classification (`15 kt` standard / `30 kt` main) and pushback capabilities (`PUSHBACK_FACING_XXX`).
- Server-authoritative airport anchor catalog, instructor ground operational state machine (`GroundState`), and command validation.
- Unified **1-second (1 Hz)** per-session ground simulation tick loop with finite monotonic acceleration/deceleration, bounded corner-fillet turns, atomic pushback, `Move`/`Stop` with route preservation, live route editing, and occupied-anchor auto-stop.
- Real-world metric top-down aircraft silhouettes (fuselage, wings, tailplane) and larger, draggable aircraft labels with leader lines rendered for both roles, plus instructor-only anchor visualization, right-click state-filtered context menu (on label or silhouette), pushback heading picker, on-map filleted route overlay, and a compact selected-aircraft Path & Control overlay box (keeping the map full-width).

### Explicit Non-Goals & Deferred Scope

- **Student mark editing, right-click label control (`free`/`assumed`/`transferred`), departure/arrival lists, and artificial-neighbor transfers** remain in **Phase 4**.
- **Co-instructor admission, last-write-wins multi-instructor conflicts, and disconnect slot takeover** remain in **Phase 5**.
- **`.lnmperf` performance files, runway takeoff/landing roll, and airborne movement** remain in **Phase 6** (Phase 3 includes the `flight` `GroundState` variant for scenario completeness, and rejects ground movement commands on `flight` aircraft).
- **Configurable tick interval** (e.g., `0.5 s` fractional ticks): Phase 3 hardcodes `1.0 s` (`1 Hz`) via a single tick-duration constant so the polishing phase can expose it as a configurable setting without rewriting kinematics math.
- **Planned future reopening of `design-doc.md §5` (Polishing Phase)**:
  > _Future spec conflict note (`docs/agents/domain.md`):_ In Phase 3, the instructor ground state machine (`aircraft.physical.ground_state`) is **strictly independent** of `aircraft.student` (preserving [design-doc.md §5](./design-doc.md#L113-L122)). During a later polishing phase, the product owner plans to reopen §5 so that instructors are gated from advancing an aircraft's operational state until the student records the matching clearance/status mark on the aircraft label. Do **not** couple them in Phase 3; keep `physical.ground_state` and `student.status` cleanly decoupled so the gate can be layered cleanly later.

---

## 2. Extended Ground Anchor Format (`anchors/<ICAO>.toml`)

Per-airport ground anchors live beside the sector manifest at `anchors/<ICAO>.toml` (outside the `SectorIdentity` hash, so students do not need anchor files). Backward compatibility with the minimal Phase 2 anchor fields is **not** required; files are upgraded in place.

### 2.1 TOML Schema

```toml
[[anchors]]
id = "STAND-101"
lat = 50.334386
lon = 30.887362
speed_class = "standard"
capabilities = ["TAXI"]

[[anchors]]
id = "PB-101"
lat = 50.334890
lon = 30.887362
speed_class = "standard"
capabilities = ["TAXI", "PUSHBACK_FACING_090", "PUSHBACK_FACING_270"]

[[anchors]]
id = "TWY-B1"
lat = 50.333293
lon = 30.901201
speed_class = "main"
capabilities = ["TAXI"]
```

### 2.2 Validation Rules & Conventions

- `id`: non-empty, trimmed, no control characters, unique case-insensitively within the airport.
- `lat`, `lon`: valid finite WGS84 coordinates in degrees.
- `speed_class`: `"standard"` (`15 kt`) or `"main"` (`30 kt`). Defaults to `"standard"` if omitted.
- `capabilities`: non-empty list of capability tokens. Defaults to `["TAXI"]` if omitted.
  - `"TAXI"` — permits taxi movement through/to this anchor.
  - `"PUSHBACK_FACING_XXX"` — permits pushback ending at this anchor facing `XXX` degrees **true north** (matching sector WGS84 projection). `XXX` is a 3-digit integer (`000`–`360`, normalized via `heading % 360` into `0..=359`). Duplicate facing headings on the same anchor are rejected.
  - A single anchor may combine `"TAXI"` with one or more `"PUSHBACK_FACING_XXX"` capabilities.
  - Unknown capability strings are rejected with an actionable airport-specific error.
- **Routing topology**: No explicit connectivity graph / edge list in TOML. Instructors select any ordered sequence of taxi-capable anchors directly by clicking them.

### 2.3 Server Authority

At session creation, the host/client passes the loaded airport's parsed anchor catalog (`Vec<GroundAnchor>`) to the authoritative server (`SessionRecord`). The server validates all anchor IDs, `TAXI` capability, `PUSHBACK_FACING_XXX` capability + heading match, and `speed_class` authoritatively — never trusting client-computed target speeds or unchecked coordinates.

---

## 3. Mandatory Scenario `ground_state` & Decoupled Models

Every aircraft entry in a scenario file (`[aircraft.physical]`) MUST declare `ground_state`:

```toml
[aircraft.physical]
anchor = "STAND-101"
heading_deg = 180.0
movement_mode = "parked"
ground_state = "new"
squawk_mode = "standby"
```

### 3.1 `GroundState` Enumeration

| Wire value | Lifecycle | Meaning |
| --- | --- | --- |
| `new` | Departure | Initial parked departure; awaiting ATC clearance |
| `cleared` | Departure | Clearance received; ready for pushback and/or startup |
| `pushback` | Departure | Pushing back atomically (or pushback finished, awaiting startup approval) |
| `startup` | Departure | Engines started (after pushback or power-out stand); ready for taxi-out |
| `taxi_out` | Departure | Taxiing or holding along taxi-out route |
| `dep_ready` | Departure | Terminal Phase 3 state (ready for departure / Tower handoff) |
| `arrived` | Arrival | Arrived traffic (e.g., vacated runway); ready for taxi-in |
| `taxi_in` | Arrival | Taxiing or holding along taxi-in route |
| `shutdown` | Arrival | Terminal Phase 3 state (parked at stand and shut down) |
| `flight` | Airborne | Airborne aircraft; all ground movement commands are rejected |

### 3.2 Sample Data Updates

- Update `docs/anchors/UKBB.toml` with `speed_class = "main"` on magistral Taxiway B anchors (`HOLD-B-*` / Taxiway B junctions) and `PUSHBACK_FACING_XXX` apron taxilane anchors behind stands (e.g., `PB-100`..`PB-104`).
- Update `docs/scenario-gnd-36-medium.toml` and `docs/scenarios/ukbb-ground-sample.toml` to provide mandatory `ground_state` on every aircraft and include at least one `arrived` aircraft in `ukbb-ground-sample.toml`.

---

## 4. Instructor Ground State Machine

The instructor state machine lives on `PhysicalAircraftState` (authoritative server state) and filters the instructor's aircraft context menu to valid next actions only.

```mermaid
stateDiagram-v2
    [*] --> New
    New --> Cleared : MarkClearanceReceived
    Cleared --> Pushback : StartPushback(with_startup=false)
    Cleared --> Pushback : StartPushback(with_startup=true)
    Cleared --> Startup : ApproveStartup (power-out / GA)
    Pushback --> Pushback : Pushback finishes (with_startup=false -> stationary)
    Pushback --> Startup : Pushback finishes (with_startup=true)
    Pushback --> Startup : ApproveStartup (only once stationary)
    Startup --> TaxiOut : SetGroundRoute + MoveGroundAircraft
    TaxiOut --> TaxiOut : Move / Stop / Live Route Edit
    TaxiOut --> DepReady : MarkDepReady (only when stopped)

    [*] --> Arrived
    Arrived --> TaxiIn : SetGroundRoute + MoveGroundAircraft
    TaxiIn --> TaxiIn : Move / Stop / Live Route Edit
    TaxiIn --> Shutdown : MarkShutdown (only when stopped)

    [*] --> Flight
```

### 4.1 Exact Transition & Guard Rules

1. **`New`**: Only `MarkClearanceReceived` is permitted → transitions to `Cleared`.
2. **`Cleared`**:
   - `StartPushback { anchor_id, facing_deg, with_startup: false }` → validates anchor has `PUSHBACK_FACING_<facing_deg>`, starts atomic pushback (`movement_mode = Pushback`, `pushback_with_startup = false`), state becomes `Pushback`.
   - `StartPushback { anchor_id, facing_deg, with_startup: true }` → same validation, sets `pushback_with_startup = true`, state becomes `Pushback`.
   - `ApproveStartup` → immediately transitions to `Startup` (for power-out / GA stands without pushback).
3. **`Pushback`**:
   - **Atomic execution**: While pushback is actively moving (`active_pushback.is_some()`), `StopGroundAircraft`, `MoveGroundAircraft`, `SetGroundRoute`, and `ApproveStartup` are **rejected**.
   - On arrival at the pushback anchor facing `facing_deg` (`±1°`):
     - `ground_speed_kt = 0`, `active_pushback = None`, `movement_mode = Holding`.
     - If `with_startup == true`: automatically transitions to `Startup`.
     - If `with_startup == false`: stays in `Pushback` (stationary); `ApproveStartup` is now permitted and transitions to `Startup`.
4. **`Startup` / `Arrived`**:
   - `SetGroundRoute { anchor_ids }` stores/replaces the aircraft's ordered ground route (validating every anchor exists and supports `TAXI`).
   - `MoveGroundAircraft` requires a non-empty ground route → transitions `Startup → TaxiOut` (or `Arrived → TaxiIn`) and begins moving (`movement_mode = Taxiing`).
   - Empty `SetGroundRoute { anchor_ids: [] }` clears any draft route.
5. **`TaxiOut` / `TaxiIn`**:
   - `MoveGroundAircraft`: resumes movement along the remaining route (requires a non-empty remaining route; rejected if already moving or no remaining anchors).
   - `StopGroundAircraft`: enters smooth braking deceleration to `0 kt` while **preserving** remaining route anchors (transitions to `movement_mode = Holding` once stopped).
   - `SetGroundRoute { anchor_ids }`: **live route editing** is permitted whether moving or stopped. Replaces the remaining anchor sequence cleanly (if empty while moving, smoothly decelerates to a stop and clears the route).
   - `MarkDepReady` (from `TaxiOut`) / `MarkShutdown` (from `TaxiIn`): permitted **only when stationary** (`ground_speed_kt == 0` and not actively moving); clears any remaining route and transitions to terminal state `DepReady` (`movement_mode = Holding`) or `Shutdown` (`movement_mode = Parked`).
6. **`DepReady` / `Shutdown` / `Flight`**:
   - All Phase 3 ground movement commands are rejected (`CommandRejected`).
7. **Manual ground speed override**:
   - `TrainerCommand::SetSpeed` MUST be rejected (`BadRequest` / `CommandRejected`) whenever `ground_state != GroundState::Flight`.
8. **Role & student-state independence**:
   - Students sending any `TrainerCommand` are rejected (`Forbidden`).
   - No Phase 3 command mutates `aircraft.student`.

---

## 5. Authoritative 1 Hz Simulation Loop & Ground Kinematics

### 5.1 Unified Per-Session Simulation Loop (Ground & Air)

- Replace all legacy per-aircraft `tokio::spawn(execute_path)` tasks with a **single unified per-session simulation task** running on a `1.0 s` (`1 Hz`) `tokio::time::interval` (`SIM_TICK_SECS = 1.0`).
- Each aircraft keeps its own **per-aircraft route/motion state** (`AircraftMotion` with mutually exclusive `Idle`, `Taxi`, `Pushback`, and `FlightPath` variants) inside `SessionRecord`, sharing the same projection, trajectory, and speed/heading engine so ground movement (`Pushback` / `Taxi`) and airborne/path movement (`SetPath` / `LaunchPath` / `TriggerGoAround`, and future Phase 6 `.lnmperf` + SID/STAR profiles) are driven uniformly by one 1 Hz engine.
- Each tick:
  1. Acquire the session lock briefly, inspect `SessionStatus`:
     - `Ended` → exit loop cleanly.
     - `Paused` → do nothing (freezes both ground and airborne traffic identically).
     - `Running` / `WaitingForStudent` → run deterministic `step_session(&mut rec, SIM_TICK_SECS)` across all aircraft and collect `PendingEmit` events only for aircraft whose physical state changed.
  2. Release the session lock **before** awaiting the next tick or broadcasting events.

### 5.2 Leg Speed Rule (`15 kt` vs. `30 kt`)

- Given an aircraft taxiing along a leg from anchor `A` (previous anchor, or the aircraft's current anchor/origin) to next anchor `B`:
  - Target leg speed is **`30 kt`** **if and only if** both `A` and `B` have `speed_class == Main`.
  - Otherwise, target leg speed is **`15 kt`**.
  - When departing from a non-anchor position toward first anchor `B`, `A` is treated as `Standard`, so the initial leg targets `15 kt`.

### 5.3 Bounded Corner-Fillet Geometry & Turn Speed

- For an ordered taxi route `[P0, P1, ..., Pn]` (projected in local airport metres around the airport origin):
  - At each intermediate corner `Pi` (`1 <= i < n`) where the turn angle is non-trivial (`> 8°`), construct a **bounded tangent corner fillet** of radius:
    `R = min(20.0 m, 0.35 * min(len(P_{i-1} -> P_i), len(P_i -> P_{i+1})) * tan(interior_angle / 2))`
  - Sample/follow the tangent arc smoothly around `Pi` instead of driving to the sharp vertex and pivoting in place.
  - While approaching or traversing a tight corner arc (turn angle `> 25°`), reduce target taxi speed to **`10 kt`** (`~5.14 m/s`) so 1-second steps track smoothly around taxiway curves (`~5 m` per tick, `~15°/tick` heading change on a `20 m` radius 90° turn).
  - The client map overlay uses the **same shared bounded corner-fillet math** so the drawn route matches the aircraft's actual trajectory.

### 5.4 Finite Monotonic Acceleration, Deceleration & Stopping

Exact curves remain lightweight baseline kinematics (per `design-doc.md §6`):
- **Taxi acceleration**: `2.5 kt/s` (`~1.29 m/s²`) → reaches `15 kt` in `6` ticks, `30 kt` in `12` ticks.
- **Taxi braking deceleration**: `3.5 kt/s` (`~1.80 m/s²`) → stops from `15 kt` in `~5` ticks (`~33 m`), from `30 kt` in `~9` ticks (`~132 m`).
- **Smooth end-of-route stopping**: Compute remaining path distance to the final anchor and cap target speed to the braking envelope `v_brake = sqrt(2 * a_decel * d_rem)` so the aircraft decelerates smoothly to `0 kt` at the final anchor rather than snapping from `15 kt` to `0`.
- **Instructor `Stop`**: Sets `stop_requested = true`; aircraft decelerates at `3.5 kt/s` along its current path until `ground_speed_kt == 0`, preserving all unvisited route anchors and transitioning to `movement_mode = Holding`. Subsequent `Move` clears `stop_requested` and resumes smoothly.
- **Finite monotonic invariant**: Speed never jumps instantaneously to target speed in a single tick when `|target - current| > rate * dt`.

### 5.5 Atomic Pushback Kinematics

- Target pushback speed: **`4.0 kt`** (`~2.06 m/s`), maximum tow speed cap **`7.5 kt`**, acceleration/deceleration `2.0 kt/s`.
- Aircraft translates smoothly from its starting position to the target pushback anchor while rotating heading smoothly toward `facing_deg` (shortest angular direction, finishing within `±1°` of `facing_deg` upon reaching the anchor).
- On arrival: snaps exact final position to anchor, sets `heading_deg = facing_deg`, `ground_speed_kt = 0`, `movement_mode = Holding`, clears active pushback, and advances `ground_state` to `Startup` if `with_startup == true` (else remains `Pushback`).

### 5.6 Occupied-Anchor Auto-Stop

- An anchor `B` is considered **occupied** if any *other* aircraft `O` in the session satisfies:
  - `O` is stationary (`O.physical.ground_speed_kt <= 0.1` and `O.physical.movement_mode != Airborne`), AND
  - Horizontal distance between `O` and `B` is **`<= 25.0 m`**.
- While an aircraft is taxiing toward its next unvisited anchor `B`, if `B` is occupied:
  - Target stopping point becomes **`35.0 m` short of `B`** along the incoming route path (clamped at `0.0 m` remaining if already within `35 m`).
  - The approaching aircraft smoothly decelerates via the braking envelope to `0 kt`, preserves its route (still containing `B` and subsequent anchors), sets `movement_mode = Holding` with an observable auto-stop state (`auto_stopped_for_occupancy = true`), and **stays stopped until the instructor explicitly issues `Move`** (and `B` is no longer occupied).

---

## 6. GPUI Visuals & Instructor Ground Control UI

### 6.1 Real-Scale Top-Down Aircraft Silhouettes & Movable Labels (Both Roles)

- Replace the Phase 2 square marker with a crisp **top-down aircraft silhouette polygon** (fuselage + swept/straight wings + horizontal stabilizer), rotated clockwise from true north by `heading_deg` and projected in **exact metres** through `SectorCamera`.
- Built-in real-world dimensions table (`length_m`, `wingspan_m`, `is_prop`):
  - `B738` / `B737` / `B38M`: `39.5 m × 35.8 m` (jet)
  - `A320` / `A20N`: `37.6 m × 35.8 m` (jet)
  - `A319`: `33.8 m × 35.8 m` (jet); `A321`: `44.5 m × 35.8 m` (jet)
  - `B77W`: `73.9 m × 64.8 m` (jet); `B744` / `B748`: `70.7 m × 64.4 m` (jet); `A332`/`A333`: `63.7 m × 60.3 m` (jet)
  - `C172`: `8.3 m × 11.0 m` (prop)
  - Wake-turbulence fallback for unlisted ICAO types:
    - `Light (L)`: `10.0 m × 12.0 m` (prop)
    - `Medium (M)`: `38.0 m × 35.8 m` (jet)
    - `Heavy (H)`: `65.0 m × 62.0 m` (jet)
    - `Super (J)`: `72.7 m × 79.8 m` (jet)
- **Zoomed-out directional pentagon breakpoint (both roles)**: When `max(length_m, wingspan_m) * px_per_m < 24.0 px` (the silhouette stops being clearly legible), replace the 20-vertex silhouette with a **non-scalable screen-space directional pentagon** (square body with its forward/nose side replaced by a pointed `^` apex, rotated clockwise by `heading_deg`), sized by wake category: Heavy/Super `10 × 12 px`, Medium `8 × 10 px`, Light `6 × 8 px`. Above `24.0 px`, render the **100% metric-scale** top-down silhouette.
- Silhouette / pentagon fill color matches `LabelControlState` color coding (`Free`: `#e0e4e1`, `Assumed`: `#71daa1`, `Transferred`: `#67cde8`) with a crisp `1 px` dark `#0a0b0b` outline.
- **Upgraded movable aircraft labels with leader lines (both roles)**:
  - Increase label typography and padding for clear legibility (e.g., `13 px` primary line / `12 px` secondary line with generous box padding and `2 px` left `LabelControlState` accent bar).
  - Draw a thin leader line connecting each label box to its aircraft silhouette.
  - Left-dragging a label box repositions its screen-space offset relative to the aircraft (stored locally per client by `AircraftId`, not synced over WebSocket) so either instructor or student can declutter overlapping labels; the leader line tracks dynamically as the aircraft moves or the label is dragged. A left click without drag still triggers selection (for instructors) without starting a map pan.
  - *(Note: the bottom-left `100 m` scale legend in the mockup image is a design annotation only and is not a Phase 3 runtime widget.)*

### 6.2 Instructor-Only Anchors & Route Visualization

- **Student view**: Hides all ground anchors, all draft/active routes, the instructor context menu, and the selected-aircraft Path & Control box. Bottom status hints in student mode omit all instructor anchor/route/action text.
- **Instructor view**:
  - Standard `15 kt` anchors: teal circle (`#79b6b4`).
  - Main `30 kt` anchors: sky-cyan circle (`#5ec6e8`).
  - Pushback-capable anchors (`PUSHBACK_FACING_*`): diamond marker (amber `#ffc15c` when hovered or highlighted during pushback picking).
  - Hover tooltip displays `<ID>` plus headings when pushback-capable (e.g., `PB-101 · 090° / 270°`) or `30 kt` for `main` anchors.
  - Selected aircraft displays a prominent circular selection highlight/halo behind its silhouette and its **bounded corner-fillet route polyline** (`#ffc15c`) starting from the aircraft's current position (`[aircraft_pos, anchor_1, ..., anchor_n]`) with dark circular waypoint badges stroked and numbered in `#ffc15c` (`1..N`).

### 6.3 Instructor Interactions & Selected-Aircraft Path / Control Box

1. **Left-click aircraft** (silhouette or label, distinguishing click from label drag): selects the aircraft and opens/updates a compact **selected-aircraft Path & Control box** (`~280 px` wide, floating overlay on the map so the map canvas remains full-width). Clicking empty map space, pressing `Esc`, or clicking the box's close control deselects and hides the box.
2. **Right-click aircraft** (label or silhouette): selects the aircraft and opens a floating **state-filtered context menu** (clamped inside the map viewport; dismissed on outside click or `Esc`) showing header `<CALLSIGN> · <GROUND_STATE>` and **only valid actions**:
   - `New`: `Clearance Received`
   - `Cleared`: `Pushback…`, `Pushback & Startup…`, `Startup Approved`
   - `Pushback` (moving): *(disabled status row: `Pushback in progress…`)*
   - `Pushback` (stationary): `Startup Approved`
   - `Startup` / `Arrived`: `Select Taxi Route`, `Move` *(if route set)*
   - `TaxiOut` / `TaxiIn`: `Edit Taxi Route`, `Move` *(if stopped with route)* / `Stop` *(if moving)*, `Mark Dep Ready` / `Shutdown` *(if stopped)*
   - `DepReady` / `Shutdown` / `Flight`: *(no ground actions; displays terminal/airborne label)*
3. **Pushback target & heading picking**:
   - Clicking `Pushback…` or `Pushback & Startup…` enters pushback picking mode (dimming non-pushback anchors, highlighting `PUSHBACK_FACING_*` anchors, `Esc` cancels).
   - Clicking a pushback anchor with **1** heading dispatches `StartPushback` immediately.
   - Clicking a pushback anchor with **multiple** headings opens an inline heading picker popover (e.g., `[090°]` `[270°]`, clamped inside viewport, dismissed on outside click/`Esc`) at that anchor to dispatch `StartPushback`.
4. **Compact Selected-Aircraft Path & Control Box** (instructor-only, visible only while an aircraft is selected):
   - Keeps the map full-width by floating cleanly in a map corner (e.g. top-right) instead of reserving a permanent right sidebar. Pre-taxi state transitions (`Clearance Received`, `Pushback…`, `Startup Approved`) remain on the right-click label context menu.
   - Displays callsign, `TYPE/WTC`, color-coded `ground_state` pill badge (e.g., green for `Startup`/`TaxiOut`/`TaxiIn`, amber for `Pushback`, cyan for `Cleared`/`Arrived`, muted for `New`/`DepReady`/`Shutdown`/`Flight`), close control, and live telemetry (`GS`, `HDG`, `Moving`/`Holding`/`Pushing back`/`Auto-stopped: anchor occupied`).
   - Displays the mounted **Route Box** (`TAXI ROUTE (N ANCHORS)` with `[+ Pick]` highlighted in green `#71daa1`/`#29443b` when active, `[Undo]` to remove last anchor, and `[Clear]`, plus the ordered scrollable list of anchors with index `1..N`, anchor ID, computed leg speed `15 kt` or sky-cyan `#5ec6e8` `30 kt`, and the current target leg highlighted with `#29443b` row fill and `#ffc15c` amber dot). In pre-taxi / terminal / airborne states where taxi routes cannot be edited, route actions are disabled with a brief cue (e.g., *"Right-click label for clearance/pushback"*).
   - Displays `[Move]` and `[Stop]` (amber `#ffc15c` border/tint when active) enabled only when valid for current state/motion, plus the terminal action button (`[Mark Dep Ready]` or `[Shutdown]`, disabled with helper text `Stop aircraft to mark ready` / `Stop aircraft to shut down` while moving).
   - Updates the bottom hint bar for instructor mode (`Left-click aircraft to select · Right-click label for actions · Drag labels to reposition · Click anchors to append route · Drag to pan · Scroll to zoom`, plus active picking cues) while hiding instructor hints in student mode.
   - Server `CommandRejected` events display a clear non-blocking error banner in `SectorViewer`.

---

## 7. Acceptance Criteria Summary

- [ ] `anchors/<ICAO>.toml` supports `speed_class` (`standard`/`main`) and `capabilities` (`TAXI`, `PUSHBACK_FACING_XXX`), validated authoritatively by the server at session start; `docs/anchors/UKBB.toml` includes both `main` taxiway and `PUSHBACK_FACING_*` anchors.
- [ ] Scenarios require `ground_state` (including `arrived` and `flight`) and remain cleanly decoupled from `student` state.
- [ ] Instructor state machine enforces every transition rule (`New → Cleared → Pushback/Startup → TaxiOut → DepReady`, `Arrived → TaxiIn → Shutdown`), atomic pushback, and rejects `SetSpeed` on ground aircraft and unauthorized student commands.
- [ ] Unified 1 Hz server tick loop steps finite monotonic accel/decel, `15 kt` vs `30 kt` (`main→main`) leg speeds, bounded corner-fillet turns (`R = min(20 m, 0.35 * leg)`, ~10 kt cornering), atomic pushback ending facing `H ± 1°`, smooth `Stop` preserving route + `Move` resume, live route edits, and occupied-anchor auto-stop (`<= 25 m` occupancy → `~35 m` smooth standoff, waiting for explicit `Move`).
- [ ] GPUI renders exact metric-scale top-down aircraft silhouettes and larger draggable labels with leader lines for both roles, hides anchors/routes/controls from students, and provides instructor selection, state-filtered right-click context menu (on label or silhouette), pushback heading picker, on-map filleted route overlay, and compact selected-aircraft Path & Control overlay box.
