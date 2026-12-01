---
name: atc-pr-review
description: Strict pre-PR Rust review for atc-trainer covering memory layout, serialization, dynamic allocations, Tokio concurrency, error handling, arbitrary-sector compatibility, and Cargo dependencies. Use before creating or updating a pull request, or when asked for a strict Rust audit or optimization pass.
---

# ATC Trainer Pre-PR Review

Run this review on every branch before creating a PR. Apply every rule to all changed Rust code and Cargo manifests, fix violations surgically, and pass the verification gate before opening the PR.

## Workflow

1. **Scope the diff**: Inspect `git diff` (and untracked files) against the base branch; list all modified crates and `Cargo.toml` files.
2. **Audit against the review checklist**: Check every modified file against all five pillars below. Record each concrete violation with file and line.
3. **Apply surgical fixes**: Fix violations surgically. Preserve public contracts and existing decoder behavior, including when omitting fields from serialized payloads. Add focused unit tests for any subtle invariant (wire compatibility, borrowed map lookup, arbitrary-sector edge cases).
4. **Pass the verification gate**: Run every command in the gate below; resolve all failures and warnings before creating the PR.

## Review Checklist

### 1. Memory Primitives, Layout & Concurrency
- Check frequently allocated, cloned, or transmitted structs for avoidable padding. Group fields by alignment where it reduces padding, and compare `size_of` and `align_of` on a representative target. Preserve the compiler's default layout unless a layout contract requires an explicit representation.
- Store immutable shared identifiers as `Arc<str>` with `Borrow<str>` / `AsRef<str>` so clones are O(1) and map lookups accept `&str` without allocating.
- Wrap shared broadcast payloads in `Arc<T>` (`broadcast::Sender<Arc<ServerEvent>>`) to avoid per-subscriber deep clones.
- Use `RwLock` (not `Mutex`) for read-heavy shared maps (`TokenStore`, `SessionRegistry`) and maintain O(1) secondary indices instead of scanning inner locks.
- Box large enum variants (`ServerEvent`, `TrainerCommand`, `AppCommand`) to keep stack/channel footprints small while preserving flat serde wire formats.
- Release mutex guards before `.await`, logging, broadcasting, or acquiring another lock; use RAII `Drop` guards for connection/resource cleanup and `oneshot` for single-use cancellation.
- Cap worker threads explicitly on embedded Tokio runtimes (`host.rs`, `sector_viewer.rs`).

### 2. Serialization, Dynamic Allocations & Hot Paths
- Review serialized structs field by field. Use `skip_serializing_if` or an equivalent omission rule for absent options, empty collections or strings, and default scalar values when existing readers restore the same value. Preserve required fields and patch distinctions between omitted fields, explicit nulls, and explicit values. Test compact output and round trips for omitted and populated fields.
- Use borrowed serialization envelopes (`OutgoingWsEnvelope`) and single-allocation prefixed IDs (`prefixed_id`, `String::with_capacity`) on outbound WebSocket paths.
- Reuse heap buffers with `.clone_from(...)` in state reducers and mutation hooks; cache static immutable fixtures (`OnceLock`) instead of rebuilding them per request.
- In `aurora.rs`, parse linework/fills/labels via iterators (`next`/`nth`), `eq_ignore_ascii_case`, `Cow<'_, str>`, stack ASCII lookup buffers, and single-copy `String::from_utf8`; shrink loaded geometry `Vec`s with `.shrink_to_fit()`.
- In GPUI render/paint paths (`sector_viewer.rs`), hoist invariants (`font`, viewport bounds) out of loops, pre-size `Vec`/`String` buffers, prefer small linear-scanned `Vec` over `BTreeMap` for tiny style sets, cull off-screen geometry, and store UI strings as `SharedString`.

### 3. Async Safety & Error Handling
- Keep blocking disk/filesystem I/O off Tokio worker threads (e.g., bounded channel + background `BufWriter` in `SessionLog`).
- Ensure background Tokio tasks exit cleanly on cancellation, run-ID change, or `SessionStatus::Ended`.
- Eliminate `.unwrap()` and `.expect()` in production code (library and binary paths); handle lock poisoning via typed `Result` or `PoisonError::into_inner`.
- Use typed `thiserror` error enums with `#[from]` in library crates to preserve error chains without eager stringification; reserve plain error formatting/`ExitCode` for binaries.
- Prefer explicit imports (no wildcard imports), `const fn`, `#[must_use]`, `Copy`/`Eq` on small value types, and `#[expect(clippy::..., reason = "...")]` over `#[allow(...)]`.

### 4. Arbitrary-Sector Compatibility
- Verify `aurora.rs`, `sector_viewer.rs`, and scenario resolution remain FIR- and ICAO-agnostic (no UKBU-only assumptions).
- Preserve support for any `.isc` manifest path, multiple semicolon-separated `[INFO]` include roots, duplicate includes, all hemispheres/anti-meridian longitudes, long (>64B) or non-ASCII color names, and extra trailing columns.

### 5. Dependencies & Features
- Remove unused or duplicate entries across `[workspace.dependencies]`, `[dependencies]`, and `[dev-dependencies]`.
- Keep Cargo feature flags minimal (enable only features directly used; disable default features when serialization/macros/runtime extras are unused).
- Refresh `Cargo.lock` whenever `Cargo.toml` changes so `--locked` commands stay green.

## Verification Gate

All four checks must pass with zero warnings before creating a PR:

```sh
cargo build --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::perf
cargo clippy --workspace --lib --bins --locked -- -D clippy::unwrap_used -D clippy::redundant_clone -D clippy::needless_collect -D clippy::large_enum_variant
cargo test --workspace --locked
```

Completion criterion: every modified file audited against all five pillars, all concrete findings fixed, and all four verification commands green (zero warnings, zero test failures).
