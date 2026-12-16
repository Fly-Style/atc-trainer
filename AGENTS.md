# Repository Guidelines

## Project Structure

- `crates/atc-client/` contains the GPUI desktop app. `src/core/` owns state and projections, `src/shell/` wires GPUI and effects, and `src/ui/` renders the workspace. `src/transport/` handles HTTP and WebSocket connections, `src/sector.rs` loads local sector files, and `src/host.rs` runs the embedded server.
- `crates/atc-server/` owns the Axum HTTP and WebSocket endpoints, authentication, and session state. Put protocol types shared by the client and server in `crates/atc-shared/`.
- `crates/atc-test-support/` provides reusable server, client, and fixture helpers. Integration tests live in `crates/atc-server/tests/` and `crates/atc-client/tests/`.
- `docs/` contains the [design specification](docs/superpowers/specs/design-doc.md), [client architecture](docs/superpowers/specs/client-architecture.md), phase specifications, sample scenarios under `docs/scenarios/`, airport anchors under `docs/anchors/`, and screenshots. The local `ukbu-sector/` checkout contains sector data when available.

## Development Workflow

Use `karpathy-guidelines` for focused edits and verifiable outcomes. For design work, read the specification, use `grilling` to batch open questions, and apply relevant Superpowers workflows. Scope GitHub work as epic → story → task with observable acceptance criteria. When a separate critique is requested, apply actionable feedback and recheck the result.

## Build, Test, and Run

Run these commands from the repository root with the toolchain pinned in `rust-toolchain.toml`.

- `cargo build --workspace --locked` builds the workspace with the checked-in lockfile.
- `cargo run --locked -p atc-client` launches the desktop app. Append `-- ukbu-sector/UKBU.isc` to open that local sector if available.
- `cargo run --locked -p atc-server` starts the standalone server using `server.toml`.
- `cargo test --workspace --locked` runs the workspace tests. Use `cargo test --locked -p atc-server --test student_admission` for the admission suite.

## Coding Style

Use four-space indentation and rustfmt defaults. Use `snake_case` for modules, functions, and variables, and `UpperCamelCase` for types and enum variants. Keep formatting edits scoped to the code you change. Run `cargo clippy --workspace --all-targets --locked` to lint the workspace.

Apply `rust-best-practices` to Rust changes and `rust-async-patterns` to Tokio work. Keep blocking work off Tokio workers, release locks before awaiting, and handle cancellation.

When adding or refactoring `crates/atc-client/` UI, interaction, or session code, read [client-architecture.md](docs/superpowers/specs/client-architecture.md) and follow its three-layer split: keep state machines, role guards, command builders, pointer/hover arbitration (`core/pointer.rs`), and view-model projections (`core/view_model/{mod,toolbar,map,overlays}.rs`) in a pure, unit-testable Functional Core; isolate async/runtime and GPUI handles in a thin Shell; and keep `Render` views dumb.

### Architecture & Refactoring Guidelines

- **Single owner for domain rules and specs:** Keep shared eligibility predicates (`atc_shared::rules`), runway/pattern/visibility geometry (`RunwayCatalog`, `TrafficPatternGeometry`, `ControlledVolume`), and protocol constants in `crates/atc-shared/` so client and server enforce identical rules. Record every new domain rule or numeric threshold in `docs/superpowers/specs/`.
- **Exhaustive state & intents:** Split client messages into `UserIntent` and `RuntimeEvent` with exhaustive `match` dispatch (no `_ => {}` catch-alls). Model exclusive states as enums rather than parallel `Option`/`bool` flags that must stay in sync.
- **Load-time projection & cheap paint paths:** Project sector geometry and airport airspace once at load time (`AirportProjection`), build render items in `WorkspaceViewModel::project` rather than GPUI paint closures, cull off-screen fills, use `SharedString` for repeated UI labels, and gate `cx.notify()` in `shell/` on actual state or hover-ID changes.
- **Shared UI primitives & semantic styling:** Put colours in `ui/theme.rs`, shared buttons/shells/popovers/badges in `ui/widgets.rs`, and return semantic `UiTone` / `ActionButton` / typed cell models from `core/` so views never embed hex literals, editability guards, or string-sentinel checks.
- **Unified server pipelines & function size:** Route server commands through the shared lookup/broadcast/logging pipeline and start airborne/runway motions through `SessionRecord::start_motion`. Keep functions concise enough to satisfy `-D clippy::too_many_lines` without adding suppressions.

## Testing

Add only functional tests that verify observable ATC Trainer behavior. Trust third-party libraries to test their own behavior.

Use Rust's `#[test]` for synchronous cases and `#[tokio::test]` for async integration tests. Name tests for observable behavior, such as `reducer_applies_session_state_snapshot`. For HTTP or WebSocket changes, reuse the loopback `TestServer` and `TestClient` helpers and cover successful requests and relevant rejection cases.

## Commits and Pull Requests

Before creating a PR, you MUST load and run **`atc-pr-review`** (`.agents/skills/atc-pr-review/SKILL.md`) on the branch diff and pass its full verification gate.

Publish PR commits as GitHub-verified commits using **`gh-verified-commit`** (`.agents/skills/gh-verified-commit/SKILL.md`, GitHub GraphQL `createCommitOnBranch`) rather than pushing unsigned `--no-gpg-sign` commits.

Use short, action-led subjects such as “Add GPUI sector viewer.” Recent squash commits include the PR number. Write PR titles and descriptions in plain, human-readable language that stands on its own—avoid opaque internal labels, audit codes, or checklist numbers (such as “Pillar 7”, “Check A/B”, or “J44”) without explaining what actually changed. Explain the behavior change, link the related issue, and list the checks you ran. Show UI changes with screenshots or a short demo video. Keep demo media on a separate branch and link it from the PR. Include an `## Evidence` section only when the PR description contains screenshots.

## Agent skills

### Workflow skills

This repository uses **Matt Pocock skills** (`mattpocock/skills`) and **Superpowers skills** (`obra/superpowers`) extensively across design, planning, domain modeling, ticket slicing, debugging, TDD, and code review. Install them in your agent environment if they are not already available globally; the core coding/behavior and project review skills (`karpathy-guidelines`, `rust-best-practices`, `rust-async-patterns`, and `atc-pr-review`) are vendored directly in `.agents/skills/`.

### Session start

- **`karpathy-guidelines`** (`.agents/skills/karpathy-guidelines/SKILL.md`) is the **only** skill that MUST be loaded automatically on session start.
- Do **not** auto-load any other skill (including `using-superpowers`) on session start; load other skills only on demand when explicitly requested or clearly applicable to the active task.

### Issue tracker

Actionable work items are tracked in GitHub Issues (`Fly-Style/atc-trainer`) via the `gh` CLI using an **Epic → Story → Task** hierarchy; design specifications live in `docs/superpowers/specs/`. See `docs/agents/issue-tracker.md`.

### Triage labels

Uses `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, and `bug` (no `wontfix` label). See `docs/agents/triage-labels.md`.

### Domain docs

All domain context, terminology, and architectural decisions live in `docs/superpowers/specs/` (no `CONTEXT.md` and no ADR pattern / `docs/adr/`). See `docs/agents/domain.md`.
