# Client Application Architecture (`atc-client`)

Date: 2026-12-04

Status: Baseline client architecture specification for `crates/atc-client`, expanding [design-doc.md](./design-doc.md) Section 3 (`GPUI interface` responsibility).

Visual overview: ![atc-client Architecture](./client-architecture.png)

---

## 1. Purpose and Scope

This document defines the separation-of-concerns architecture for the native GPUI desktop client (`crates/atc-client`).

As the client expands across implementation phases — Phase 3 ground route picking and Path & Control overlay, Phase 4 student marks and departure and arrival lists, Phase 5 tower and airborne controls, Phase 6 co-instructor workflows, Phases 7–8 approach/area controls, and Phase 9 movement replay ([design-doc.md §8](./design-doc.md#L195-L211)) — keeping interaction logic, network orchestration, and GPUI rendering inside one monolithic view struct does not scale cleanly and makes workflow rules hard to test.

The client adopts a **three-layer hybrid architecture**:

1. **Functional Core** — pure Rust state machines, role rules, and view-model projections.
2. **Imperative GPUI Shell** — thin GPUI `Entity` coordinator / domain stores bridging the core to GPUI and Tokio.
3. **Dumb GPUI Views** — `Render` / `RenderOnce` components and canvas painters that only render read-only props and forward user intents.

---

## 2. Three-Layer Architecture

```mermaid
flowchart TB
    subgraph Views["Layer 3 · Dumb GPUI Views (Render / RenderOnce)"]
        MapView["MapCanvasView"]
        PushbackUI["PushbackPicker"]
        MenuUI["AircraftContextMenu"]
        Panels["Toolbar / JoinScreen / Route Overlay / Dep-Arr Lists"]
    end

    subgraph Shell["Layer 2 · Imperative GPUI Shell (Thin Entity Coordinator / Stores)"]
        Coord["WorkspaceController / Domain Entity Stores\n• Owns Core + Tokio / WS / Host handles\n• Executes Effects (WS, HTTP, Host, File Picker, Clipboard)\n• Holds GPUI-only state (Focus, Scroll, TextInput, CanvasBounds, Hit-Test Cache)"]
    end

    subgraph Core["Layer 1 · Functional Core (Pure Rust — zero gpui::Context / tokio)"]
        Session["Session & Role Model\n(Instructor | CoInstructor | Student)"]
        Workflows["Interaction State Machines\n(Pushback, ContextMenu, RoutePick, StudentMarks)"]
        Projections["Pure View-Model Projections\n(MenuRows, TrafficRenderItem, Popover Props)"]
    end

    Views -->|"Semantic Intent / Callback"| Shell
    Shell -->|"update(intent) -> Vec<Effect>"| Core
    Core -->|"Effects + Read-Only View-Model"| Shell
    Shell -->|"Read-Only Props"| Views
```

### Layer 1 — Functional Core (Pure Rust)

- **Owns:**
  - **Session & role model**: loaded sector/airport selection, `CachedSession` event reduction, scenario state, and explicit role state (`Instructor`, `CoInstructor`, `Student`) represented via algebraic enums rather than scattered `is_student: bool` checks.
  - **Interaction state machines**: multi-step workflows (pushback anchor/heading picking and outside-click arbitration, aircraft context menu action resolution, taxi route draft/live editing, student mark editing, artificial-neighbor transfers) and camera math (`SectorCamera`), plus local label-offset rules.
  - **Pure view-model projections**: deterministic read-only structs and helpers for the UI (e.g., `TrafficRenderItem`, `menu_rows`, popover/menu layout bounds, anchor marker styles, status-bar prompts).
  - **Effect outputs**: plain Rust data describing side effects (`TrainerCommand`, `StudentCommand`, session/host/WebSocket/file-picker/clipboard intents) returned to the caller instead of executing I/O directly.
- **Strict boundary:**
  - Never imports or accepts `gpui::Context`, `gpui::Window`, `gpui::App`, `gpui::Entity`, `IntoElement`, `Render`, `tokio` runtime/spawning, or OS/network I/O.
  - Small value types from `gpui` (`Point<Pixels>`, `Bounds<Pixels>`, `Size<Pixels>`, `SharedString`) are acceptable in pure layout and view-model helpers to avoid conversion churn; core domain/protocol state machines should prefer plain Rust and `atc_shared` types.
- **Verification:**
  - Tested directly with fast, deterministic `#[test]` unit tests covering full multi-step workflows, role guards, invalid transitions, and viewport/layout edge cases without opening a GPUI window or starting a server.

### Layer 2 — Imperative GPUI Shell (Thin `Entity` Coordinator / Stores)

- **Owns:**
  - Holding the Functional Core state alongside live runtime handles (`WsHandle`, `Task`, `tokio::runtime::Handle`, `HostInfo`).
  - Translating UI callbacks, keyboard shortcuts, and hit-test resolutions into semantic Core calls, executing returned `Effect`s (sending WebSocket frames, running HTTP/host tasks, opening file dialogs, writing to the clipboard), feeding `ServerEvent`s and async results back into the Core, and calling `cx.notify()`.
  - GPUI-only mechanical state that does not belong in the pure core:
    - Widget handles (`FocusHandle`, `ScrollHandle`, `Entity<TextInput>`).
    - Paint-time geometry and hit-test caches (`canvas_bounds`, `TrafficLayout`).
    - High-frequency pointer drag gestures (`map_press`, `label_drag`).
- **Scaling to multi-panel UI:**
  - As panels grow (Path & Control overlay, Departure/Arrival lists, Replay controls), split the shell into focused GPUI `Entity` stores (for example `Entity<SessionStore>`, `Entity<MapController>`) observed by sub-views via `cx.observe` / `cx.subscribe` / `EventEmitter`, while keeping all domain rules and state transitions in Layer 1 rather than inside `cx: &mut Context<Self>` methods.

### Layer 3 — Dumb GPUI Views (`Render` / `RenderOnce` & Canvas Painters)

- **Owns:**
  - Declarative GPUI element trees (`div()`, styling, typography, layout), canvas painting (`paint_airport`, `paint_aircraft`, anchor and route overlays), and forwarding raw GPUI input events to semantic callbacks or shell intents.
- **Strict boundary:**
  - Consumes only read-only view-model/props data and callbacks.
  - Never constructs `TrainerCommand` or `StudentCommand`.
  - Never embeds role authorization guards (`if self.student.is_some()`), workflow state-machine transitions, or hit-test arbitration inside inline `.on_click` / `.on_mouse_down_out` / `render` closures.
  - Never performs network, filesystem, or host-lifecycle I/O.

---

## 3. Dependency Direction & Data Flow

Dependencies strictly point inward toward the Functional Core:

| Layer | May depend on | Must not depend on |
| --- | --- | --- |
| **Layer 3 (Views)** | View-model/props types, GPUI rendering primitives, callback/intent types | Core state mutation internals, `WsHandle`, `HttpClient`, `host::spawn`, `TrainerCommand` / `StudentCommand` construction |
| **Layer 2 (Shell)** | Layer 1 (Core), GPUI `Entity`/`Context`/`Window`, `tokio`, `transport`, `host` | — (composition root for client runtime) |
| **Layer 1 (Core)** | `atc_shared`, `sector`, pure value types | Layer 2 (Shell), Layer 3 (Views), `gpui::Context`/`Window`/`App`/`Entity`/`Render`, `tokio`, network/OS I/O |

Control flow is unidirectional:

1. A **View** captures a GPUI event and emits a semantic intent / callback to the **Shell**.
2. The **Shell** resolves any GPUI-local context (such as `TrafficLayout` hit-test or `canvas_bounds`) and calls a pure **Core** transition.
3. The **Core** mutates its pure state and returns explicit **Effect**s (or a typed outcome enum).
4. The **Shell** executes any **Effect**s asynchronously/imperatively and calls `cx.notify()`.
5. **Views** re-render from fresh read-only **View-Model** projections computed by the **Core**.

---

## 4. Reference Feature Split

Each interactive client feature follows the same split across layers:

| Feature | Layer 1 (Functional Core) | Layer 2 (Thin GPUI Shell) | Layer 3 (Dumb View) |
| --- | --- | --- | --- |
| **Pushback picking** (`pushback`) | `PushbackTarget`, `pick_anchor() -> Outcome`, `choose_heading() -> Option<TrainerCommand>`, `outside_click(in_map, button, hit_anchor) -> OutsideClickAction`, `popover_view_model() -> Option<PushbackPopoverProps>` | Resolves `pushback_anchor_at(cursor)` via `canvas_bounds` & `camera`, calls Core, dispatches `TrainerCommand`, calls `cx.stop_propagation()` / `cx.notify()` | `PushbackPicker`: renders header + heading buttons from `PushbackPopoverProps`, forwards heading click and outside click |
| **Aircraft context menu** (`context_menu`) | `MenuAction`, `MenuRow`, `menu_rows(&PhysicalAircraftState)`, `apply_menu_action() -> MenuOutcome` (mode transition or `TrainerCommand`), `context_menu_view_model()` | Opens menu on hit-tested aircraft, calls Core on row click, executes returned `TrainerCommand`, notifies view | `AircraftContextMenu`: renders header + enabled/disabled rows from `ContextMenuProps`, forwards row click / dismiss |
| **Ground route picking & editing** *(Phase 3)* | Route draft/live-edit state machine, anchor validation (`TAXI`), `SetGroundRoute` / `Move` / `Stop` command generation, shared corner-fillet polyline & Path & Control view-model | Translates map clicks & overlay buttons to Core intents, sends WS commands | Route canvas overlay + Path & Control overlay box rendering read-only waypoints and action buttons |
| **Student marks & Dep/Arr lists** *(Phase 4)* | Student label-control & informational-status transitions (`StudentCommand`), transfer actions, sorted/filtered `ListCell` & `FlightPlanField` view-models (`core/lists.rs`, `core/flight_plan.rs`, `core/student/`) | Bridges cell clicks/inputs to `UserIntent::List`, dispatches `StudentCommand` over WS | Shared traffic-list overlay (`traffic_lists.rs`), flight plan strip, and student context menu |
| **Runway operations** *(Phase 5)* | Shared `TORA`/`TDZ` takeoff, landing, go-around, and rejected-takeoff rules (`atc-shared/src/rules.rs`), landing-pick interaction state machine, `ApproachGate` geometry (`core/instructor/runway.rs`, `core/map/approach_gate.rs`) | Delegates map clicks/hover via `core/pointer.rs`, dispatches `Takeoff` / `Land` / `TriggerGoAround` / `TriggerRejectedTakeoff` | Runway action buttons in `control_panel.rs` / `context_menu.rs`, `TDZ` anchor highlighting, and 10 NM approach-gate painter |
| **VFR traffic patterns** *(Phase 5)* | Pattern eligibility, dead-side `BASE-TO-FINAL` join guard, tactical maneuver command builders, and published/fallback circuit geometry (`core/instructor/pattern.rs`, `core/map/pattern_overlay.rs`) | Dispatches pattern commands (`TakeoffIntoPattern`, `JoinTrafficPattern`, `Extend*`, `OrbitPattern`, `ResumePattern`, `DepartTrafficPattern`) | Pattern section in `control_panel.rs`, `ARPT` airspace dropdown, and circuit overlay painter (`ui/map/pattern.rs`) |
| **Airborne vectoring** *(Phase 5)* | Heading/altitude/speed/orbit validation, inline numeric editors, live cursor vector geometry, turn-sweep and badge positioning (`core/instructor/vectoring.rs`, `core/pointer.rs`) | Bridges pointer/Ctrl-hold/keyboard events through `core/pointer.rs` & `core/workspace/keys.rs`, dispatches `AssignHeading` / `AssignAltitude` / `AssignSpeed` / `OrbitPattern` | Heading vector canvas painter (`ui/map/vector.rs`), cursor readout badge, and airborne controls in `control_panel.rs` |

---

## 5. Client Modules

| Module | Responsibility |
| --- | --- |
| `sector.rs` and `sector/` | Local sector, airport geometry, anchor, and scenario resolution |
| `core/` | Workspace state, roles, feature interactions (`instructor/`, `student/`), map geometry, pure pointer arbitration (`pointer.rs`), and split view models (`view_model/{mod,toolbar,map,overlays}.rs`) |
| `shell/` | Thin GPUI controller (`controller.rs`), effect execution (`effects.rs`), and hover/focus/input handles |
| `ui/` | Shared theme (`theme.rs`), reusable overlay widgets (`widgets.rs`), dumb views, and canvas painters |
| `transport/` | HTTP admission and WebSocket connections |
| `host.rs` | Embedded session server |

Run these checks from the repository root. Each search should return zero matches.

```sh
rg 'gpui::.*(Context|Window|App|Entity|IntoElement|Render|Element|Task|FocusHandle|ScrollHandle|div|canvas)' crates/atc-client/src/core/
rg '\b(tokio|reqwest|tokio_tungstenite|axum|atc_server|std::net|std::env|crate::host|crate::transport|crate::shell|crate::ui)\b' crates/atc-client/src/core/
rg '\b(TrainerCommand|StudentCommand|WsHandle|WsCommandSender|HttpClient|crate::host|crate::transport|crate::shell|tokio::)\b' crates/atc-client/src/ui/
rg '\b(is_student|self\.student\.is_some)\b' crates/atc-client/src/
```

---

## 6. Architecture Compliance Checklist

Use these verifiable rules when designing or reviewing changes to `crates/atc-client/`:

1. **Core purity:** New or refactored state machines, role guards, command builders, hit-test arbitration rules, and view-model projections take no `gpui::Context`, `Window`, `App`, `Entity`, `IntoElement`, or `tokio` handles, and are covered by plain `#[test]` unit tests.
2. **Explicit state over boolean flags:** Role capabilities and interaction modes are modeled with enums (e.g., role-specific interaction state) rather than adding scattered `is_student` / `self.student.is_some()` branches across views and handlers.
3. **Thin shell discipline:** GPUI `Entity` methods only bridge events/hit-tests to Core, execute returned effects, manage GPUI-only handles (`FocusHandle`, `ScrollHandle`, `TextInput`, `canvas_bounds`, `TrafficLayout`, drag gestures), and notify views.
4. **Dumb view discipline:** `Render` / `RenderOnce` views and inline GPUI closures (`.on_click`, `.on_mouse_down_out`, etc.) only render read-only props and forward semantic intents — no `TrainerCommand` / `StudentCommand` construction, no workflow state mutation, and no network/file I/O.
5. **Single client architecture:** Avoid introducing parallel unused state/command layers alongside live client code; evolve or retire legacy `src/core/` scaffolding intentionally.
