---
name: atc-pr-review
description: Strict pre-PR Rust review for atc-trainer covering memory layout, serialization, dynamic allocations, Tokio concurrency, error handling, arbitrary-sector compatibility, Cargo dependencies, client architecture alignment, and structural ownership. Use before creating or updating a pull request, or when asked for a strict Rust audit or optimization pass.
---

# ATC Trainer Pre-PR Review

Run this review on every branch before creating a PR. Apply every rule to all changed Rust code and Cargo manifests, fix violations surgically, and pass the verification gate before opening the PR.

## Workflow

1. **Scope the diff**: Inspect `git diff` (and untracked files) against the base branch; list all modified crates and `Cargo.toml` files.
2. **Audit against the review checklist**: Check every modified file against all seven pillars below. Record each concrete violation with file and line.
3. **Apply surgical fixes**: Fix violations surgically. Preserve public contracts and existing decoder behavior, including when omitting fields from serialized payloads. Follow the functional testing rule in `AGENTS.md` when adding coverage.
4. **Pass the verification gate**: Run every command in the gate below; resolve all failures and warnings before creating the PR.
5. **Write a clear PR description and report the audit**: Write the PR title and body in plain, human-readable language that stands on its own—explain what changed, why, and any tradeoffs without unexplained shorthand or internal wave/audit labels (such as "Wave 1", "Cat 1", "Pillar 7", "Check A/B", or "J44"). Add an `## Audit` section to the PR body with one line per review category using its human-readable name (e.g., `**Structure & Ownership:**`, not bare numbers like `Pillar 7`): the finding and its fix, or `none`. Under Structure & Ownership, explicitly name any function that grew longer and any rule that now has a second copy.

## Review Checklist

### 1. Memory Primitives, Layout & Concurrency
- Check frequently allocated, cloned, or transmitted structs for avoidable padding. Group fields by alignment where it reduces padding, and compare `size_of` and `align_of` on a representative target. Preserve the compiler's default layout unless a layout contract requires an explicit representation.
- Store immutable shared identifiers as `Arc<str>` with `Borrow<str>` / `AsRef<str>` so clones are O(1) and map lookups accept `&str` without allocating.
- Wrap shared broadcast payloads in `Arc<T>` (`broadcast::Sender<Arc<ServerEvent>>`) to avoid per-subscriber deep clones.
- Use `RwLock` (not `Mutex`) for read-heavy shared maps (`TokenStore`, `SessionRegistry`) and maintain O(1) secondary indices instead of scanning inner locks.
- Box large enum variants (`ServerEvent`, `TrainerCommand`, `WorkspaceIntent`, `WorkspaceEffect`) to keep stack/channel footprints small while preserving flat serde wire formats.
- Release mutex guards before `.await`, logging, broadcasting, or acquiring another lock; use RAII `Drop` guards for connection/resource cleanup and `oneshot` for single-use cancellation.
- Cap worker threads explicitly on embedded Tokio runtimes (`host.rs`, `shell/mod.rs`).

### 2. Serialization, Dynamic Allocations & Hot Paths
- Review serialized structs field by field. Use `skip_serializing_if` or an equivalent omission rule for absent options, empty collections or strings, and default scalar values when existing readers restore the same value. Preserve required fields and patch distinctions between omitted fields, explicit nulls, and explicit values. Verify the application consuming the payload still receives the intended state.
- Use borrowed serialization envelopes (`OutgoingWsEnvelope`) and single-allocation prefixed IDs (`prefixed_id`, `String::with_capacity`) on outbound WebSocket paths.
- Reuse heap buffers with `.clone_from(...)` in state reducers and mutation hooks; cache static immutable fixtures (`OnceLock`) instead of rebuilding them per request.
- In `sector.rs`, parse linework/fills/labels via iterators (`next`/`nth`), `eq_ignore_ascii_case`, `Cow<'_, str>`, stack ASCII lookup buffers, and single-copy `String::from_utf8`; shrink loaded geometry `Vec`s with `.shrink_to_fit()`.
- In GPUI render and paint paths (`ui/`), hoist invariants (`font`, viewport bounds) out of loops, pre-size `Vec`/`String` buffers, prefer small linear-scanned `Vec` over `BTreeMap` for tiny style sets, cull off-screen geometry, and store UI strings as `SharedString`.

### 3. Async Safety & Error Handling
- Keep blocking disk/filesystem I/O off Tokio worker threads (e.g., bounded channel + background `BufWriter` in `SessionLog`).
- Ensure background Tokio tasks exit cleanly on cancellation, run-ID change, or `SessionStatus::Ended`.
- Eliminate `.unwrap()` and `.expect()` in production code (library and binary paths); handle lock poisoning via typed `Result` or `PoisonError::into_inner`.
- Use typed `thiserror` error enums with `#[from]` in library crates to preserve error chains without eager stringification; reserve plain error formatting/`ExitCode` for binaries.
- Prefer explicit imports (no wildcard imports), `const fn`, `#[must_use]`, `Copy`/`Eq` on small value types, and `#[expect(clippy::..., reason = "...")]` over `#[allow(...)]`.
- Put strings that the code compares (`==`, `!=`, `eq_ignore_ascii_case`, `starts_with`, `strip_prefix`, `match`, etc.) in named `const` strings. If the same display text appears twice, first look for duplicated logic and unify it; extract a shared `const` only when the logic is genuinely distinct.

### 4. Arbitrary-Sector Compatibility
- Verify `sector.rs`, `core/`, and scenario resolution remain FIR- and ICAO-agnostic (no UKBU-only assumptions).
- Preserve support for any `.isc` manifest path, multiple semicolon-separated `[INFO]` include roots, duplicate includes, all hemispheres/anti-meridian longitudes, long (>64B) or non-ASCII color names, and extra trailing columns.

### 5. Dependencies & Features
- Remove unused or duplicate entries across `[workspace.dependencies]`, `[dependencies]`, and `[dev-dependencies]`.
- Keep Cargo feature flags minimal (enable only features directly used; disable default features when serialization/macros/runtime extras are unused).
- Refresh `Cargo.lock` whenever `Cargo.toml` changes so `--locked` commands stay green.

### 6. Client Architecture Alignment (`atc-client`)
- When the diff touches `crates/atc-client/`, read `docs/superpowers/specs/client-architecture.md` and audit against its three-layer split (**Functional Core**, **Imperative GPUI Shell**, **Dumb GPUI Views**).
- **Functional Core purity**: Keep state transitions, role guards, protocol command construction (`TrainerCommand`/`StudentCommand`), hit-test arbitration, and view-model projections in pure Rust functions/types free of `gpui::Context`, `Window`, `App`, `Entity`, `IntoElement`, `tokio`, or I/O, covered by plain `#[test]` unit tests.
- **Thin GPUI Shell**: Confine GPUI `Entity` coordinators to bridging UI events/hit-tests to the core, executing returned effects (WS, HTTP, host, OS dialogs, clipboard), holding GPUI-only state (`FocusHandle`, `ScrollHandle`, `TextInput`, `canvas_bounds`, `TrafficLayout`, drag gestures), and calling `cx.notify()`.
- **Dumb Views**: Verify `Render` / `RenderOnce` views and inline GPUI closures (`.on_click`, `.on_mouse_down_out`, etc.) only render read-only view-model props and forward semantic intents/callbacks — never construct protocol commands, embed role/state-machine branching, mutate workflow state directly, or perform I/O.
- **Explicit state**: Use role and mode enums in `core/`. Keep network adapters in `transport/` and connect them to the core through effects in `shell/`.

### 7. Structure & Ownership
- **One owner**: Before adding a rule, formula, parser, or constant, search all crates for it. Reuse the existing one or move it to `atc-shared` — do not write a second copy, even with a comment like "matches the server". Every new domain rule or numeric threshold must also have a matching line in `docs/superpowers/specs/`.
- **Right place**: For each new `if` or `match` on domain state, verify its layer. Eligibility, display text, and mode decisions belong in `core/` (client) or the command's module (server), not in `shell/`, `ui/`, or dispatchers.
- **No growth of long functions**: Do not add lines to a function carrying `#[expect(clippy::too_many_lines)]`, and do not add new `#[expect(clippy::too_many_lines)]` attributes in production code. Extract the changed portion first, in its own commit.
- **One edit for one action**: Count the enums and `match` blocks a new command requires. If a single command needs more than one client action enum, unify them before adding the command.
- **No state that must agree**: Before adding an `Option` or `bool` to a state struct, list every field that must change with it. If any exist, model them as an enum or update them together in a single transition function.
- **No suffix wrappers**: Do not add `foo_with_x` next to `foo`. Update `foo` or pass a context struct (`#[expect(clippy::too_many_arguments)]` is a finding, not a fix).

## Verification Gate

Run both Clippy checks locally before creating or updating a PR:

```sh
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings -D clippy::perf
cargo clippy --workspace --lib --bins --all-features --locked -- -D clippy::unwrap_used -D clippy::redundant_clone -D clippy::needless_collect -D clippy::large_enum_variant -D clippy::too_many_lines
```

Before creating or updating the PR, complete the seven-pillar audit, fix concrete findings, add the `## Audit` section to the PR body, and pass both local Clippy checks. After pushing, `Lint (Linux)` runs the client-layer checks and Clippy, builds the workspace, and archives the compiled tests. `Test (Linux)` runs the tests from that archive after lint passes.
