# ATC Trainer

An instructor-led Air Traffic Control (ATC) trainer built in Rust with [GPUI](https://gpui.rs/), designed for learning controller workflows and practicing complex traffic situations without relying on external flight simulators or live ATC networks.

The student display follows ground-controller workflows, while main and co-instructors operate simulated traffic through a dedicated traffic-management interface.

## Documentation & Links

- **Design Specification**: [docs/superpowers/specs/design-doc.md](docs/superpowers/specs/design-doc.md) — product boundaries, architecture, data formats, delivery stages, and implementation phases.
- **Repository & Agent Guidelines**: [AGENTS.md](AGENTS.md) (`CLAUDE.md` symlinks here) — build commands, coding standards, testing conventions, and workflow.
- **Issue Tracker**: [GitHub Issues](https://github.com/Fly-Style/atc-trainer/issues) ([Epic → Story → Task guide](docs/agents/issue-tracker.md) | [triage labels](docs/agents/triage-labels.md) | [domain docs](docs/agents/domain.md)).
- **Sample Scenarios**: [docs/scenarios/](docs/scenarios/) — ground exercise TOML examples (`ukbb-ground-sample.toml`, `umms-ground-sample.toml`).
- **Screenshots**: [docs/screenshots/](docs/screenshots/) — current GPUI sector viewer and host/student admission captures.

## Implementation Phases

Each phase maps to a GitHub **Epic** and builds incrementally through the five capability stages (**Ground → Tower → Approach → Area Control → Weather**). See [Section 8 of the design specification](docs/superpowers/specs/design-doc.md#8-delivery-stages) for full details.

| Phase | Name | Status | Summary |
| --- | --- | --- | --- |
| **Phase 1** | Core app & session bootstrap | **Completed** | GPUI desktop app renders local .isc sector packs, hosts an in-app HTTP server, verifies local sector identity, and admits a student. |
| **Phase 2** | Scenarios & traffic rendering | **Completed** | Per-exercise scenario format referencing a specific FIR sector file (initial aircraft, flight plans, separate physical vs. student states), host-to-client WebSocket state sync, airport auto-selection, and aircraft marker/label rendering. |
| **Phase 3** | Ground anchors & instructor ground movement | **Completed** | Per-airport extended sector format for ground anchors (`TAXI`, `PUSHBACK_FACING_XXX`, `15 kt`/`30 kt` taxi speeds), visible instructor anchor-route selection, `move`/`stop` commands, finite accel/decel, and occupied-anchor auto-stop. |
| **Phase 4** | Student ground workflow & transfers | **Completed** | Decoupled student informational marks, right-click label control (`free`/`assumed`/`transferred`), departure and arrival lists, instructor read-only mark visibility, and artificial-neighbor transfers. |
| **Phase 5** | Tower operations & core airborne simulation | **Completed** | CTR boundary, VFR point, and traffic pattern overlays (`ARPT` menu, plus unified `TWR` visibility/departure volume); runway `TORA` takeoff and `TDZ` landing commands (full stop, touch-and-go, stop-and-go, low pass, go-around, rejected takeoff); VFR traffic patterns with automatic leg tracking and tactical maneuvers; airborne heading, altitude, speed, and orbit vectoring for IFR and VFR traffic using built-in A320, B737-800, and C172 profiles (`GS = TAS`). *(Stage 2 — Tower.)* |
| **Phase 6** | Multi-instructor, direct-IP hardening & `.lnmperf` performance engine | **Next** | Co-instructor join strings and permissions, server last-write-wins conflict handling, disconnect and slot takeover, direct-IP remote hosting readiness, and the `.lnmperf` performance engine (embedded A320, B737-800, C172 profiles + local import + wake-turbulence fallback). |
| **Phase 7** | Approach & procedure flying | Planned | Parsing and flying sector SIDs and STARs, approach procedures, terminal radar layers, and approach workflows. *(Stage 3 — Approach.)* |
| **Phase 8** | Area control | Planned | En-route FIR/airway rendering, high-altitude cruise and flight levels, sector handoffs, and larger-traffic ergonomics. *(Stage 4 — Area Control.)* |
| **Phase 9** | Persistence, recovery & movement replay | Planned | Low-priority durable movement history and session persistence, crash recovery on host restart, preserved recordings after session end, and movement replay. |
| **Phase 10 (Interlude)** | Dedicated self-hostable server & observers | Planned *(parallelizable)* | Standalone self-hostable server binary (joining without exposing an instructor's IP) and up to four observers. Can be executed in parallel with other phases once live sessions are established. |
| **Phase 11** | Weather influence | Planned | Wind (`GS ≠ TAS`, drift, runway wind components), QNH/atmosphere, and visibility/METAR effects layered onto all positions. *(Stage 5 — Weather.)* |

## Workspace Structure

- [`crates/atc-client`](crates/atc-client/) — GPUI desktop application (sector parser, 2D sector viewer, in-app host, client state and network adapters).
- [`crates/atc-server`](crates/atc-server/) — Axum HTTP/WebSocket session server, authentication, and authoritative simulation state.
- [`crates/atc-shared`](crates/atc-shared/) — Protocol and domain types shared by client and server.
- [`crates/atc-test-support`](crates/atc-test-support/) — Reusable loopback `TestServer`, `TestClient`, and test fixtures.

## Quick Start

### Portable downloads

- **Windows x64** — Extract `atc-trainer-windows-x64.zip` and open `atc-client.exe`.
- **Linux x64** — Extract `atc-trainer-linux-x64.zip` and run `./atc-client` from the extracted folder. The build targets Ubuntu 24.04 desktop with a working Vulkan driver.

Both archives include the standalone server. To start it, run `atc-server.exe` on Windows or `./atc-server` on Linux from the folder containing `server.toml`. To host a sample exercise, open a compatible local Aurora sector in the desktop app and choose a scenario from `docs/scenarios/`. The `docs/anchors/` files go beside the sector manifest as described below.

### Publish a pre-release

Pushes and pull requests run only the lint and test jobs. To publish a pre-release:

1. Merge a pull request that sets the new version in `[workspace.package]` of `Cargo.toml`.
2. Run **CI and release builds** manually on `master`.

The workflow reads the version from `Cargo.toml` and uses the tag `v<version>`. It stops before the platform builds if the run is not on `master`, or if the tag already points to a different commit. After all platform builds pass, the workflow creates the tag and a GitHub pre-release with generated notes, and attaches the packages. If the release already exists for the same commit, the workflow replaces its packages.

### Build from source

Requires the Rust toolchain pinned in [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```bash
# Build the workspace
cargo build --workspace --locked

# Launch the GPUI desktop app (optionally pass a local .isc sector and scenario TOML)
cargo run --locked -p atc-client
cargo run --locked -p atc-client -- ukbu-sector/UKBU.isc
cargo run --locked -p atc-client -- ukbu-sector/UKBU.isc --scenario docs/scenarios/ukbb-ground-sample.toml

# Run tests and lints
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked
```

### Ground anchors

Put an `anchors/<ICAO>.toml` file beside the sector's `.isc` manifest, using the uppercase airport ICAO in the filename. Copy [the UKBB anchor file](docs/anchors/UKBB.toml) to `ukbu-sector/anchors/UKBB.toml` and open `ukbu-sector/UKBU.isc` to see the full set of stands and holding positions from that sector package.

Each `[[anchors]]` entry places a named point at WGS84 decimal-degree `lat` and `lon`. IDs must be unique within the airfield, ignoring ASCII case. Use points at stands, runway holding positions, and other holding points. In the instructor view, hover over a point to highlight it and read its ID.

Each scenario aircraft needs a `ground_state` under `[aircraft.physical]`. Use `"new"` for a departure awaiting clearance, `"arrived"` for an arrival ready to taxi in, or `"flight"` for airborne traffic.

To start an aircraft at one of these points, set `anchor = "HOLD-A1"` under `[aircraft.physical]` and omit `lat`, `lon`, and `stand`. The instructor's desktop resolves the anchor in the scenario airport. The standalone server requires explicit `lat` and `lon`.

Instructors can select taxi anchors on the map to build a route and use the selected aircraft's Path & Control panel to start or stop ground movement.

## License

Dual-licensed under MIT or Apache-2.0 (see [Cargo.toml](Cargo.toml)).
