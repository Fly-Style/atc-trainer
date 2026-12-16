# Phase 5 Specification — Tower Operations & Core Airborne Simulation

**Date:** 2026-12-16 (retroactive specification consolidating Phase 5 delivery `#108` and post-Phase 5 cleanup `#140`)  
**Parent Design:** [design-doc.md](design-doc.md) (Stage 2 — Tower)  
**Client Architecture:** [client-architecture.md](client-architecture.md)

---

## 1. Purpose and Scope

This specification records the authoritative domain rules, numeric constants, protocol contracts, and architectural decisions delivered across Phase 5 (Tower operations, runway takeoff/landing, VFR aerodrome traffic patterns, airborne vectoring, built-in performance profiles, and tower situational awareness) and reconciled during the post-Phase 5 refactoring (`#140`).

Phase 5 covers:

1. **Airspace overlays & `TWR` visibility:** Pre-projected airport CTR boundaries, VFR reporting points, published traffic pattern overlays (`ARPT` menu), and unified aerodrome visibility/departure bounds.
2. **Runway operations:** `TORA` takeoff entrypoints, `TDZ` touchdown zones, line-up and takeoff rolls, straight-in approaches, full-stop / touch-and-go / stop-and-go / low-pass landing options, go-arounds, and rejected takeoffs.
3. **VFR aerodrome traffic patterns:** Published per-runway patterns (`[[traffic_patterns]]`) with `TORA`/`TDZ`-derived fallback, automatic `UPWIND` → `CROSSWIND` → `DOWNWIND` → `BASE-TO-FINAL` sequencing, tactical maneuvers (`ExtendUpwind`, `ExtendDownwind`, `OrbitLeft`/`OrbitRight`, `ResumePattern`, `DepartTrafficPattern`), and strict `BASE-TO-FINAL` landing gates.
4. **Airborne vectoring & performance profiles:** Heading, altitude, True Airspeed (`GS = TAS`), and continuous orbit commands for airborne IFR and VFR traffic outside a pattern, backed by built-in `A320`, `B737-800`, and `C172` performance profiles (`crates/atc-shared/src/performance.rs`).
5. **Tower radar aids & session diagnostics:** 1-minute velocity vectors, 10 NM arrival approach gates, and optional `--session-log` structured flight logging.

---

## 2. Altitude Reference Convention

All runtime simulation altitudes and vertical bounds operate in **field-relative height (`0 ft` at the aerodrome surface)** under the no-weather baseline:

- `PhysicalAircraftState.altitude_ft`, `AirborneTargets.altitude_ft`, `ControlledVolume.ceiling_ft`, `DEFAULT_DEPARTURE_CLIMB_FT`, `GO_AROUND_CLIMB_FT`, `TOUCHDOWN_MAX_ALTITUDE_FT`, `UNCLEARED_APPROACH_FLOOR_FT`, and traffic-pattern heights (`DEFAULT_PATTERN_HEIGHT_FT = 1,000 ft`, `UPWIND_TURN_MIN_HEIGHT_FT = 500 ft`, `OVERHEAD_JOIN_HEIGHT_FT = 1,500 ft`) are all measured above the aerodrome baseline (`0 ft` = runway surface).
- `TrafficPatternDefinition.pattern_altitude_ft` in airport anchor TOML files (for example `1500.0` at UKBB, elevation `420 ft`) is preserved as **published chart display metadata** and future MSL input; the active pattern simulator flies `DEFAULT_PATTERN_HEIGHT_FT` (`1,000 ft` field-relative).
- `DEFAULT_TRANSITION_ALTITUDE_FT = 4,000 ft` (`crates/atc-shared/src/session.rs`) controls `Axx` vs `FLxxx` display formatting in labels and lists using the same field-relative altitude scale.
- **Deferred migration:** Converting runtime altitudes to true MSL with per-airport field elevation is deferred to **pre-Phase 7** (before Approach / SID-STAR procedures).

---

## 3. Visibility, Departure Removal & Radar Aids

### 3.1 Controlled Visibility Volumes & Departure Removal (`crates/atc-shared/src/visibility.rs`)

Both student traffic filtering (`crates/atc-client/src/core/visibility.rs`) and server departure removal (`crates/atc-server/src/sim/runway.rs`) share one owner, `ControlledVolume`:

| Constant / Policy | Horizontal Range | Vertical Ceiling | Behavior |
| --- | --- | --- | --- |
| `ControlledVolume::SURFACE` (`DEL` / `GND`) | `5.0 NM` (metadata) | `0.0 ft` (surface-only) | Shows all surface aircraft (`ground_state != GroundState::Flight`) at the session airport; hides airborne `Flight` aircraft on both map and DEP/ARR lists without a horizontal distance cutoff. |
| `ControlledVolume::TOWER` (`TWR`) | `15.0 NM` | `5,000 ft` | Shows surface and airborne aircraft within `15.0 NM` of the aerodrome reference point and `altitude_ft <= 5,000 ft`. |
| **Instructor (`All`)** | Unlimited | Unlimited | Always sees all session aircraft (surface and airborne). |

**Departure removal (`departure_left_controlled_volume`):** A departing aircraft in `GroundState::Flight` with `RunwayClearance::Takeoff` and no active `traffic_pattern` is automatically removed from the session when it exits `ControlledVolume::for_departures(student_position)` — currently `ControlledVolume::TOWER` (`15.0 NM` or `5,000 ft`). This unified the earlier Phase 5 `10 NM` / `4,000 ft` removal threshold with the `TWR` visibility envelope so departures do not disappear inside the student's visible tower airspace.

### 3.2 Tower Radar Map Aids

- **1-minute velocity vector (`crates/atc-client/src/core/map/traffic.rs`):** Airborne aircraft markers render a forward 1-minute speed leader computed as `distance_m = speed_kt * (1_852.0 / 60.0)`.
- **10 NM approach gate (`crates/atc-client/src/core/map/approach_gate.rs`):** Each arrival runway active in the Tower runway-in-use picker renders an extended centerline of `APPROACH_GATE_LENGTH_NM = 10` NM outbound from the runway threshold with 1 NM range ticks.
- **Pre-projected airspace overlays (`crates/atc-client/src/sector/airspace.rs`):** Airport CTR boundaries (`Airport.ctr_zones`) are classified (by ICAO name token or aerodrome containment) and projected into local metres once at sector load time via `AirportProjection`.

---

## 4. Runway Operations & Numeric Constants

Single-owner command eligibility rules live in `crates/atc-shared/src/rules.rs`, and the 1 Hz runway state machine lives in `crates/atc-server/src/sim/runway.rs`.

| Rule / Parameter | Value / Precondition | Owner |
| --- | --- | --- |
| `TORA` takeoff proximity tolerance | `TORA_TOLERANCE_M = 10.0 m` from a runway `TORA` anchor (or holding on runway after `StopAndGo`) | `crates/atc-shared/src/runway.rs` |
| Departure climb target | Flight plan `cruise_altitude_ft` when `> 0`, else `DEFAULT_DEPARTURE_CLIMB_FT = 5,000.0 ft` | `crates/atc-server/src/sim/runway.rs`, `commands/runway.rs` |
| Approach glidepath | `GLIDEPATH_DEG = 3.0°` (established when cross-track `<= 150.0 m` and heading error `<= 15.0°`; `MIN_FINAL_FIX_M = 1 NM`) | `crates/atc-server/src/sim/runway.rs` |
| Touchdown altitude threshold | `TOUCHDOWN_MAX_ALTITUDE_FT = 100.0 ft` at `TDZ`; crossing `TDZ` above `100 ft` triggers an automatic go-around | `crates/atc-server/src/sim/runway.rs` |
| Go-around climb target | `GO_AROUND_CLIMB_FT = 1,000.0 ft` above current altitude on runway course (or restart `UPWIND` in an active pattern) | `crates/atc-server/src/sim/runway.rs`, `commands/runway.rs` |
| Uncleared approach / pattern floor | `UNCLEARED_APPROACH_FLOOR_FT = 200.0 ft` (`LOW_PASS_MIN_ALTITUDE_FT = 100.0 ft`) | `crates/atc-server/src/sim/pattern.rs` |

### 4.1 Unified Strict Eligibility Rules (`crates/atc-shared/src/rules.rs`)

Client menus/control panels and the authoritative server enforce the exact same typed `Refusal` predicates:

- **Takeoff (`rules::takeoff`):** Requires a stationary aircraft (`ground_speed_kt == 0`, `MovementMode::{Holding, Parked}`) in `GroundState::{TaxiOut, DepReady}` either within `10 m` of a `TORA` anchor or holding after `LandingOption::StopAndGo`.
- **Landing (`rules::land`):** Requires `GroundState::Flight` and a `TDZ` anchor named `RWY-<designator>-TDZ`. If the aircraft is inside a traffic pattern, landing clearance is only accepted on `PatternLeg::BaseToFinal` for the active pattern runway (`Refusal::PatternLandingRequiresBaseToFinal` / `Refusal::PatternLandingRunwayMismatch`).
- **Go-Around (`rules::go_around`):** Requires `GroundState::Flight` with either an active `RunwayClearance::Landing` or an aircraft on `BASE-TO-FINAL` in a traffic pattern (`Refusal::GoAroundRequiresApproachOrBaseToFinal`).
- **Rejected Takeoff (`rules::reject_takeoff`):** Requires `GroundState::DepReady` during `MovementMode::Lineup` or `MovementMode::TakeoffRoll` (`Refusal::RejectTakeoffRequiresTakeoffRoll`). Execution clears `runway_clearance` and transitions into a runway deceleration `Rollout` (braking at `rollout_decel_kt_per_sec`) that comes to a stop in `GroundState::TaxiOut`.

---

## 5. VFR Traffic Patterns

Shared pattern geometry and types live in `crates/atc-shared/src/pattern.rs`; the 1 Hz simulation state machine lives in `crates/atc-server/src/sim/pattern.rs`.

- **Eligibility:** Restricted to light VFR aircraft (`AircraftState::can_fly_traffic_pattern()`, i.e. `FlightRuleType::Vfr` and `WakeTurbulenceCategory::Light` / `C172` profile).
- **Default geometry:** `DEFAULT_PATTERN_HEIGHT_FT = 1,000 ft`, `UPWIND_TURN_MIN_HEIGHT_FT = 500 ft`, `OVERHEAD_JOIN_HEIGHT_FT = 1,500 ft`, `DEFAULT_DOWNWIND_OFFSET_NM = 1.2 NM`, `DEFAULT_UPWIND_EXTENSION_NM = 0.7 NM`, `DEFAULT_BASE_EXTENSION_NM = 1.2 NM`. Published `[[traffic_patterns]]` in `anchors/<ICAO>.toml` override direction and leg offsets per runway; unpublished runways fall back to a left-hand circuit derived from `TORA`/`TDZ` anchors.
- **Crosswind turn rule (`#139`):** While on `UPWIND` in `PatternManeuver::Normal`, the aircraft turns onto `CROSSWIND` once `altitude_ft >= 500 ft` (`UPWIND_TURN_MIN_HEIGHT_FT`) **and** along-track distance reaches `departure_end_along_m.max(upwind_turn_along_m - circuit_turn_r)` (turning smoothly near the charted upwind corner rather than immediately at the far threshold).
- **Dead-side `BASE-TO-FINAL` join guard (`rules::join_pattern`):** Direct joins onto `PatternLeg::BaseToFinal` are rejected when the aircraft is on the dead side of the pattern (`Refusal::BaseToFinalDeadSide`).
- **Tactical maneuvers (`rules::extend_pattern`, `rules::orbit_in_pattern`, `rules::resume_pattern`, `rules::depart_pattern`):**
  - `ExtendUpwind` and `ExtendDownwind` are accepted only when established on the matching leg in `PatternManeuver::Normal` (not while joining via VFR point, overhead joining, or already orbiting/extending).
  - `OrbitPattern` executes continuous 360° left/right orbits on any leg until `ResumePattern` restores the paused leg.
  - `ResumePattern` transitions `ExtendedUpwind → CROSSWIND`, `ExtendedDownwind → BASE-TO-FINAL`, or resumes the active leg from an orbit.
  - `DepartTrafficPattern` exits the circuit onto a commanded heading or direct to a named sector VFR reporting point.
- **Landing clearance & looping:** An uncleared pattern aircraft descending on `BASE-TO-FINAL` holds at or above `200 ft` (`UNCLEARED_APPROACH_FLOOR_FT`) and initiates an automatic go-around back into `UPWIND` at `TDZ`. `TouchAndGo` (3-tick touchdown deceleration roll to `>= 0.65 * V_R` then re-acceleration), `LowPass` (`>= 100 ft`), and `GoAround` stay in the pattern; `FullStop` exits to ground rollout and `StopAndGo` stops on the runway in `DepReady`.

---

## 6. Airborne Vectoring, Performance Profiles & Protocol Decisions

### 6.1 VFR + IFR Airborne Vectoring (`rules::vector`)

Superseding the initial IFR-only note (`#123` → `#139`), `AssignHeading`, `AssignAltitude`, `AssignSpeed`, and continuous `OrbitPattern` apply to **any airborne aircraft (`GroundState::Flight`, `MovementMode::Airborne`) outside a VFR traffic pattern — both IFR and VFR**.

- `AssignHeading`: accepts `0..=360` (normalizing `0 → 360`) with `TurnDirection::{Shortest, Left, Right}`.
- `AssignAltitude`: accepts `0..=performance.max_altitude_i32()` (field-relative feet) and updates active `Approach`, `AirborneMotion`, or `DirectToPoint` in place without cancelling lateral navigation.
- `AssignSpeed`: accepts `Some(tas_kt)` within `[min_operating_kt, max_operating_kt]` or `None` to resume normal phase speed, updating active lateral motion in place.

### 6.2 Built-In Performance Profiles (`crates/atc-shared/src/performance.rs`)

Phase 5 ships three built-in `AircraftPerformance` profiles (`GS = TAS` under no-weather baseline):

| Profile | `V_R` / Climb / Circuit / Cruise / App / Final (kt TAS) | Envelope (kt) | Climb / Descent (fpm) | Max Alt (ft) |
| --- | --- | --- | --- | --- |
| `A320` (`M`) | 140 / 175 / 180 / 450 / 160 / 135 | 125–470 | 2,200 / 1,800 | 39,000 |
| `B737-800` (`M`) | 145 / 180 / 185 / 455 / 165 / 142 | 130–475 | 2,400 / 1,900 | 41,000 |
| `C172` (`L`) | 55 / 74 / 85 / 110 / 75 / 65 | 55–130 | 700 / 700 | 14,000 |

Unlisted ICAO types fall back by `WakeTurbulenceCategory` (`Light → C172`, `Medium/Heavy/Super → A320` until Phase 6 `.lnmperf` loading).

### 6.3 Retained vs. Removed Legacy `TrainerCommand` Variants

- **Retained:** `TrainerCommand::SetPath` and `TrainerCommand::LaunchPath` remain in `atc-shared` for scripted flight-path integration tests and future path tooling.
- **Removed:** Legacy `TrainerCommand::SetSpeed` and `TrainerCommand::HandoffAircraft` were removed during `#140` in favor of `AssignSpeed` and the Phase 4 transfer workflow (`InitiateInboundTransfer`, `CancelInboundTransfer`, `AcceptOutboundTransfer`, `RejectOutboundTransfer`).

---

## 7. Structured Session Logging (`--session-log`)

Added in `#137` (`crates/atc-client/src/bin/main.rs`, `crates/atc-server/src/logging.rs`):

- `atc-client` accepts `--session-log` (writing to `logs/`) or `--session-log=<dir>` (at most once; empty path or duplicate flag fails startup cleanly).
- When enabled on a hosted session, `SessionLog` opens an append-only per-session log file (`<timestamp>-<session_id>.log`) and writes human-readable command, transfer, and simulation-event lines over a bounded `SyncSender` to a dedicated background thread (`atc-session-log`) with `BufWriter`, ensuring Tokio worker threads never block on disk I/O.
