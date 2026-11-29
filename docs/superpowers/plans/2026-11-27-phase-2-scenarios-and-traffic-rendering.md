# Phase 2: Scenarios & Traffic Rendering Implementation Plan

> **For agentic workers:** Follow strict TDD (write failing test first, verify it fails, implement the minimal change to pass, re-run tests, commit). Steps use checkbox (`- [ ]`) syntax for tracking. Follow `AGENTS.md`, `karpathy-guidelines`, `rust-best-practices`, and `rust-async-patterns`.

**GitHub Tracking:** Epic [#13](https://github.com/Fly-Style/atc-trainer/issues/13) → Stories [#14](https://github.com/Fly-Style/atc-trainer/issues/14) ([#17](https://github.com/Fly-Style/atc-trainer/issues/17), [#19](https://github.com/Fly-Style/atc-trainer/issues/19)), [#15](https://github.com/Fly-Style/atc-trainer/issues/15) ([#18](https://github.com/Fly-Style/atc-trainer/issues/18), [#20](https://github.com/Fly-Style/atc-trainer/issues/20)), [#16](https://github.com/Fly-Style/atc-trainer/issues/16) ([#21](https://github.com/Fly-Style/atc-trainer/issues/21), [#22](https://github.com/Fly-Style/atc-trainer/issues/22), [#23](https://github.com/Fly-Style/atc-trainer/issues/23)).

**Goal:** Implement Phase 2 ("Scenarios & traffic rendering") from [design-doc.md](../specs/design-doc.md): a per-exercise TOML scenario format referencing a FIR sector and airport with decoupled initial physical vs. student state, host-to-client canonical session/traffic synchronization over WebSocket (without requiring local scenario files on guests), and compact Aurora-style aircraft marker and 2-line label rendering in GPUI.

**Architecture:**
- **`atc-shared`** replaces the legacy v1 `AircraftCategory` / shared `AircraftStatus` schema with decoupled domain types: `FlightPlan`, `PhysicalAircraftState` (WGS84 `lat_deg`/`lon_deg` + `heading_deg`, altitude, speed, movement mode, transponder), and `StudentAircraftState` (`LabelControlState`: `free`/`assumed`/`transferred`, single `StudentStatus`, optional clearance annotations). `ScenarioFile::resolve` is a pure, storage-agnostic resolver parameterized by a stand-lookup closure so both `atc-client` (with Aurora `.gts` lookup) and `atc-server` (standalone explicit `lat`/`lon` fixtures) share one validation pipeline.
- **`atc-client/src/aurora.rs`** retains each airport's WGS84 projection origin and raw `.gts` stand coordinates, providing `Airport::project_geo(lat, lon)` (identical math to linework/fills), `Airport::resolve_stand(name)` (unique match or explicit `NotFound`/`Ambiguous` error), and `Sector::resolve_scenario(&ScenarioFile)` (validating FIR sector name + target airport ICAO).
- **`atc-server`** binds `airport_icao: Option<String>` and resolved initial `aircraft: Vec<AircraftState>` into `SessionRecord` / `SessionState` / `JoinStudentResponse`, and enforces Section 5 state independence in `commands.rs` (trainers cannot send `StudentCommand`; trainer commands never overwrite `student` state; student commands never mutate `physical` state).
- **`atc-client`** adds scenario loading in `SectorViewer` (with empty-session hosting still supported), connects both host and joined student to `/api/v1/ws` via `core::ws::open` + `CachedSession`, auto-selects the session's required airport (reporting an error instead of falling back if missing), and paints simple square markers + collision-avoided compact 2-line labels color-coded by `LabelControlState`.

**Tech Stack:** Rust (`rust-toolchain.toml`), GPUI `0.2.2`, Axum + Tokio + `tokio-tungstenite`, `serde` / `toml` / `thiserror`. Zero new crate dependencies required.

---

## Agreed Design Decisions (Confirmed Before Planning)

1. **Initial aircraft locations (Phase 2, pre-anchors):** Support **both** explicit WGS84 `lat`/`lon` and unique Aurora `.gts` `stand` lookup, always with `heading_deg`.
   - `(Some(lat), Some(lon), optional_stand)` -> use `(lat, lon)` directly and retain `optional_stand` as `stand_label` metadata (handles UKBB aprons with duplicate `.gts` stand names such as `"1"` or `"10"`).
   - `(None, None, Some(stand))` -> resolve unique stand in the target airport's `.gts` stands; reject with an explicit error if missing or ambiguous (`count > 1`).
   - Partial `(Some(lat), None)` or `(None, Some(lon))`, or neither coordinates nor stand -> reject at load time.
2. **Sector & airport reference:** Scenarios declare `sector = "<FIR name>"` (e.g., `"UKBU"`, matched case-insensitively against the loaded `.isc` stem / `SectorIdentity.name`) and `airport = "<ICAO>"` (e.g., `"UKBB"`, matched via `aurora::matches_icao`). Validated against the instructor's already-loaded `.isc`.
3. **Legacy v1 replacement & empty hosting:** Replace legacy v1 `ScenarioFile` / `AircraftState` cleanly in-place (decoupling physical vs. student state immediately per [design-doc.md §5 & §12](../specs/design-doc.md)). Hosting remains allowed either **with a loaded scenario** or **as an empty session**.
4. **Canvas rendering scope:** Simple dot/square marker at projected `(lat_deg, lon_deg)` + compact 2-line label:
   - Line 1: `CALLSIGN TYPE/WTC` (e.g., `AUI101 B738/M`)
   - Line 2: Compact flight-plan summary + student status (e.g., `EGLL 36R · CLR`, `UKLL · PUSH`, or `EGLL`)
   - Color-coded by `LabelControlState` (`free`, `assumed`, `transferred`).
   - Click-to-inspect flight plan strip, interactive mark editing, right-click menus, and departure/arrival lists remain scoped to Phase 4.

## Explicit Non-Goals (Deferred to Later Phases)

- Per-airport extended sector ground anchors (`TAXI`, `PUSHBACK_FACING_XXX`), route clicking, and `move`/`stop` ground physics (**Phase 3**).
- Interactive student mark editing, right-click label-control menu, departure/arrival lists, and artificial-neighbor transfers (**Phase 4**).
- Co-instructor join strings, slot takeover on disconnect, and direct-IP hardening (**Phase 5**).
- `.lnmperf` performance profiles and airborne simulation (**Phase 6**).

---

## File Map

| File | Action | Responsibility |
| --- | --- | --- |
| `crates/atc-shared/src/aircraft.rs` | Modify | Replace `AircraftCategory`/`AircraftStatus` with `WakeTurbulenceCategory`, `LabelControlState`, `StudentStatus`, `FlightPlan`, `PhysicalAircraftState`, `StudentAircraftState`, WGS84 `PathPoint`, and decoupled `AircraftState`. |
| `crates/atc-shared/src/scenario.rs` | Modify | Define Phase 2 `ScenarioFile`, `ScenarioAircraft`, `ScenarioPhysicalState`, `ScenarioStudentState`, `ResolvedScenario`, `StandLookupError`, `ScenarioValidationError`, and `ScenarioFile::resolve`. |
| `crates/atc-shared/src/session.rs` | Modify | Add `airport_icao: Option<String>` to `SessionState`. |
| `crates/atc-shared/src/protocol.rs` | Modify | Add `airport_icao` to `CreateSessionRequest` and `JoinStudentResponse`; add optional scenario seed fields to `CreateSessionRequest`; update `TrainerCommand` and `StudentAircraftChanges` to decoupled types. |
| `docs/scenario-gnd-36-medium.toml` | Modify | Migrate test-fixture scenario to the new Phase 2 TOML schema (explicit `lat`/`lon` for standalone server tests). |
| `docs/scenarios/ukbb-ground-sample.toml` | Create | Concrete UKBB ground scenario referencing `sector = "UKBU"`, `airport = "UKBB"`, exercising unique `.gts` stands (`100`, `102`, `104`), explicit `lat`/`lon` for duplicate stand `"1"`, all 3 `LabelControlState`s, and independent `StudentStatus`es. |
| `crates/atc-client/src/aurora.rs` | Modify | Store airport projection origin + raw `.gts` `Stand` coordinates; expose `Airport::project_geo`, `Airport::resolve_stand`, `Sector::find_airport`, `Sector::resolve_scenario`, and `matches_icao`. |
| `crates/atc-server/src/scenario.rs` | Modify | Replace `builtin_sector()` lookup with `resolve_standalone_scenario` delegating to `ScenarioFile::resolve`. |
| `crates/atc-server/src/sessions.rs` | Modify | Store `airport_icao: Option<String>` on `SessionRecord`; add `SessionRegistry::create_with_scenario` for pre-resolved in-app scenarios. |
| `crates/atc-server/src/http.rs` | Modify | Populate `airport_icao` in `JoinStudentResponse`; wire optional scenario fields in `create_session`. |
| `crates/atc-server/src/commands.rs` | Modify | Enforce Section 5 role/state independence: reject `Trainer` sending `StudentCommand`; ensure trainer commands never mutate `aircraft.student` and student commands never mutate `aircraft.physical`. |
| `crates/atc-test-support/src/client.rs` | Modify | Add helper to create sessions with initial scenario aircraft and `airport_icao`. |
| `crates/atc-server/tests/{phase1_handshake,phase2_sync,session_sector,student_admission}.rs` | Modify | Update existing assertions for `airport_icao` / decoupled types; add Phase 2 sync & zero-uncommanded-movement tests. |
| `crates/atc-client/src/core/{state,command}.rs` & `tests/core_state.rs` | Modify | Update client core types & tests to decoupled `AircraftState`; add `ws_base_from_http` helper. |
| `crates/atc-client/src/host.rs` | Modify | Accept `Option<ResolvedScenario>` in `prepare`/`spawn`; expose `session_id` and `trainer_token` in `HostInfo`; add scenario-hosted integration tests. |
| `crates/atc-client/src/bin/main.rs` | Modify | Support optional `--scenario <path>` CLI flag alongside the optional `.isc` path. |
| `crates/atc-client/src/sector_viewer/student.rs` | Modify | Add `connect_ws` helper wrapping `core::ws::open` with timeout and user-facing errors. |
| `crates/atc-client/src/sector_viewer/traffic.rs` | Create | Pure, testable traffic projection, airport filtering, 2-line label formatting, and label-control color mapping. |
| `crates/atc-client/src/sector_viewer.rs` | Modify | Add "Load Scenario…" workflow, live WS state sync for both host and student, auto-selection of required airport (with missing-airport error), and aircraft marker + 2-line label painting. |

---

## Task 1: Replace legacy v1 aircraft, scenario, session, and protocol types in `atc-shared`

**Files:**
- Modify: `crates/atc-shared/src/aircraft.rs`
- Modify: `crates/atc-shared/src/scenario.rs`
- Modify: `crates/atc-shared/src/session.rs`
- Modify: `crates/atc-shared/src/protocol.rs`
- Modify: `docs/scenario-gnd-36-medium.toml`
- Create: `docs/scenarios/ukbb-ground-sample.toml`

- [ ] **Step 1: Replace `crates/atc-shared/src/aircraft.rs` with decoupled domain types**

Define `WakeTurbulenceCategory`, `LabelControlState`, `StudentStatus`, `FlightPlan`, `PhysicalAircraftState`, `StudentAircraftState`, WGS84 `PathPoint`, and the decoupled `AircraftState`:

```rust
use crate::ids::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WakeTurbulenceCategory {
    #[serde(rename = "L", alias = "light", alias = "l")]
    Light,
    #[serde(rename = "M", alias = "medium", alias = "m")]
    Medium,
    #[serde(rename = "H", alias = "heavy", alias = "h")]
    Heavy,
    #[serde(rename = "J", alias = "super", alias = "j")]
    Super,
}

impl WakeTurbulenceCategory {
    pub fn as_code(self) -> &'static str {
        match self {
            Self::Light => "L",
            Self::Medium => "M",
            Self::Heavy => "H",
            Self::Super => "J",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlightRuleType {
    Vfr,
    Ifr,
}

/// Student-managed label control state (independent of physical movement).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelControlState {
    #[default]
    Free,
    Assumed,
    Transferred,
}

/// Student's single current informational status mark (independent of physical movement).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudentStatus {
    #[default]
    None,
    Cleared,
    Pushback,
    Startup,
    TaxiOut,
    TaxiIn,
    Lineup,
    Takeoff,
}

impl StudentStatus {
    pub fn short_label(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Cleared => Some("CLR"),
            Self::Pushback => Some("PUSH"),
            Self::Startup => Some("STUP"),
            Self::TaxiOut => Some("TXO"),
            Self::TaxiIn => Some("TXI"),
            Self::Lineup => Some("LNUP"),
            Self::Takeoff => Some("TKOF"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovementMode {
    #[default]
    Parked,
    Pushback,
    Taxiing,
    Holding,
    Lineup,
    TakeoffRoll,
    Airborne,
    LandingRoll,
    Vacating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SquawkMode {
    Off,
    #[default]
    Standby,
    Charlie,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AircraftOrigin {
    Scenario,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlightPlan {
    pub flight_rules: FlightRuleType,
    pub departure_airfield: String,
    pub destination_airfield: String,
    #[serde(default)]
    pub alternate_airfield: Option<String>,
    #[serde(default)]
    pub cruise_altitude_ft: Option<i32>,
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub remarks: String,
}

/// Authoritative physical/simulator state owned by the server and instructor controls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhysicalAircraftState {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub heading_deg: f32,
    pub altitude_ft: f32,
    pub ground_speed_kt: f32,
    #[serde(default)]
    pub air_speed_kt: Option<f32>,
    pub movement_mode: MovementMode,
    pub squawk_mode: SquawkMode,
    #[serde(default)]
    pub squawk_code: Option<String>,
    #[serde(default)]
    pub stand_label: Option<String>,
}

/// Student-maintained informational marks and label control state (read-only to instructors).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StudentAircraftState {
    #[serde(default)]
    pub label_control: LabelControlState,
    #[serde(default)]
    pub status: StudentStatus,
    #[serde(default)]
    pub assigned_runway: Option<String>,
    #[serde(default)]
    pub assigned_sid: Option<String>,
    #[serde(default)]
    pub assigned_squawk: Option<String>,
    #[serde(default)]
    pub assigned_altitude_ft: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PathPoint {
    pub seq: u32,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub target_speed_kt: f32,
    pub target_altitude: TargetAltitude,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TargetAltitude {
    Gnd,
    MslFt { value_ft: i32 },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FlightPath {
    pub points: Vec<PathPoint>,
    pub launched: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AircraftState {
    pub aircraft_id: AircraftId,
    pub origin: AircraftOrigin,
    pub callsign: String,
    pub aircraft_type: String,
    pub wake_turbulence: WakeTurbulenceCategory,
    pub flight_plan: FlightPlan,
    pub physical: PhysicalAircraftState,
    pub student: StudentAircraftState,
    #[serde(default)]
    pub draft_path: Option<FlightPath>,
    #[serde(default)]
    pub active_path: Option<FlightPath>,
    #[serde(default)]
    pub path_run_id: u64,
    pub revision: u64,
}
```

- [ ] **Step 2: Write unit tests and implementation in `crates/atc-shared/src/scenario.rs`**

Define the Phase 2 TOML schema and pure `ScenarioFile::resolve` validator:

```rust
use crate::aircraft::{
    AircraftOrigin, AircraftState, FlightPlan, LabelControlState, MovementMode,
    PhysicalAircraftState, SquawkMode, StudentAircraftState, StudentStatus, WakeTurbulenceCategory,
};
use crate::ids::AircraftId;
use crate::role::StudentPositionType;
use crate::validation::is_valid_squawk;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioFile {
    pub scenario_id: String,
    pub name: String,
    /// FIR sector manifest name (e.g., "UKBU"), matched case-insensitively.
    pub sector: String,
    /// Required target airport ICAO (e.g., "UKBB").
    pub airport: String,
    pub student_position_type: StudentPositionType,
    #[serde(default)]
    pub initial_active_runway: String,
    #[serde(default)]
    pub metar: String,
    #[serde(default)]
    pub aircraft: Vec<ScenarioAircraft>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioAircraft {
    pub aircraft_id: String,
    pub callsign: String,
    pub aircraft_type: String,
    pub wake_turbulence: WakeTurbulenceCategory,
    pub flight_plan: FlightPlan,
    pub physical: ScenarioPhysicalState,
    #[serde(default)]
    pub student: ScenarioStudentState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioPhysicalState {
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub stand: Option<String>,
    pub heading_deg: f32,
    #[serde(default)]
    pub altitude_ft: f32,
    #[serde(default)]
    pub ground_speed_kt: f32,
    #[serde(default)]
    pub air_speed_kt: Option<f32>,
    #[serde(default)]
    pub movement_mode: MovementMode,
    #[serde(default)]
    pub squawk_mode: SquawkMode,
    #[serde(default)]
    pub squawk_code: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScenarioStudentState {
    #[serde(default)]
    pub label_control: LabelControlState,
    #[serde(default)]
    pub status: StudentStatus,
    #[serde(default)]
    pub assigned_runway: Option<String>,
    #[serde(default)]
    pub assigned_sid: Option<String>,
    #[serde(default)]
    pub assigned_squawk: Option<String>,
    #[serde(default)]
    pub assigned_altitude_ft: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedScenario {
    pub scenario_id: String,
    pub name: String,
    pub sector: String,
    pub airport_icao: String,
    pub student_position_type: StudentPositionType,
    pub initial_active_runway: String,
    pub metar: String,
    pub aircraft: Vec<AircraftState>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StandLookupError {
    #[error("stand {stand:?} was not found")]
    NotFound { stand: String },
    #[error("stand {stand:?} is ambiguous ({count} matches); specify explicit lat/lon")]
    Ambiguous { stand: String, count: usize },
    #[error("stand {stand:?} cannot be resolved without local sector stand data; specify explicit lat/lon")]
    Unavailable { stand: String },
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ScenarioValidationError {
    #[error("scenario sector must not be empty")]
    EmptySector,
    #[error("scenario airport must not be empty")]
    EmptyAirport,
    #[error("duplicate aircraft_id {0:?}")]
    DuplicateAircraftId(String),
    #[error("aircraft {aircraft_id:?} has empty {field}")]
    EmptyField { aircraft_id: String, field: &'static str },
    #[error("aircraft {aircraft_id:?} must specify both lat and lon or a stand name")]
    MissingLocation { aircraft_id: String },
    #[error("aircraft {aircraft_id:?} specifies only one of lat/lon; provide both")]
    PartialCoordinates { aircraft_id: String },
    #[error("aircraft {aircraft_id:?} has invalid coordinates ({lat}, {lon})")]
    InvalidCoordinates { aircraft_id: String, lat: f64, lon: f64 },
    #[error("aircraft {aircraft_id:?} has invalid heading_deg {heading_deg}")]
    InvalidHeading { aircraft_id: String, heading_deg: f32 },
    #[error("aircraft {aircraft_id:?} has invalid {field} squawk {value:?}")]
    InvalidSquawk {
        aircraft_id: String,
        field: &'static str,
        value: String,
    },
    #[error("aircraft {aircraft_id:?}: {source}")]
    StandLookup {
        aircraft_id: String,
        #[source]
        source: StandLookupError,
    },
}
```

Implement `ScenarioFile::resolve<F>(&self, resolve_stand: F) -> Result<ResolvedScenario, ScenarioValidationError>`:
- Trim and validate non-empty `sector` and `airport` (uppercase `airport_icao`).
- Reject duplicate `aircraft_id`, empty `aircraft_id` / `callsign` / `aircraft_type`.
- Validate `heading_deg.is_finite() && (0.0..=360.0).contains(&heading_deg)` (normalize `360.0` to `0.0` via `heading_deg.rem_euclid(360.0)`).
- Validate optional `physical.squawk_code` and `student.assigned_squawk` via `is_valid_squawk`.
- Location resolution:
  - `(Some(lat), Some(lon))` -> validate `lat.is_finite() && (-90.0..=90.0).contains(&lat)` and `lon.is_finite() && (-180.0..=180.0).contains(&lon)`. Keep `physical.stand.clone()` as `stand_label`.
  - `(None, None)` -> require non-empty `physical.stand`, call `resolve_stand(stand)` to obtain `(lat_deg, lon_deg)`, keep `stand_label = Some(stand.to_owned())`.
  - `(Some(_), None)` | `(None, Some(_))` -> `Err(PartialCoordinates)`.
- Copy `student` fields directly into `StudentAircraftState` with ZERO derivation from `physical.movement_mode` (and vice versa).

Write unit tests in `crates/atc-shared/src/scenario.rs`:
- `parses_and_resolves_explicit_coordinates_and_unique_stand`
- `preserves_independent_physical_and_student_states` (e.g., `movement_mode: Parked` with `student.status: TaxiOut` and `label_control: Assumed`)
- `rejects_ambiguous_or_missing_stand_lookup`
- `rejects_missing_or_partial_location`
- `rejects_invalid_coordinates_heading_duplicate_id_and_squawk`
- `parses_example_scenario` (validates `docs/scenario-gnd-36-medium.toml`)
- `parses_ukbb_sample_scenario` (validates `docs/scenarios/ukbb-ground-sample.toml` with mock resolver for stands `100`, `102`, `104`)

- [ ] **Step 3: Update `crates/atc-shared/src/session.rs` and `crates/atc-shared/src/protocol.rs`**

In `crates/atc-shared/src/session.rs`:
- Add `#[serde(default)] pub airport_icao: Option<String>` to `SessionState`.

In `crates/atc-shared/src/protocol.rs`:
- Add to `CreateSessionRequest`:
  ```rust
  #[derive(Debug, Clone, Serialize, Deserialize)]
  pub struct CreateSessionRequest {
      pub name: String,
      #[serde(default)]
      pub sector_id: Option<SectorId>,
      #[serde(default)]
      pub sector_name: Option<String>,
      #[serde(default)]
      pub airport_icao: Option<String>,
      #[serde(default)]
      pub active_runway: Option<String>,
      #[serde(default)]
      pub metar: Option<String>,
      #[serde(default)]
      pub initial_aircraft: Vec<AircraftState>,
  }
  ```
- Add `#[serde(default)] pub airport_icao: Option<String>` to `JoinStudentResponse`.
- Update `TrainerCommand::SpawnAircraft`:
  ```rust
  SpawnAircraft {
      callsign: String,
      aircraft_type: String,
      wake_turbulence: WakeTurbulenceCategory,
      flight_plan: FlightPlan,
      lat_deg: f64,
      lon_deg: f64,
      heading_deg: f32,
      movement_mode: MovementMode,
      squawk_mode: SquawkMode,
      initial_path: Option<FlightPath>,
  },
  ```
- Update `StudentAircraftChanges`:
  ```rust
  #[derive(Debug, Clone, Serialize, Deserialize, Default)]
  pub struct StudentAircraftChanges {
      #[serde(default)]
      pub status: Option<StudentStatus>,
      #[serde(default)]
      pub label_control: Option<LabelControlState>,
      #[serde(default)]
      pub assigned_runway: Option<Option<String>>,
      #[serde(default)]
      pub assigned_sid: Option<Option<String>>,
      #[serde(default)]
      pub assigned_squawk: Option<Option<String>>,
      #[serde(default)]
      pub assigned_altitude_ft: Option<Option<i32>>,
  }
  ```

- [ ] **Step 4: Update `docs/scenario-gnd-36-medium.toml` and create `docs/scenarios/ukbb-ground-sample.toml`**

Update `docs/scenario-gnd-36-medium.toml` to the new Phase 2 TOML schema with explicit `lat`/`lon` + `heading_deg`, separate `[aircraft.flight_plan]`, `[aircraft.physical]`, and `[aircraft.student]` tables, keeping `YL-VFR` and `BTI201` callsigns and `initial_active_runway = "36"`.

Create `docs/scenarios/ukbb-ground-sample.toml`:
```toml
scenario_id = "ukbb_gnd_sample"
name = "UKBB Ground Sample"
sector = "UKBU"
airport = "UKBB"
student_position_type = "gnd"
initial_active_runway = "36R"
metar = "UKBB 171200Z 02008KT 9999 FEW030 SCT060 18/11 Q1018"

[[aircraft]]
aircraft_id = "ac_001"
callsign = "AUI101"
aircraft_type = "B738"
wake_turbulence = "M"

[aircraft.flight_plan]
flight_rules = "ifr"
departure_airfield = "UKBB"
destination_airfield = "EGLL"
cruise_altitude_ft = 36000
route = "KEDUB L984 SUI"

[aircraft.physical]
stand = "100"
heading_deg = 180.0
movement_mode = "parked"
squawk_mode = "standby"

[aircraft.student]
label_control = "assumed"
status = "cleared"
assigned_runway = "36R"
assigned_sid = "KEDUB1D"
assigned_altitude_ft = 5000

[[aircraft]]
aircraft_id = "ac_002"
callsign = "DLH432"
aircraft_type = "A320"
wake_turbulence = "M"

[aircraft.flight_plan]
flight_rules = "ifr"
departure_airfield = "UKBB"
destination_airfield = "EDDF"
cruise_altitude_ft = 34000
route = "SLV L984 PADKA"

[aircraft.physical]
stand = "102"
heading_deg = 180.0
movement_mode = "parked"
squawk_mode = "standby"

[aircraft.student]
label_control = "free"
status = "none"

[[aircraft]]
aircraft_id = "ac_003"
callsign = "WZZ915"
aircraft_type = "A320"
wake_turbulence = "M"

[aircraft.flight_plan]
flight_rules = "ifr"
departure_airfield = "UKBB"
destination_airfield = "EPWA"
cruise_altitude_ft = 32000
route = "KEDUB M857 GERVI"

[aircraft.physical]
stand = "104"
heading_deg = 180.0
movement_mode = "parked"
squawk_mode = "standby"

[aircraft.student]
label_control = "transferred"
status = "pushback"
assigned_runway = "36R"

[[aircraft]]
aircraft_id = "ac_004"
callsign = "UR-VFR"
aircraft_type = "C172"
wake_turbulence = "L"

[aircraft.flight_plan]
flight_rules = "vfr"
departure_airfield = "UKBB"
destination_airfield = "UKKK"
cruise_altitude_ft = 2500
route = "DCT"

[aircraft.physical]
# Stand "1" exists on two UKBB aprons in ukbb.gts, so explicit lat/lon disambiguates it.
lat = 50.3398889
lon = 30.8933933
stand = "1"
heading_deg = 90.0
movement_mode = "parked"
squawk_mode = "standby"

[aircraft.student]
label_control = "free"
status = "startup"
```

- [ ] **Step 5: Run `atc-shared` tests**

Run: `cargo test --locked -p atc-shared`
Expected: All `atc-shared` unit tests pass.

- [ ] **Step 6: Commit Task 1**

```bash
git add crates/atc-shared docs/scenario-gnd-36-medium.toml docs/scenarios/ukbb-ground-sample.toml
git commit -m "Define decoupled Phase 2 scenario and aircraft state types"
```

---

## Task 2: Update `atc-server` scenario loading, `airport_icao` propagation, and Section 5 command independence

**Files:**
- Modify: `crates/atc-server/src/scenario.rs`
- Modify: `crates/atc-server/src/sessions.rs`
- Modify: `crates/atc-server/src/http.rs`
- Modify: `crates/atc-server/src/commands.rs`
- Modify: `crates/atc-test-support/src/client.rs`
- Modify: `crates/atc-server/tests/phase1_handshake.rs`
- Modify: `crates/atc-server/tests/phase2_sync.rs`
- Modify: `crates/atc-server/tests/session_sector.rs`
- Modify: `crates/atc-server/tests/student_admission.rs`

- [ ] **Step 1: Replace `crates/atc-server/src/scenario.rs` with `resolve_standalone_scenario`**

Remove all `builtin_sector()` spawn lookup code:
```rust
use atc_shared::scenario::{
    ResolvedScenario, ScenarioFile, ScenarioValidationError, StandLookupError,
};

/// Resolve a scenario file on a standalone server without local Aurora `.gts` stand files.
/// Scenarios using explicit `lat`/`lon` resolve directly; stand-only entries fail cleanly.
pub fn resolve_standalone_scenario(
    scenario: &ScenarioFile,
) -> Result<ResolvedScenario, ScenarioValidationError> {
    scenario.resolve(|stand| {
        Err(StandLookupError::Unavailable {
            stand: stand.to_owned(),
        })
    })
}
```
Update unit tests in `crates/atc-server/src/scenario.rs` to test resolving `docs/scenario-gnd-36-medium.toml` and asserting independent `physical` and `student` fields on the resolved aircraft.

- [ ] **Step 2: Update `crates/atc-server/src/sessions.rs` and `crates/atc-server/src/http.rs`**

In `crates/atc-server/src/sessions.rs`:
- Add `pub airport_icao: Option<String>` to `SessionRecord` and include it in `SessionRecord::to_state()`.
- Add `SessionRegistry::create_with_scenario`:
  ```rust
  pub fn create_with_scenario(
      &self,
      cfg: &ServerConfig,
      name: String,
      lead_trainer_id: TrainerId,
      sector: Option<SectorIdentity>,
      scenario: Option<ResolvedScenario>,
  ) -> Result<Arc<Mutex<SessionRecord>>, AppError>
  ```
  - If `scenario` is `Some(resolved)`: seed `aircraft = resolved.aircraft`, `airport_icao = Some(resolved.airport_icao)`, `active_runway = resolved.initial_active_runway`, `metar = resolved.metar`.
  - Else if `cfg.builtin_scenario_toml` is `Some(toml)`: parse and resolve via `resolve_standalone_scenario`.
  - Else: `aircraft = Vec::new()`, `airport_icao = None`, `active_runway = String::new()`, `metar = String::new()`.
- Keep `SessionRegistry::create(...)` as a thin wrapper calling `create_with_scenario(..., None)` so existing callers keep working.

In `crates/atc-server/src/http.rs`:
- In `create_session`: if `req.airport_icao.is_some() || !req.initial_aircraft.is_empty()`, build a `ResolvedScenario` (or seed `airport_icao`, `aircraft`, `active_runway`, `metar`) via `create_with_scenario`.
- In `join_student`: include `airport_icao: rec.airport_icao.clone()` in `JoinStudentResponse`.

- [ ] **Step 3: Enforce Section 5 role & state independence in `crates/atc-server/src/commands.rs`**

Fix the prototype coupling documented in [design-doc.md §12](../specs/design-doc.md):
1. In `handle_client_event`:
   - `(TokenSubject::Trainer { .. }, ClientEvent::StudentCommand(_)) => Err(AppError::Forbidden)` (instructors view student marks read-only; they must never mutate them).
   - `(TokenSubject::Student { .. }, ClientEvent::StudentCommand(env)) => handle_student_command(arc, env.command)`.
2. In `handle_student_command`:
   - `AssumeAircraft`: sets `aircraft.student.label_control = LabelControlState::Assumed`. Does NOT mutate `aircraft.physical` or clear `assigned_runway`.
   - `UpdateAircraft`: requires `aircraft.student.label_control == LabelControlState::Assumed`, updates ONLY `aircraft.student.{status, label_control, assigned_runway, assigned_sid, assigned_squawk, assigned_altitude_ft}` — NEVER mutates `aircraft.physical.movement_mode` or coordinates.
   - `HandoffAircraft`: sets `aircraft.student.label_control = LabelControlState::Transferred`.
3. In `handle_trainer_command` and `execute_path`:
   - `SpawnAircraft`: constructs `AircraftState` with `physical` from command args and `student: StudentAircraftState::default()`.
   - `SetActiveRunway`: updates `rec.active_runway` and broadcasts `SessionUpdated`; does NOT overwrite any aircraft's `student.assigned_runway` or `student.assigned_sid`.
   - `StopGroundAircraft` / `TriggerRejectedTakeoff` / `SetSpeed` / `execute_path`: mutate ONLY `aircraft.physical` (using `lat_deg`/`lon_deg`), NEVER touching `aircraft.student`.
4. Replace unit tests in `crates/atc-server/src/commands.rs` with behavior tests verifying Section 5:
   - `student_mark_and_label_control_updates_never_mutate_physical_state`
   - `trainer_commands_never_mutate_student_state`
   - `trainer_sending_student_command_is_rejected_as_forbidden`

- [ ] **Step 4: Update `atc-test-support` and server integration tests, plus add Phase 2 sync & idle tests**

Update `crates/atc-test-support/src/client.rs`:
- Update `CreateSessionRequest` construction with default `airport_icao: None`, `active_runway: None`, `metar: None`, `initial_aircraft: vec![]`.
- Add `create_session_with_scenario(&self, name: &str, sector: &SectorIdentity, scenario: &ResolvedScenario)` helper.

Update existing integration tests:
- `crates/atc-server/tests/student_admission.rs`: add `"airport_icao"` to `expected` keys in `join_response_carries_credentials_and_identity_but_no_sector_geometry` (still zero sector geometry).
- `crates/atc-server/tests/phase1_handshake.rs`: keep assertions passing against the migrated `docs/scenario-gnd-36-medium.toml`.

Add new integration tests in `crates/atc-server/tests/phase2_sync.rs`:
- `student_receives_canonical_scenario_aircraft_and_separate_states_over_ws`:
  - Host creates a session with a `ResolvedScenario` (`airport_icao = "UKBB"`, 2 aircraft with distinct `physical` and `student` states, e.g., `movement_mode: Parked` + `student.status: Cleared` + `label_control: Assumed`).
  - Student joins (no local scenario file), asserts `joined.airport_icao.as_deref() == Some("UKBB")`.
  - Student connects to `/api/v1/ws` and receives `SessionState` containing identical `airport_icao`, `flight_plan`, `physical` (`lat_deg`, `lon_deg`, `heading_deg`, `movement_mode`), and `student` (`label_control`, `status`, `assigned_runway`).
- `scenario_aircraft_have_zero_uncommanded_movement_while_idle`:
  - Start session with scenario aircraft, connect both host and student WS, drain initial snapshots, wait `250ms` using `tokio::time::timeout(Duration::from_millis(250), next_ws_text(&mut ws_student))` and assert timeout (`Err(_)` = zero uncommanded events), then `GET /api/v1/sessions/{id}` and assert `state.aircraft == initial_aircraft`.

- [ ] **Step 5: Run `atc-shared` and `atc-server` tests**

Run: `cargo test --locked -p atc-shared -p atc-server`
Expected: All unit tests and integration tests (`phase1_handshake`, `phase2_sync`, `session_sector`, `student_admission`) pass.

- [ ] **Step 6: Commit Task 2**

```bash
git add crates/atc-server crates/atc-test-support
git commit -m "Sync Phase 2 scenario state and enforce role independence in atc-server"
```

---

## Task 3: Update `atc-client` core adapters and add Aurora WGS84 geo-projection & stand lookup

**Files:**
- Modify: `crates/atc-client/src/core/state.rs`
- Modify: `crates/atc-client/src/core/command.rs`
- Modify: `crates/atc-client/tests/core_state.rs`
- Modify: `crates/atc-client/src/aurora.rs`

- [ ] **Step 1: Update `crates/atc-client/src/core/state.rs`, `command.rs`, and `tests/core_state.rs`**

- In `crates/atc-client/src/core/state.rs`:
  - Remove the obsolete v1 `x_nm`/`y_nm` `ClientState::hit_test_aircraft` method (GPUI uses metric `SectorTransform` in `sector_camera.rs`).
  - Add pure helper `pub fn ws_base_from_http(http_base: &str) -> Result<String, &'static str>` converting `http://...` -> `ws://...` and `https://...` -> `wss://...`.
- In `crates/atc-client/src/core/command.rs`:
  - Update `AppCommand::SpawnAircraft` to match the updated `TrainerCommand::SpawnAircraft`.
- In `crates/atc-client/tests/core_state.rs`:
  - Update `empty_snapshot()` (include `airport_icao: None`) and `sample_aircraft()` to construct decoupled `FlightPlan`, `PhysicalAircraftState`, and `StudentAircraftState`.
  - Update `reducer_handles_aircraft_lifecycle` to verify `physical.lat_deg` / `physical.lon_deg` and `student.status` / `student.label_control` updates cleanly.
  - Add unit test `ws_base_from_http_converts_http_and_https_schemes`.

- [ ] **Step 2: Write failing unit tests in `crates/atc-client/src/aurora.rs`**

Add tests in `aurora::tests`:
1. `project_geo_matches_projected_linework_and_stand_coordinates`:
   - Load `fixture()` (with `zzxy.geo` starting at `S033.00.00.000;W071.00.00.000` -> `lat = -33.0, lon = -71.0` and ending at `-32.999, -71.000`).
   - Assert `airport.project_geo(-33.0, -71.0) == airport.lines[0].start` and `airport.project_geo(-32.999, -71.0) == airport.lines[0].end`.
2. `resolve_stand_handles_unique_missing_and_ambiguous_stands`:
   - Build fixture with `.gts` entries `"100;ZZXY;-33.0;-71.0;"`, `"3;ZZXY;-33.0;-71.0;"`, `"3;ZZXY;-32.999;-71.0;"`.
   - Assert `airport.resolve_stand("100")` returns `Ok((-33.0, -71.0))` (and case-insensitivity on `"a1"` / `"A1"`).
   - Assert `airport.resolve_stand("3")` returns `Err(StandLookupError::Ambiguous { stand: "3", count: 2 })`.
   - Assert `airport.resolve_stand("999")` returns `Err(StandLookupError::NotFound { stand: "999" })`.
3. `sector_resolve_scenario_validates_sector_airport_and_resolves_stands`:
   - Assert wrong `scenario.sector` returns `SectorScenarioError::SectorMismatch`.
   - Assert unknown `scenario.airport` returns `SectorScenarioError::AirportNotFound`.
   - Assert matching `sector = "coast"` (case-insensitive) and `airport = "ZZXY"` resolves both a stand-located aircraft and an explicit `lat`/`lon` aircraft into a `ResolvedScenario` with exact coordinates.

- [ ] **Step 3: Run the new `aurora` tests to confirm they fail to compile**

Run: `cargo test --locked -p atc-client --lib aurora`
Expected: Compilation error because `project_geo`, `resolve_stand`, `find_airport`, `resolve_scenario` do not exist yet.

- [ ] **Step 4: Implement geo-origin storage, `Stand`, and `Sector::resolve_scenario` in `crates/atc-client/src/aurora.rs`**

Key changes in `crates/atc-client/src/aurora.rs`:
- Add `Stand`:
  ```rust
  #[derive(Debug, PartialEq)]
  pub struct Stand {
      pub name: String,
      pub lat_deg: f64,
      pub lon_deg: f64,
      /// East and north offsets in metres, relative to the airport origin.
      pub position: [f64; 2],
  }
  ```
- Extend `Airport`:
  ```rust
  #[derive(Debug)]
  pub struct Airport {
      pub id: String,
      /// Projection reference `[lon_deg, lat_deg]` from the airport's first line segment.
      pub origin_lon_lat: [f64; 2],
      pub lines: Vec<Line>,
      pub fills: Vec<Fill>,
      pub labels: Vec<Label>,
      pub stands: Vec<Stand>,
  }
  ```
- Extract `project_point(origin_lon_lat: [f64; 2], lon_lat: [f64; 2]) -> [f64; 2]` and use it in BOTH `project(airport)` and `Airport::project_geo(&self, lat_deg: f64, lon_deg: f64) -> [f64; 2]`:
  ```rust
  impl Airport {
      pub fn project_geo(&self, lat_deg: f64, lon_deg: f64) -> [f64; 2] {
          project_point(self.origin_lon_lat, [lon_deg, lat_deg])
      }

      pub fn resolve_stand(&self, name: &str) -> Result<(f64, f64), StandLookupError> {
          let wanted = name.trim();
          let matches: Vec<&Stand> = self
              .stands
              .iter()
              .filter(|stand| stand.name.eq_ignore_ascii_case(wanted))
              .collect();
          match matches.as_slice() {
              [stand] => Ok((stand.lat_deg, stand.lon_deg)),
              [] => Err(StandLookupError::NotFound {
                  stand: wanted.to_owned(),
              }),
              many => Err(StandLookupError::Ambiguous {
                  stand: wanted.to_owned(),
                  count: many.len(),
              }),
          }
      }
  }
  ```
- Populate `airport.stands` in `push_label` when `kind == LabelKind::Stand` (capturing raw `lon = position[0]`, `lat = position[1]` before `project()` runs; deduplicating identical `(name, lat, lon)` just like `airport.labels`).
- Make `pub(crate) fn matches_icao(airport: &Airport, icao: &str) -> bool` accessible across `atc-client`.
- Add `SectorScenarioError` and `Sector::find_airport` + `Sector::resolve_scenario`:
  ```rust
  #[derive(Debug, Error)]
  pub enum SectorScenarioError {
      #[error("Scenario requires sector {expected}, but {loaded} is currently open.")]
      SectorMismatch { expected: String, loaded: String },
      #[error("Scenario requires airport {airport}, which is not in sector {sector}.")]
      AirportNotFound { airport: String, sector: String },
      #[error(transparent)]
      Validation(#[from] atc_shared::scenario::ScenarioValidationError),
  }

  impl Sector {
      pub fn find_airport(&self, icao: &str) -> Option<(usize, &Airport)> {
          self.airports
              .iter()
              .enumerate()
              .find(|(_, airport)| matches_icao(airport, icao))
      }

      pub fn resolve_scenario(
          &self,
          scenario: &atc_shared::scenario::ScenarioFile,
      ) -> Result<atc_shared::scenario::ResolvedScenario, SectorScenarioError> {
          let expected = scenario.sector.trim();
          if !self.identity.name.eq_ignore_ascii_case(expected) {
              return Err(SectorScenarioError::SectorMismatch {
                  expected: expected.to_owned(),
                  loaded: self.identity.name.clone(),
              });
          }
          let (_, airport) = self.find_airport(scenario.airport.trim()).ok_or_else(|| {
              SectorScenarioError::AirportNotFound {
                  airport: scenario.airport.trim().to_ascii_uppercase(),
                  sector: self.identity.name.clone(),
              }
          })?;
          Ok(scenario.resolve(|stand| airport.resolve_stand(stand))?)
      }
  }
  ```

- [ ] **Step 5: Run `atc-client` core and `aurora` tests**

Run: `cargo test --locked -p atc-client --test core_state && cargo test --locked -p atc-client --lib aurora`
Expected: All core and Aurora tests pass.

- [ ] **Step 6: Commit Task 3**

```bash
git add crates/atc-client/src/core crates/atc-client/tests/core_state.rs crates/atc-client/src/aurora.rs
git commit -m "Add Aurora WGS84 projection, stand resolution, and updated client core"
```

---

## Task 4: Update in-app `host.rs` to host scenarios and expose host WS credentials

**Files:**
- Modify: `crates/atc-client/src/host.rs`
- Modify: `crates/atc-client/src/sector_viewer.rs` (update `host::spawn` call signature to pass `None` temporarily until Task 6)
- Modify: `crates/atc-client/src/sector_viewer/student.rs` (update `host::prepare` call in test)

- [ ] **Step 1: Write failing tests in `crates/atc-client/src/host.rs`**

Add two integration tests in `host::tests`:
1. `hosted_session_with_scenario_serves_aircraft_and_airport_to_joining_student`:
   - Spawn host with `identity()` and `Some(sample_resolved_scenario())` (`airport_icao = "UKBB"`, 2 aircraft).
   - Join student via HTTP -> assert `joined.airport_icao.as_deref() == Some("UKBB")`.
   - Connect student WS via `crate::core::ws::open(&ws_base, joined.student_token.as_str(), &joined.session_id)` -> receive `Hello` and `SessionState` -> assert `state.airport_icao.as_deref() == Some("UKBB")` and `state.aircraft == scenario.aircraft`.
   - Connect host WS via `crate::core::ws::open(&ws_base, info.trainer_token.as_str(), &info.session_id)` -> receive `Hello` and `SessionState` -> assert host sees identical aircraft state.
2. `hosted_session_without_scenario_starts_empty_and_admits_student`:
   - Spawn host with `identity()` and `None` -> join student -> assert `joined.airport_icao == None` and `SessionState.aircraft.is_empty()`.

- [ ] **Step 2: Run `host` tests to confirm failure**

Run: `cargo test --locked -p atc-client --lib host`
Expected: Compilation error because `host::spawn` / `HostInfo` do not yet accept `Option<ResolvedScenario>` or expose `session_id`/`trainer_token`.

- [ ] **Step 3: Implement scenario hosting and host WS credentials in `crates/atc-client/src/host.rs`**

- Extend `HostInfo`:
  ```rust
  #[derive(Debug)]
  pub struct HostInfo {
      pub address: String,
      pub join_string: String,
      pub session_id: SessionId,
      pub trainer_token: TrainerToken,
  }
  ```
- Update `prepare(bind_address: &str, identity: &SectorIdentity, scenario: Option<ResolvedScenario>) -> Result<HostStartup, HostError>`:
  - Capture `position_type = scenario.as_ref().map_or(StudentPositionType::Gnd, |s| s.student_position_type)` and `session_name = scenario.as_ref().map_or_else(|| identity.name.clone(), |s| s.name.clone())`.
  - Capture `trainer_token = state.tokens.issue_trainer(trainer_id.clone())`.
  - Call `state.registry.create_with_scenario(&state.config, session_name, trainer_id, Some(identity.clone()), scenario)?`.
  - Open student position with `position_type`, set `status = SessionStatus::WaitingForStudent`, return `HostInfo` including `session_id` and `trainer_token`.
- Update `spawn(identity: SectorIdentity, scenario: Option<ResolvedScenario>)` and existing callers in `sector_viewer.rs` / `student.rs`.

- [ ] **Step 4: Run `atc-client` tests**

Run: `cargo test --locked -p atc-client`
Expected: All `atc-client` tests pass.

- [ ] **Step 5: Commit Task 4**

```bash
git add crates/atc-client/src/host.rs crates/atc-client/src/sector_viewer.rs crates/atc-client/src/sector_viewer/student.rs
git commit -m "Support scenario-backed and empty in-app hosting with WS credentials"
```

---

## Task 5: Build pure traffic projection & 2-line label formatting module (`sector_viewer/traffic.rs`)

**Files:**
- Create: `crates/atc-client/src/sector_viewer/traffic.rs`

- [ ] **Step 1: Write failing unit tests in `crates/atc-client/src/sector_viewer/traffic.rs`**

Write pure unit tests covering:
1. `formats_compact_two_line_label_for_each_student_status`:
   - `AUI101`, `B738`, `Medium`, `dest = "EGLL"`, `assigned_runway = Some("36R")`, `status = Cleared` -> `("AUI101 B738/M", "EGLL 36R · CLR")`.
   - `DLH432`, `A320`, `Medium`, `dest = "EDDF"`, `assigned_runway = None`, `status = None` -> `("DLH432 A320/M", "EDDF")`.
   - `UR-VFR`, `C172`, `Light`, `dest = "UKKK"`, `assigned_runway = None`, `status = Startup` -> `("UR-VFR C172/L", "UKKK · STUP")`.
2. `maps_label_control_states_to_distinct_colors`:
   - Assert `control_color(Free)`, `control_color(Assumed)`, `control_color(Transferred)` are pairwise distinct RGB values.
3. `filters_traffic_to_matching_airport_only`:
   - Given `session_airport = Some("UKBB")` and aircraft list, `build_render_items(Some("UKBB"), &ukbb_airport, &aircraft)` returns all aircraft, `build_render_items(Some("UKBB"), &ukbb_layout_airport, &aircraft)` returns all aircraft, and `build_render_items(Some("UKBB"), &ukll_airport, &aircraft)` returns empty!
4. `projects_stand_resolved_aircraft_to_exact_stand_position`:
   - Given an airport with stand `"100"` and an aircraft resolved to stand `"100"`, assert `item.position_m == airport.stands[0].position`.

- [ ] **Step 2: Implement `crates/atc-client/src/sector_viewer/traffic.rs`**

```rust
use atc_shared::aircraft::{AircraftState, LabelControlState};

use crate::aurora::{self, Airport};

pub(super) const CONTROL_FREE_RGB: u32 = 0xd8dedc;
pub(super) const CONTROL_ASSUMED_RGB: u32 = 0x7ee09b;
pub(super) const CONTROL_TRANSFERRED_RGB: u32 = 0x66c7e6;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct TrafficRenderItem {
    pub position_m: [f64; 2],
    pub line1: String,
    pub line2: String,
    pub accent_rgb: u32,
}

pub(super) fn control_color(state: LabelControlState) -> u32 {
    match state {
        LabelControlState::Free => CONTROL_FREE_RGB,
        LabelControlState::Assumed => CONTROL_ASSUMED_RGB,
        LabelControlState::Transferred => CONTROL_TRANSFERRED_RGB,
    }
}

pub(super) fn format_label_lines(aircraft: &AircraftState) -> (String, String) {
    let line1 = format!(
        "{} {}/{}",
        aircraft.callsign,
        aircraft.aircraft_type,
        aircraft.wake_turbulence.as_code()
    );

    let mut summary = String::new();
    let dest = aircraft.flight_plan.destination_airfield.trim();
    if !dest.is_empty() {
        summary.push_str(dest);
    }
    if let Some(runway) = aircraft
        .student
        .assigned_runway
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        if !summary.is_empty() {
            summary.push(' ');
        }
        summary.push_str(runway);
    }

    let line2 = match (summary.is_empty(), aircraft.student.status.short_label()) {
        (false, Some(status)) => format!("{summary} · {status}"),
        (false, None) => summary,
        (true, Some(status)) => status.to_owned(),
        (true, None) => String::new(),
    };

    (line1, line2)
}

pub(super) fn build_render_items(
    session_airport: Option<&str>,
    viewed_airport: &Airport,
    aircraft: &[AircraftState],
) -> Vec<TrafficRenderItem> {
    if let Some(required) = session_airport {
        if !aurora::matches_icao(viewed_airport, required) {
            return Vec::new();
        }
    }
    aircraft
        .iter()
        .map(|ac| {
            let (line1, line2) = format_label_lines(ac);
            TrafficRenderItem {
                position_m: viewed_airport.project_geo(ac.physical.lat_deg, ac.physical.lon_deg),
                line1,
                line2,
                accent_rgb: control_color(ac.student.label_control),
            }
        })
        .collect()
}
```

- [ ] **Step 3: Wire `mod traffic;` in `sector_viewer.rs` and run tests**

Run: `cargo test --locked -p atc-client --lib sector_viewer::traffic`
Expected: All traffic layout/formatting tests pass.

- [ ] **Step 4: Commit Task 5**

```bash
git add crates/atc-client/src/sector_viewer/traffic.rs crates/atc-client/src/sector_viewer.rs
git commit -m "Add pure aircraft traffic projection and compact 2-line label formatting"
```

---

## Task 6: Wire scenario loading, live WebSocket sync, auto-airport selection, and GPUI traffic painting into `SectorViewer`

**Files:**
- Modify: `crates/atc-client/src/bin/main.rs`
- Modify: `crates/atc-client/src/sector_viewer/student.rs`
- Modify: `crates/atc-client/src/sector_viewer.rs`

- [ ] **Step 1: Add optional `--scenario <path>` CLI argument in `crates/atc-client/src/bin/main.rs`**

Parse optional positional `.isc` path and optional `--scenario <path>` flag cleanly (preserving `cargo run --locked -p atc-client -- ukbu-aurora/UKBU.isc` unchanged), passing `(sector_path, scenario_path)` into `atc_client::sector_viewer::run(sector_path, scenario_path)`.

- [ ] **Step 2: Add WebSocket connect helper in `crates/atc-client/src/sector_viewer/student.rs`**

Add:
```rust
pub(super) async fn connect_ws(
    http_address: String,
    token: String,
    session_id: SessionId,
) -> Result<WsSession, String> {
    let ws_base = ws_base_from_http(&http_address).map_err(str::to_owned)?;
    tokio::time::timeout(
        Duration::from_secs(15),
        crate::core::ws::open(&ws_base, &token, &session_id),
    )
    .await
    .map_err(|_| "Timed out connecting to the session stream.".to_owned())?
    .map_err(|error| format!("Could not connect to the session stream: {error}"))
}
```
Add an async test in `student::tests` verifying that after `host::prepare` with a scenario and `student::join`, `student::connect_ws` receives `ServerEvent::Hello` followed by `ServerEvent::SessionState` containing the host's scenario aircraft and `airport_icao`!

- [ ] **Step 3: Wire scenario loading & WebSocket sync into `crates/atc-client/src/sector_viewer.rs`**

1. Update `StudentMode::Admitted` to carry `{ address: String, admission: JoinStudentResponse }`.
2. Add fields to `SectorViewer`:
   - `pending_scenario: Option<PathBuf>` (if supplied via `--scenario` CLI flag, loaded right after the initial `.isc` finishes loading).
   - `scenario: Option<(String, ResolvedScenario)>` (cleared whenever a new `.isc` is opened).
   - `session: Option<CachedSession>` (authoritative synced state from WebSocket for both host and student).
   - `ws_close: Option<tokio::sync::mpsc::Sender<()>>` (dropping cancels the background WS pump cleanly).
   - `ws_connected: bool`
3. Add `open_scenario(&mut self, cx: &mut Context<Self>)` and `load_scenario(&mut self, path: PathBuf, cx: &mut Context<Self>)`:
   - Only available when a sector is loaded and before hosting/joining.
   - Reads and parses `ScenarioFile::from_path(&path)` + resolves via `sector.resolve_scenario(&file)` on `cx.background_executor()`.
   - On success: stores `self.scenario = Some((file_name, resolved))` and calls `self.select_airport_icao(&resolved.airport_icao, cx)`.
   - On error: sets `self.error = Some(format!("Could not load scenario. {error}"))` and leaves existing state intact.
4. Add `select_airport_icao(&mut self, icao: &str, cx: &mut Context<Self>) -> bool`:
   - Uses `sector.find_airport(icao)`; if found, calls `self.select(index, cx)` and returns `true`; if missing, sets `self.error = Some(format!("Required airport {icao} is not present in the loaded sector."))` and returns `false` (never falling back to a built-in airport).
5. Add `connect_session_ws(&mut self, address: String, token: String, session_id: SessionId, cx: &mut Context<Self>)`:
   - Drops any previous `ws_close`.
   - Spawns `student::connect_ws(address, token, session_id)` on `self.http_runtime`.
   - On success: stores `viewer.ws_close = Some(ws._close)`, sets `viewer.ws_connected = true`, and spawns a `cx.spawn` loop awaiting `ws.events.recv().await`:
     - On `Some(event)`:
       - Apply to `viewer.session` (`SessionState` initializes or replaces `CachedSession`, all other events run `apply_event`).
       - When `ServerEvent::SessionState(snap)` arrives with `snap.airport_icao = Some(icao)`, call `viewer.select_airport_icao(&icao, cx)`.
       - Call `cx.notify()`.
     - On `None` (stream closed): set `viewer.ws_connected = false`, clear `viewer.ws_close`, set non-fatal notice/error if still in session, `cx.notify()`.
6. Trigger `connect_session_ws`:
   - **Host:** inside `host_session` as soon as `Ok(Ok(info))` arrives (using `info.address`, `info.trainer_token`, `info.session_id`), passing `self.scenario.as_ref().map(|(_, s)| s.clone())` to `host::spawn`.
   - **Student:** immediately when `self.joined_student()` becomes `Some` (both right after `join_session` if the matching local `.isc` is already loaded, AND right after `load` completes if the student selected the matching `.isc` on the "Select the session sector" screen!).
7. Update toolbar & banners:
   - Before hosting/joining (when sector is loaded): show `"Load Scenario…"` button (plus badge showing loaded scenario name + aircraft count if loaded, e.g., `UKBB Ground Sample · 4 ac`, and a `"Clear"` button to host empty if desired).
   - Host banner: show scenario/airport summary (`airport_icao` + synced aircraft count) alongside address and student join string.
   - Student banner: show `Joined as Student · {sector_name}` + airport & synced aircraft count (e.g., `· UKBB · 4 aircraft`).

- [ ] **Step 4: Paint aircraft markers and compact 2-line labels in `paint_airport`**

In `crates/atc-client/src/sector_viewer.rs`:
- Compute `traffic: Vec<TrafficRenderItem>` in `SectorViewer::render` from either:
  - `self.session.as_ref()` (`&session.state.aircraft`, `session.state.airport_icao.as_deref()`), or
  - `self.scenario.as_ref()` (`&scenario.aircraft`, `Some(scenario.airport_icao.as_str())`),
  passed through `traffic::build_render_items(...)`.
- Extend `paint_airport` to accept `traffic: &[TrafficRenderItem]` and call `paint_traffic(traffic, &project, bounds, window, cx)` **after** `paint_labels` (so live aircraft markers and labels always sit clearly on top of static stand labels).
- Implement `paint_traffic`:
  - Uses its own `occupied: Vec<Bounds<Pixels>>` for collision avoidance between traffic data blocks.
  - For each `item` whose `anchor = project(item.position_m)` is within `bounds`:
    1. Paint a 6×6 px square marker centered at `anchor`: 8×8 px dark outline (`0x0a0b0bff`) underneath + 6×6 px fill in `rgb(item.accent_rgb)` on top.
    2. Shape `item.line1` (`11.0px`, `rgb(item.accent_rgb)`) and optional `item.line2` (`10.0px`, `rgb(TEXT)`).
    3. Compute compact 2-line box dimensions (`width = max(line1.width, line2.width) + 10px`, `height = 14px` if single line else `26px`).
    4. Place via `label_placement(anchor, dimensions, px(7.0), bounds, &occupied)`; push to `occupied`.
    5. Paint dark card (`rgba(0x0f1314f0)`), 2px left accent strip (`rgb(item.accent_rgb)`), and paint `line1` + `line2`.

- [ ] **Step 5: Run all `atc-client` tests**

Run: `cargo test --locked -p atc-client`
Expected: All `atc-client` unit and integration tests pass.

- [ ] **Step 6: Commit Task 6**

```bash
git add crates/atc-client/src/bin/main.rs crates/atc-client/src/sector_viewer.rs crates/atc-client/src/sector_viewer/student.rs
git commit -m "Load scenarios, sync live session state over WS, and render traffic in GPUI"
```

---

## Task 7: End-to-end verification, lints, and loopback two-instance smoke test

**Files:**
- Modify (optional test): `crates/atc-client/src/aurora.rs` (local smoke test if `ukbu-aurora/UKBU.isc` exists)

- [ ] **Step 1: Add a synthetic end-to-end scenario-to-traffic test in `crates/atc-client`**

Ensure a non-ignored test exercises the full pipeline without needing `ukbu-aurora/` on CI:
1. Build a temporary synthetic Aurora `.isc` + `.geo` + `.gts` package (with both unique stand `"100"` and duplicate stand `"3"`).
2. Parse a Phase 2 `ScenarioFile` referencing that synthetic sector & airport, with one aircraft at `stand = "100"` and one aircraft at explicit `lat`/`lon` + `stand = "3"`, with distinct `physical` and `student` states.
3. Resolve via `sector.resolve_scenario(&file)`.
4. Spawn `host::spawn(sector.identity.clone(), Some(resolved))`.
5. Join as student via `student::join`, verify `matches_sector`, connect WS via `student::connect_ws`, receive `SessionState`.
6. Pass received `state.aircraft` and `state.airport_icao` into `traffic::build_render_items`, assert both aircraft project to the exact expected airport coordinates and format expected 2-line labels + control colors!

- [ ] **Step 2: Run full workspace test suite, clippy, and build**

Run:
```bash
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked
cargo build --workspace --locked
```
Expected: All tests pass, zero clippy warnings, clean build.

- [ ] **Step 3: Manual two-instance loopback verification with `ukbu-aurora/UKBU.isc`**

1. Launch Host instance:
   ```bash
   cargo run --locked -p atc-client -- ukbu-aurora/UKBU.isc --scenario docs/scenarios/ukbb-ground-sample.toml
   ```
   Verify:
   - `UKBB` is auto-selected.
   - All 4 aircraft (`AUI101`, `DLH432`, `WZZ915`, `UR-VFR`) render at their expected stands/coordinates with square markers, compact 2-line labels, and distinct `free`/`assumed`/`transferred` colors.
   - Click **Host Session** -> address and join string appear.
2. Launch Student instance in a second terminal:
   ```bash
   cargo run --locked -p atc-client
   ```
   Verify:
   - Click **Join as Student**, paste host address & join string, choose local `ukbu-aurora/UKBU.isc` (NO scenario file on student).
   - `UKBB` is auto-selected and the exact same 4 aircraft + labels appear, remaining completely stationary over idle time.
3. Negative checks:
   - Loading a scenario referencing a different sector name or missing airport displays a clear error banner and never falls back to `airport_v1`.
   - Loading a scenario with `stand = "1"` and no explicit `lat`/`lon` displays the ambiguous-stand error naming stand `"1"`.

- [ ] **Step 4: Commit final verification tests**

```bash
git add -A
git commit -m "Add end-to-end Phase 2 scenario sync and traffic rendering test"
```
