# Optikos Technical Specification (v1.0)

> **Document Status: Living Architecture Specification (Pre-`v1.0.0`)**  
> This document defines the target architecture, wire contracts, and design invariants for **Optikos**. While core
> design principles are fixed, specific data structures, CLI flags, C-ABI signatures, performance budgets, and
> implementation milestones remain **subject to change** during active `v0.x` development prior to the `v1.0.0` stability
> freeze.

Optikos is a universal, cross-platform operating system accessibility perception and deterministic actuation engine
written in Rust. It extracts normalized, WAI-ARIA-aligned semantic UI trees directly from native OS accessibility APIs
(Windows UI Automation, Linux AT-SPI2, and macOS Accessibility) and executes reliable, zero-vision UI
interactions—bridging autonomous AI agents, screen-reader workflows, and deterministic desktop automation through a
unified core, C-ABI, CLI, and Model Context Protocol (MCP) server.

## 1. Purpose, Scope & Design Philosophy

### 1.1 Problem Statement & Target Use Cases

Modern desktop automation and AI computer-use agents suffer from two structural bottlenecks:

1. **Fragmented OS Accessibility APIs:** Windows (`IUIAutomation`), Linux (`AT-SPI2`), and macOS (`AXUIElement`) expose
   incompatible object models, threading constraints, role taxonomies, and IPC mechanisms. Writing cross-platform
   automation requires maintaining three separate codebases with divergent behavior.
2. **Latency and Fragility of Vision-Only Loops:** Relying on continuous screen capture, OCR, and multimodal vision
   models to locate buttons and text fields introduces multi-second latency, high token consumption, coordinate drift
   across DPI scalings, and failure on occluded or offscreen UI state.

Optikos solves both problems by providing a single, memory-safe Rust engine that reads native OS accessibility trees
directly and executes semantic UI actions deterministically—falling back to synthesized hardware input only when an
application lacks semantic action patterns.

**Primary Target Use Cases:**

* **Autonomous AI Computer-Use Agents:** Low-latency, token-efficient desktop perception and reliable tool execution via
  the built-in Model Context Protocol (MCP) server or native bindings.
* **Universal Screen-Reader & Assistive Runtime:** High-speed, cross-OS semantic tree extraction, focus tracking, and
  text inspection with built-in credential redaction.
* **Deterministic Desktop & Enterprise UI Automation:** Cross-platform end-to-end testing and workflow orchestration
  using stable element hashes rather than brittle pixel coordinates.
* **Multi-Language Systems Integration:** Embedding native OS perception and control into Python, C#, Node.js, or C/C++
  applications through a zero-overhead C-ABI shared library.

### 1.2 Core Engineering Invariants

Every crate, data structure, and platform driver in Optikos MUST uphold six non-negotiable invariants:

1. **Zero-OS-Dependency Core (`optikos-core`):** The core crate must compile cleanly on any Rust target without linking
   against Win32, COM, D-Bus, or Cocoa/CoreFoundation libraries. All platform-specific types remain strictly
   encapsulated inside `optikos-win`, `optikos-linux`, and `optikos-mac`.
2. **Semantic-First, Hardware-Fallback Execution:** Actuation must always attempt native semantic patterns
   (`InvokePattern`, `ValuePattern`, `AXPress`, AT-SPI2 `DoAction`) first because they work without moving the user's
   cursor, succeed on background windows, and avoid focus races. Synthesized mouse/keyboard events (`SendInput`,
   `CGEvent`, `evdev`) are invoked only when a control lacks semantic patterns or when explicitly requested.
3. **Bounded Latency & Anti-Deadlock Isolation:** Third-party desktop applications frequently freeze or block their UI
   threads. Every cross-process accessibility IPC call (COM, D-Bus, AX) must enforce strict per-call timeouts so a hung
   external window never deadlocks or stalls the Optikos engine.
4. **Credential Redaction at Extraction:** Password and sensitive input fields (`IsPassword`, `AXSecureTextField`,
   `PASSWORD_TEXT`) must have their values scrubbed to `"[REDACTED]"` at the driver boundary before any `UiNode` enters
   the core tree, serializer, log stream, or LLM context.
5. **Deterministic Addressing:** Every extracted `UiNode` receives both an ephemeral session ref (`@1`, `@2`) for
   single-turn token efficiency and a deterministic 64-bit `stable_hash` derived from structural invariants so controls
   can be re-located across UI re-renders.
6. **Memory-Safe C-ABI Boundary:** All types exposed across `optikos-ffi` must use explicit ownership, opaque handles or
   `#[repr(C)]` layouts, panic-catching FFI guards (`catch_unwind`), and paired destructor functions so foreign callers
   never trigger undefined behavior.

### 1.3 Non-Goals & Architectural Boundaries

To keep Optikos lean, fast, and focused on its core mission, the following capabilities are explicitly outside the scope
of the core engine:

* **No Bundled Vision/VLM Inference Models:** Optikos does not ship neural network weights, vision-language models, or
  heavy GPU inference runtimes. While it provides bounding boxes and Set-of-Mark overlay hooks for external multimodal
  pipelines, perception inside Optikos remains strictly native-accessibility-first.
* **No Embedded LLM Agent Loop or Prompt Orchestration:** Optikos is a deterministic sensory-motor engine—not an agent
  framework. It exposes clean tool schemas via CLI, Rust API, C-ABI, and MCP, leaving planning, memory, and LLM API
  calls to the host application.
* **No Application-Side UI Provider / Toolkit Hosting:** Optikos *consumes* and *controls* external OS accessibility
  trees (like a screen reader or automation controller). It does not replace UI toolkit providers like AccessKit or
  Qt/GTK accessibility bridges inside target applications.
* **No Kernel-Mode Drivers or Bypassing OS Security Boundaries:** Optikos operates strictly through documented
  user-space OS APIs (`IUIAutomation`, `AT-SPI2`, `AXUIElement`, `SendInput`, `CGEvent`). It does not install kernel
  drivers, inject unsigned DLLs into protected processes, or circumvent OS privilege boundaries (such as Windows UAC or
  macOS TCC prompts).
* **No Built-In Distributed Cluster Orchestration:** Optikos targets single-host OS execution with minimal resource
  overhead. Distributed fleet scheduling, remote VM provisioning, and multi-machine orchestration belong in external
  infrastructure layers built on top of Optikos.

## 2. System Architecture & Crate Topology

### 2.1 Workspace Layout & Crate Responsibilities

Optikos is organized as a Cargo workspace containing six specialized crates under `crates/`, enforcing strict separation
between pure domain logic, OS-specific accessibility drivers, C-ABI bindings, and end-user interfaces:

| Crate               | Path                   | Artifact Type                 | Primary Responsibility                                                                                                                                                                                                              |
|:--------------------|:-----------------------|:------------------------------|:------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| **`optikos-core`**  | `crates/optikos-core`  | `rlib`                        | Platform-agnostic semantic schema (`Role`, `Capabilities`, `UiNode`, `UiSnapshot`), `Action` definitions, `AccessibilityDriver` trait, tree pruning, `stable_hash`, delta diffing, policy guardrails, and compact/JSON serializers. |
| **`optikos-win`**   | `crates/optikos-win`   | `rlib`                        | Windows backend implementing `IUIAutomation` COM tree traversal, browser/Electron accessibility activation, DPI scaling, native UIA patterns, and Win32 `SendInput` fallbacks.                                                      |
| **`optikos-linux`** | `crates/optikos-linux` | `rlib`                        | Linux backend implementing `AT-SPI2` perception and actuation over pure-Rust `zbus` D-Bus IPC, plus X11/Wayland input synthesis fallbacks.                                                                                          |
| **`optikos-mac`**   | `crates/optikos-mac`   | `rlib`                        | macOS backend implementing `AXUIElement` Accessibility traversal, `AXIsProcessTrusted` permission diagnostics, and `CGEvent` hardware input injection.                                                                              |
| **`optikos-ffi`**   | `crates/optikos-ffi`   | `cdylib`, `staticlib`, `rlib` | Zero-overhead C-ABI boundary (`extern "C"`), panic-safe handle management, and automated `include/optikos.h` generation via `cbindgen` for Python, C#, Node.js, and C/C++ consumers.                                                |
| **`optikos-cli`**   | `crates/optikos-cli`   | `bin` (`optikos`)             | Single-binary command-line tool (`snapshot`, `act`, `query`, `inspect`, `doctor`) and native Model Context Protocol (`mcp`) server over `stdio` and `SSE`.                                                                          |

### 2.2 Dependency Graph & Compilation Isolation

To preserve fast incremental compilation, clean cross-compilation, and strict isolation of platform-native SDKs,
workspace dependencies are governed by a directed acyclic graph (DAG) with target-conditional linking:

```text
                       ┌──────────────────┐
                       │   optikos-core   │  (Zero OS dependencies)
                       └────────┬─────────┘
             ┌──────────────────┼──────────────────┐
             ▼                  ▼                  ▼
    ┌─────────────────┐┌─────────────────┐┌─────────────────┐
    │   optikos-win   ││  optikos-linux  ││   optikos-mac   │
    │ [cfg(windows)]  ││  [cfg(linux)]   ││  [cfg(macos)]   │
    └────────┬────────┘└────────┬────────┘└────────┬────────┘
             └──────────────────┼──────────────────┘
                                ▼
                   ┌─────────────────────────┐
                   │   Platform Dispatcher   │
                   └────────────┬────────────┘
                     ┌──────────┴──────────┐
                     ▼                     ▼
            ┌─────────────────┐   ┌─────────────────┐
            │   optikos-ffi   │   │   optikos-cli   │
            └─────────────────┘   └─────────────────┘
```

**Isolation Rules:**

* **Unidirectional Core Dependency:** `optikos-core` depends only on pure-Rust, platform-neutral libraries (`serde`,
  `thiserror`, `bitflags`, `xxhash-rust`). It never imports `optikos-win`, `optikos-linux`, or `optikos-mac`.
* **No Cross-Driver Dependencies:** Platform driver crates (`optikos-win`, `optikos-linux`, `optikos-mac`) depend
  exclusively on `optikos-core` and their own native OS bindings (`windows`, `zbus`, `objc2` / `core-foundation`).
  Drivers never depend on one another.
* **Target-Gated Linking (`[target.'cfg(...)'.dependencies]`):** Consumer crates (`optikos-cli` and `optikos-ffi`) link
  only the active target OS driver via Cargo `cfg(...)` tables, preventing Windows COM headers or macOS frameworks from
  polluting builds on other operating systems.
* **Centralized Version Resolution:** Shared crate versions are pinned in `[workspace.dependencies]` at the workspace
  root and inherited via `workspace = true`, eliminating duplicate dependency compilation and version skew across the
  six crates.

### 2.3 Core Driver Abstraction & Runtime Dispatch

All platform drivers implement a unified abstract driver interface defined in `optikos-core`, enabling `optikos-cli`,
`optikos-ffi`, and automated replay tests to operate identically across operating systems.

**Abstract Driver Contract:**

* **Permission Diagnostics (`check_permissions`):** Verifies OS-level accessibility permissions and bus/COM readiness,
  returning a structured capability and diagnostic report.
* **Snapshot Capture (`capture_snapshot`):** Traverses and extracts a normalized semantic UI tree filtered by target
  scope, depth bounds, and pruning rules.
* **Lazy Node Querying (`query_nodes`):** Evaluates semantic selector predicates directly during live OS tree traversal
  to avoid materializing irrelevant subtrees.
* **Action Execution (`execute_action`):** Dispatches a semantic pattern invocation or hardware fallback action against
  a resolved element target and returns an execution outcome.
* **Z-Order Hit-Testing (`hit_test`):** Resolves the topmost exposed UI element at physical screen coordinates `(x, y)`
  to detect modal or window occlusion.
* **Event Subscription (`subscribe_events`):** Opens a filtered stream of native OS accessibility events (focus changes,
  tree structure mutations, property updates, window lifecycle).

**Runtime Dispatch & Lifecycle:**

* **Compile-Time Backend Selection:** A platform dispatcher resolves the active OS driver at compile time using target
  conditional compilation, returning a polymorphic driver handle without dynamic plugin loading overhead.
* **Thread-Affinity Management:** Because Windows UI Automation (`COM STA/MTA`) and macOS `AXUIElement` impose strict
  thread-safety and run-loop rules, each driver encapsulates a dedicated background worker thread or apartment-safe
  handle pool, allowing callers to invoke driver operations safely from async runtimes or multi-threaded FFI hosts.
* **Mock & Replay Testability:** Because higher layers interact strictly through the abstract driver contract,
  `optikos-core` provides a deterministic mock driver capable of replaying recorded snapshot traces in headless CI
  environments without a live graphical display server.

## 3. Core Semantic Data Model

### 3.1 Normalized Semantic Roles (`Role` Taxonomy)

Optikos maps disparate OS control types (Windows `UIA_ControlTypeIds`, Linux `AtspiRole`, and macOS `AXRole`/
`AXSubrole`) into a closed, WAI-ARIA-aligned semantic role taxonomy. Every extracted `UiNode` carries exactly one
canonical role, preventing platform-specific role proliferation in downstream consumers.

| Category                   | Canonical Roles                                                                                                     | OS Mapping Summary (UIA / AT-SPI2 / AX)                                                                                                                                                                                                                              |
|:---------------------------|:--------------------------------------------------------------------------------------------------------------------|:---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| **Top-Level & Containers** | `Window`, `Dialog`, `Pane`, `Group`, `Region`, `ToolBar`, `StatusBar`, `ScrollArea`, `SplitPane`                    | `Window`, `Pane`, `Group`, `ToolBar`, `StatusBar` / `ROLE_FRAME`, `ROLE_DIALOG`, `ROLE_PANEL`, `ROLE_FILLER` / `AXWindow`, `AXSheet`, `AXGroup`, `AXToolbar`, `AXScrollArea`                                                                                         |
| **Command & Navigation**   | `Button`, `ToggleButton`, `SplitButton`, `Link`, `MenuBar`, `Menu`, `MenuItem`, `MenuItemCheckBox`, `MenuItemRadio` | `Button`, `SplitButton`, `Hyperlink`, `MenuBar`, `Menu`, `MenuItem` / `ROLE_PUSH_BUTTON`, `ROLE_TOGGLE_BUTTON`, `ROLE_LINK`, `ROLE_MENU_ITEM` / `AXButton`, `AXLink`, `AXMenuBar`, `AXMenu`, `AXMenuItem`                                                            |
| **Text & Data Entry**      | `TextField`, `TextArea`, `SearchBox`, `ComboBox`, `SpinButton`                                                      | `Edit`, `ComboBox`, `Spinner` / `ROLE_ENTRY`, `ROLE_PASSWORD_TEXT`, `ROLE_TEXT`, `ROLE_COMBO_BOX`, `ROLE_SPIN_BUTTON` / `AXTextField`, `AXTextArea`, `AXSearchField`, `AXComboBox`, `AXIncrementor`                                                                  |
| **Selection & Toggles**    | `CheckBox`, `RadioButton`, `Switch`, `List`, `ListItem`, `TabList`, `Tab`, `TabPanel`                               | `CheckBox`, `RadioButton`, `List`, `ListItem`, `Tab`, `TabItem` / `ROLE_CHECK_BOX`, `ROLE_RADIO_BUTTON`, `ROLE_LIST`, `ROLE_LIST_ITEM`, `ROLE_PAGE_TAB_LIST`, `ROLE_PAGE_TAB` / `AXCheckBox`, `AXRadioButton`, `AXList`, `AXTabGroup`, `AXRadioButton` (tab subrole) |
| **Hierarchical & Tabular** | `Tree`, `TreeItem`, `Table`, `Grid`, `Row`, `ColumnHeader`, `RowHeader`, `Cell`                                     | `Tree`, `TreeItem`, `Table`, `DataGrid`, `DataItem`, `HeaderItem` / `ROLE_TREE`, `ROLE_TREE_ITEM`, `ROLE_TABLE`, `ROLE_TABLE_ROW`, `ROLE_TABLE_CELL` / `AXOutline`, `AXRow`, `AXTable`, `AXGrid`, `AXColumn`, `AXCell`                                               |
| **Range & Feedback**       | `Slider`, `ProgressBar`, `ScrollBar`, `ToolTip`, `Alert`, `Banner`                                                  | `Slider`, `ProgressBar`, `ScrollBar`, `ToolTip` / `ROLE_SLIDER`, `ROLE_PROGRESS_BAR`, `ROLE_SCROLL_BAR`, `ROLE_TOOL_TIP`, `ROLE_ALERT` / `AXSlider`, `AXProgressIndicator`, `AXScrollBar`, `AXHelpTag`                                                               |
| **Content & Media**        | `Document`, `Heading`, `Label`, `Image`, `Canvas`, `Separator`, `Unknown`                                           | `Document`, `Text`, `Image`, `Separator`, `Custom` / `ROLE_DOCUMENT_WEB`, `ROLE_HEADING`, `ROLE_LABEL`, `ROLE_IMAGE`, `ROLE_CANVAS`, `ROLE_SEPARATOR` / `AXWebArea`, `AXHeading`, `AXStaticText`, `AXImage`, `AXSplitter`, `AXUnknown`                               |

**Normalization Rules:**

* **Subrole Disambiguation:** Where native OS APIs use coarse roles with subroles (such as macOS `AXRadioButton` inside
  an `AXTabGroup`, or Windows `Edit` with `IsPassword` enabled), drivers must resolve the most specific canonical role
  (`Tab`) and capability flag (`PASSWORD`) during extraction.
* **Lossless Fallback (`Unknown`):** Unrecognized custom toolkit controls map to `Role::Unknown` while preserving their
  raw OS control type and class name in platform metadata so queries and actions remain functional.

### 3.2 Capability & State Bitmask (`Capabilities`)

Rather than scattering dozens of boolean fields across every `UiNode`, Optikos packs all supported interaction patterns
and runtime visibility states into a compact, zero-allocation **32-bit unsigned bitmask (`u32`)**. This enables O(1)
bitwise filtering during tree traversal, compact JSON/C-ABI transfer, and immediate action-routing validation.

| Bit           | Flag Name       | Category  | Meaning & Extraction Semantics                                                                                        |
|:--------------|:----------------|:----------|:----------------------------------------------------------------------------------------------------------------------|
| `1 << 0`      | `CLICKABLE`     | Action    | Control supports direct invocation (`InvokePattern`, `AXPress`, AT-SPI2 `click`/`press`).                             |
| `1 << 1`      | `EDITABLE`      | Action    | Control accepts programmatic text or value assignment (`ValuePattern`, `AXValue` settable, editable `TextInterface`). |
| `1 << 2`      | `TOGGLEABLE`    | Action    | Control maintains a binary or tri-state toggle (`TogglePattern`, checkbox/switch state).                              |
| `1 << 3`      | `SELECTABLE`    | Action    | Control can be selected within a container (`SelectionItemPattern`, tab, radio button, list row).                     |
| `1 << 4`      | `EXPANDABLE`    | Action    | Control can expand or collapse child items (`ExpandCollapsePattern`, dropdown, tree node, menu).                      |
| `1 << 5`      | `SCROLLABLE`    | Action    | Container supports viewport scrolling (`ScrollPattern`, `AXScrollArea`) or `ScrollIntoView`.                          |
| `1 << 6`      | `FOCUSABLE`     | Action    | Control can receive keyboard focus (`IsKeyboardFocusable`, `AXFocused` settable).                                     |
| `1 << 7`      | `RANGE_VALUE`   | Action    | Control exposes a bounded numeric value (`RangeValuePattern`, slider, spin button, progress bar).                     |
| `1 << 8`      | `VIRTUALIZED`   | Structure | Control is a virtualized container or unrealized item placeholder (`ItemContainerPattern`, `VirtualizedItemPattern`). |
| `1 << 9`      | `FOCUSED`       | State     | Control currently holds active keyboard focus.                                                                        |
| `1 << 10`     | `SELECTED`      | State     | Control is currently marked as selected in its parent group or list.                                                  |
| `1 << 11`     | `CHECKED`       | State     | Control is currently toggled on/checked (for tri-state controls, paired with `INDETERMINATE`).                        |
| `1 << 12`     | `INDETERMINATE` | State     | Tri-state toggle control is in a mixed/indeterminate state.                                                           |
| `1 << 13`     | `EXPANDED`      | State     | Expandable control is currently open/expanded.                                                                        |
| `1 << 14`     | `DISABLED`      | State     | Control is greyed out / non-interactive (`!IsEnabled`, `AXEnabled == false`, `!STATE_ENABLED`).                       |
| `1 << 15`     | `READONLY`      | State     | Editable-shaped control is locked against user modification (`IsReadOnly`).                                           |
| `1 << 16`     | `PASSWORD`      | Security  | Control masks sensitive credential input (`IsPassword`, `AXSecureTextField`, `ROLE_PASSWORD_TEXT`).                   |
| `1 << 17`     | `OFFSCREEN`     | Geometry  | Control bounding box lies outside its parent viewport or screen bounds (`IsOffscreen`).                               |
| `1 << 18`     | `OCCLUDED`      | Geometry  | Control lies within screen bounds but is covered by a higher Z-order window or modal dialog.                          |
| `1 << 19`     | `MODAL`         | Structure | Window or dialog blocks input to underlying windows (`IsModal`, `STATE_MODAL`).                                       |
| `1 << 20..31` | *Reserved*      | —         | Reserved for future capability flags; drivers must initialize unused bits to `0`.                                     |

**Bitmask Invariants:**

* **Action-Routing Pre-Check:** Before dispatching a native pattern action (such as `Toggle` or `SetText`), the
  actuation layer inspects the node's capability flags to verify pattern support and reject `DISABLED` or `READONLY`
  targets with a deterministic error rather than hanging on a dead IPC call.
* **Mutual Consistency:** If `PASSWORD` is set, the driver must scrub the node's value field to `"[REDACTED]"` before
  populating the `UiNode` structure, regardless of whether `READONLY` or `OFFSCREEN` is also set.

### 3.3 Node Schema (`UiNode`), Values & Spatial Geometry

Every semantic control extracted from an operating system accessibility tree is normalized into a single recursive
`UiNode` record. The schema balances compact token representation for AI pipelines with complete structural fidelity for
deterministic automation.

#### A. Node Fields

| Field               | Type                      | Required | Description                                                                                                                                         |
|:--------------------|:--------------------------|:---------|:----------------------------------------------------------------------------------------------------------------------------------------------------|
| **`ref_id`**        | Unsigned Integer (`u32`)  | Yes      | Ephemeral per-snapshot monotonic handle (`1`, `2`, `3`...), serialized in text formats as `@1`, `@2`, `@3` for low-token LLM referencing.           |
| **`stable_hash`**   | 64-bit Integer (`u64`)    | Yes      | Deterministic structural fingerprint (hex-formatted in JSON/text) identifying the element across UI re-renders and sibling shifts.                  |
| **`role`**          | `Role`                    | Yes      | Canonical WAI-ARIA-aligned semantic role defined in Section 3.1.                                                                                    |
| **`capabilities`**  | `Capabilities` (`u32`)    | Yes      | Bitwise OR combination of supported interaction patterns and runtime states defined in Section 3.2.                                                 |
| **`name`**          | String (Optional)         | No       | Primary accessible label (`Name`, `AXTitle`/`AXLabel`, `atk_object_get_name`), trimmed of redundant whitespace.                                     |
| **`description`**   | String (Optional)         | No       | Secondary help text, tooltip, or ARIA description (`HelpText`, `AXHelp`, `Description`).                                                            |
| **`placeholder`**   | String (Optional)         | No       | Input hint text when an editable field is empty (`AXPlaceholderValue`, `PlaceholderText`).                                                          |
| **`shortcut`**      | String (Optional)         | No       | Keyboard accelerator or access key advertised by the control (e.g., `"Ctrl+S"`, `"Alt+F"`).                                                         |
| **`value`**         | `NodeValue` (Optional)    | No       | Current typed control value (text, numeric range, toggle state, or selection range). Automatically scrubbed to `"[REDACTED]"` if `PASSWORD` is set. |
| **`bounds`**        | `BoundingBox` (Optional)  | No       | Screen-space bounding rectangle in physical and logical coordinates. `None` only when a driver reports no valid geometry.                           |
| **`platform_meta`** | `PlatformMeta` (Optional) | No       | Optional raw OS diagnostic attributes (`automation_id`, `class_name`, `native_role`, `ax_subrole`) included when `include_raw_meta` is enabled.     |
| **`children`**      | List of `UiNode`          | Yes      | Ordered list of semantic child nodes surviving tree pruning (empty list for leaf controls).                                                         |

#### B. Typed Control Values (`NodeValue`)

Controls that hold state expose a normalized, strongly typed value union:

* **Text Value:** Current string contents of a text field, document, or combo box, paired with optional caret offset and
  active text selection range `(start_char, end_char)` when exposed by native text interfaces.
* **Numeric Range Value:** Current floating-point value (`current`), inclusive bounds (`min`, `max`), and optional step
  increment (`step`) for sliders, spin buttons, scrollbars, and progress indicators.
* **Toggle State:** Explicit `Off`, `On`, or `Indeterminate` state for checkboxes, switches, and toggle buttons.

#### C. Spatial Geometry (`BoundingBox`)

To eliminate DPI scaling bugs across multi-monitor and high-DPI displays (such as 125%–250% Windows scaling or macOS
Retina displays), every bounding box records both coordinate spaces:

* **Physical Bounds (`x`, `y`, `width`, `height` in `i32`/`u32`):** Exact virtual-desktop device pixels used directly by
  OS hardware mouse synthesis (`SendInput`, `CGEventPost`, `evdev`).
* **Logical Bounds (`logical_x`, `logical_y`, `logical_width`, `logical_height` in `f32`):** DPI-independent points/DIPs
  normalized by the monitor's scale factor (`scale_factor: f32`).
* **Click Target Center (`center_x`, `center_y` in `i32`):** Pre-computed physical center point
  `(x + width / 2, y + height / 2)` clamped to the visible viewport intersection when a control is partially scrolled
  offscreen.

### 3.4 Snapshot Envelope (`UiSnapshot`) & Metadata

A single perception pass returns a self-contained `UiSnapshot` envelope wrapping the extracted semantic tree together
with session context, display topology, and performance telemetry.

#### A. Snapshot Top-Level Fields

| Field              | Type                    | Description                                                                                                                                                              |
|:-------------------|:------------------------|:-------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| **`snapshot_id`**  | 64-bit Integer (`u64`)  | Monotonic session sequence number identifying this capture pass; used to bind ephemeral `ref_id` handles (`@1`, `@2`) and compute incremental deltas.                    |
| **`timestamp_ms`** | 64-bit Integer (`u64`)  | Unix epoch timestamp in milliseconds recorded at snapshot completion.                                                                                                    |
| **`os`**           | String                  | Target operating system identifier (`"windows"`, `"linux"`, or `"macos"`).                                                                                               |
| **`scope`**        | `CaptureScope`          | The target scope used for extraction (`ActiveWindow`, `Desktop`, `ProcessId`, `WindowHandle`, or `SubtreeRoot`).                                                         |
| **`displays`**     | List of `DisplayInfo`   | Active monitor geometry (`id`, physical `bounds`, `scale_factor`, `is_primary`) enabling multi-monitor coordinate translation.                                           |
| **`windows`**      | List of `WindowContext` | Metadata for each captured top-level window (`window_id`, `pid`, `process_name`, `title`, `bounds`, `is_focused`, `z_order`).                                            |
| **`roots`**        | List of `UiNode`        | Root semantic tree nodes for the captured windows or subtree.                                                                                                            |
| **`stats`**        | `CaptureStats`          | Diagnostic metrics from the extraction pass (`raw_nodes_visited`, `pruned_nodes_dropped`, `total_nodes_emitted`, `capture_duration_ms`, `truncated_by_depth_or_budget`). |

#### B. Snapshot Invariants

* **Monotonic Session Reference Scope:** Every `ref_id` (`@1`..`@N`) inside a `UiSnapshot` is unique within that
  snapshot, assigned in deterministic pre-order depth-first traversal order so human readers and LLMs encounter parent
  containers immediately before their descendants.
* **Self-Contained Replayability:** A serialized `UiSnapshot` contains all display, window, and node metadata required
  for `MockDriver` replay, offline inspection, and deterministic diff calculation without querying the live OS.
* **Bounded Capture Budget:** If a target application exposes an unbounded or pathological tree (e.g., an unvirtualized
  50,000-row table), the driver halts traversal cleanly upon reaching configured node-count or wall-clock budget limits
  and sets `stats.truncated_by_depth_or_budget = true` rather than exhausting memory.

## 4. Perception & Tree Extraction Engine

### 4.1 Capture Scopes & Window Targeting

To avoid unnecessary IPC overhead across unrelated background applications, every snapshot request specifies an explicit
`CaptureScope` that restricts traversal to the minimum relevant portion of the desktop:

| Capture Scope                  | Target Resolution Behavior                                                                                                                               | Primary Use Case                                                                 |
|:-------------------------------|:---------------------------------------------------------------------------------------------------------------------------------------------------------|:---------------------------------------------------------------------------------|
| **`ActiveWindow`** *(Default)* | Resolves the current OS foreground window (`GetForegroundWindow` / active AT-SPI2 frame / `NSWorkspace` frontmost app) and extracts its semantic tree.   | Fast-path single-window agent loops and active screen-reader focus.              |
| **`Desktop`**                  | Enumerates all visible, non-minimized top-level application windows ordered by Z-order (front-to-back), skipping system shell overlays unless requested. | Multi-window workflows, drag-and-drop across apps, and global desktop awareness. |
| **`ProcessId(pid)`**           | Filters top-level windows belonging to the specified OS Process ID (`u32`), capturing main windows along with owned floating dialogs/popups.             | Isolating a specific target application during automated testing.                |
| **`WindowHandle(id)`**         | Targets a specific native window identifier (`HWND`, `CGWindowID`, or D-Bus window object path).                                                         | Deterministic multi-window orchestration when tracking specific windows.         |
| **`AppNameOrTitle(pattern)`**  | Matches visible windows by executable name (e.g., `"chrome.exe"`, `"Code"`) or case-insensitive title substring/glob.                                    | Ergonomic CLI and MCP invocation without prior PID lookup.                       |
| **`SubtreeRoot(target)`**      | Anchors traversal at a specific `ref_id` or `stable_hash` resolved from the live handle cache, extracting only that node and its descendants.            | High-frequency local inspection of a single complex panel, menu, or data grid.   |

**Window Enumeration & Popup Resolution Rules:**

* **Owned Popups & Context Menus:** Many desktop frameworks (Win32, WPF, Qt, Electron, macOS Cocoa) render dropdown
  menus, tooltips, and modal dialogs as separate top-level OS windows owned by the parent process rather than children
  inside the main window's accessibility tree. When capturing `ActiveWindow`, `ProcessId`, or `WindowHandle`, the driver
  automatically includes visible popup/modal windows owned by the same process so open menus and dialogs are never
  missed.
* **Minimized & Cloaked Windows:** Minimized windows and Windows UWP "cloaked" background virtual-desktop windows are
  excluded by default unless `include_hidden_windows` is explicitly enabled in `SnapshotOptions`.

### 4.2 Tree Traversal, Batch Property Caching & Budgets

Cross-process accessibility APIs impose per-call IPC round-trip latency (COM marshaling on Windows, D-Bus messages on
Linux, Mach IPC on macOS). Naive recursive traversal that fetches one property at a time per node degrades into tens of
thousands of round trips on complex web pages or Electron apps. Optikos eliminates this bottleneck through batch
property prefetching, cycle protection, and strict traversal budgets.

#### A. Traversal & Property Prefetch Strategy

* **Pre-Order Depth-First Walk:** Drivers walk the accessibility tree in deterministic pre-order depth-first order so
  parent containers are always visited and assigned `ref_id` values immediately before their descendants.
* **Single-Round-Trip Batch Caching:** Where supported by the OS API (`IUIAutomationCacheRequest` on Windows,
  `org.a11y.atspi.Cache` on Linux, `AXUIElementCopyMultipleAttributeValues` on macOS), drivers fetch role, name, control
  states, value, bounding rectangle, and child references in a **single IPC call per node** rather than separate
  attribute queries.
* **Cycle & Infinite-Recursion Protection:** Certain broken UI toolkits and custom accessibility providers expose
  circular parent-child references. Drivers maintain a visited set of native element runtime IDs/object paths per
  traversal pass, immediately pruning back-edges to guarantee termination.

#### B. Configurable Traversal Budgets (`SnapshotOptions`)

Every capture request enforces bounded resource limits to guarantee predictable response latency:

| Option                        | Default    | Hard Ceiling | Behavior When Reached                                                                                                                            |
|:------------------------------|:-----------|:-------------|:-------------------------------------------------------------------------------------------------------------------------------------------------|
| **`max_depth`**               | `32`       | `128`        | Stops descending below the configured tree depth while retaining already-collected ancestor nodes.                                               |
| **`max_nodes`**               | `2,500`    | `25,000`     | Halts further node emission once the emitted node count reaches the limit and marks `truncated_by_depth_or_budget = true`.                       |
| **`timeout_ms`**              | `1,500 ms` | `10,000 ms`  | Aborts remaining subtree traversal cleanly when wall-clock capture time expires, returning the partial tree captured up to that point.           |
| **`per_call_ipc_timeout_ms`** | `150 ms`   | `1,000 ms`   | Caps individual cross-process property or child-enumeration calls so a single frozen widget is skipped rather than stalling the entire snapshot. |
| **`include_offscreen`**       | `false`    | —            | When `false`, skips subtrees whose bounding boxes are completely clipped outside their parent scroll viewport (unless marked `VIRTUALIZED`).     |

### 4.3 Semantic Pruning & Noise Reduction Pipeline

Raw OS accessibility trees—especially in Chromium browsers, Electron applications, and modern XAML/SwiftUI
frameworks—contain deep chains of anonymous layout containers, zero-area structural wrappers, and duplicated text nodes
that inflate token counts by 5x–10x without adding semantic value. Before assigning `ref_id` handles, `optikos-core`
passes every extracted tree through a deterministic, multi-stage pruning pipeline.

#### A. Six-Stage Bottom-Up Pruning Pass

1. **Zero-Area & Offscreen Filtering:** Drops leaf nodes with `width == 0 || height == 0`, as well as nodes carrying the
   `OFFSCREEN` flag when `include_offscreen` is `false` (preserving `VIRTUALIZED` containers and nodes with non-empty
   accessible names if explicitly requested).
2. **Decorative & Empty Node Removal:** Prunes non-interactive `Separator`, `Image`, and `Label` nodes that lack a
   `name`, `description`, `value`, and action capability flags.
3. **Redundant Child Label Deduplication:** When a composite interactive control (such as a `Button`, `Link`,
   `MenuItem`, `Tab`, or `CheckBox`) already exposes an accessible `name` matching the concatenated text of its internal
   `Label`/`StaticText` children, those redundant child text nodes are collapsed into the parent control.
4. **Anonymous Container Hoisting (Wrapper Flattening):** Any structural wrapper (`Pane`, `Group`, `Region`, `Unknown`)
   that has no accessible `name`, no `value`, and zero action capability flags (`CLICKABLE`, `EDITABLE`, `TOGGLEABLE`,
   `SELECTABLE`, `EXPANDABLE`, `SCROLLABLE`, `RANGE_VALUE`) is eliminated, hoisting its surviving children directly into
   its parent while preserving sibling order.
5. **Single-Child Pass-Through Collapse:** Nested unnamed containers wrapping a single child container of identical role
   (e.g., `Group -> Group -> Button`) are collapsed to eliminate artificial nesting depth.
6. **Interactive-Only Projection (Optional Mode):** When `interactive_only = true` is specified in `SnapshotOptions`,
   non-interactive read-only text (`Label`, `Heading`, `Image`) is pruned unless it serves as an explicit label
   (`LabeledBy` relation) for an interactive control, yielding a minimal action-surface tree.

#### B. Post-Pruning Ref Assignment & Invariants

* **Post-Pruning Numbering:** Ephemeral `ref_id` values (`@1`, `@2`, ...) are assigned *after* pruning completes so
  consumers receive a contiguous, gap-free sequence with zero wasted identifiers.
* **Hash Stability Across Pruning:** Because `stable_hash` is computed from semantic ancestor roles (`Window`, `Dialog`,
  `ToolBar`, `Menu`, `Table`, `TabPanel`) rather than raw layout wrapper depth, collapsing anonymous `Pane` or `Group`
  wrappers never alters the `stable_hash` of surviving controls.

### 4.4 Incremental Snapshot Diffing & Delta Compression

In multi-step interactive workflows, repeating full UI snapshots on every turn wastes LLM context tokens and obscures
which elements actually changed after an action. `optikos-core` includes a deterministic tree diff engine
(`diff(prev_snapshot, next_snapshot)`) that computes minimal structural and state deltas between consecutive snapshots.

#### A. Node Matching & Alignment Key

* **Primary Alignment (`stable_hash`):** Nodes across `prev_snapshot` and `next_snapshot` are matched using their 64-bit
  `stable_hash` paired with relative sibling occurrence order when identical hashes appear inside homogeneous lists or
  tables.
* **Subtree Short-Circuiting:** If a parent container and all of its descendants show zero changes in `capabilities`,
  `name`, `value`, `bounds`, and child hashes, the entire subtree is omitted from the delta output.

#### B. Delta Operation Types (`SnapshotDelta`)

| Operation        | Marker | Payload Emitted                                                                                                  | Trigger Condition                                                                                                         |
|:-----------------|:-------|:-----------------------------------------------------------------------------------------------------------------|:--------------------------------------------------------------------------------------------------------------------------|
| **`Added`**      | `+`    | Full `UiNode` subtree, `parent_hash`, and sibling insertion index                                                | A node with a previously unseen `stable_hash` appears in `next_snapshot` (e.g., an opened dropdown menu or modal dialog). |
| **`Removed`**    | `-`    | `stable_hash`, former `ref_id`, and `role`                                                                       | A node present in `prev_snapshot` is no longer present in `next_snapshot`.                                                |
| **`Modified`**   | `~`    | `stable_hash`, new `ref_id`, and only the changed fields (`name`, `value`, `capabilities` bit-diff, or `bounds`) | A matched node experienced a state, text, selection, or geometry change while retaining its structural identity.          |
| **`FocusMoved`** | `>`    | Previous focused `stable_hash` -> new focused `stable_hash` (`ref_id`)                                           | Keyboard focus shifted between existing nodes without requiring full node re-serialization.                               |

#### C. Delta Fallback & Periodic Full Sync

* **Automatic Full-Snapshot Fallback:** If the structural change ratio exceeds a configurable threshold (default `> 60%`
  of nodes added or removed, such as switching active windows or navigating to a completely new page), the diff engine
  emits a `FullSnapshotRequired` flag and returns the full compact snapshot instead of a bloated diff.
* **Ephemeral Ref Rebinding:** Every delta header explicitly declares `base_snapshot_id` and `target_snapshot_id`,
  rebinding `@ref` identifiers to the latest `target_snapshot_id` while keeping `stable_hash` valid across all turns.

## 5. Element Addressing, Hashing & Query Engine

### 5.1 Dual-Mode Element Addressing (`@ref` vs. `stable_hash`)

Automation callers and AI agents operate under conflicting addressing requirements: single-turn LLM loops need
ultra-short identifiers to minimize token cost, whereas multi-step workflows, saved scripts, and background event
handlers require durable identifiers that survive UI re-renders and sibling insertions. Optikos satisfies both
requirements simultaneously via a dual-mode `NodeTarget` addressing model:

| Address Mode                                     | Syntax Example                   | Lifetime & Scope                                                                                          | Strengths & Trade-Offs                                                                                                                       |
|:-------------------------------------------------|:---------------------------------|:----------------------------------------------------------------------------------------------------------|:---------------------------------------------------------------------------------------------------------------------------------------------|
| **Ephemeral Session Ref (`RefId`)**              | `@14` (or `ref: 14`)             | Bound strictly to the single `snapshot_id` in which it was emitted; invalidated on the next capture pass. | Minimal token footprint (2–4 characters), zero ambiguity within a single perception-action turn, backed by an O(1) live native handle cache. |
| **Deterministic Structural Hash (`StableHash`)** | `#a4f902c18e7b1104` (64-bit hex) | Persistent across snapshots, window resizes, scroll offsets, and dynamic sibling insertions/removals.     | Survives transient UI mutations without requiring a full re-snapshot; resolves via fast live-cache lookup or targeted subtree re-query.      |
| **Inline Selector Target (`QueryTarget`)**       | `role=Button && name~="Save"`    | Stateless predicate evaluated on demand against the live OS accessibility tree.                           | Enables zero-snapshot one-shot CLI commands (`optikos act click --query ...`) without an explicit prior `snapshot` step.                     |

**Target Resolution Precedence:**

* **Strict Snapshot Guard for `@ref`:** When an action targets an ephemeral `@ref`, the engine optionally validates
  `expected_snapshot_id` (when supplied by the caller). If a newer snapshot has superseded the ref and the cached handle
  is no longer valid, Optikos returns a `StaleRefError` rather than clicking a shifted element.
* **Automatic Re-Binding for `stable_hash`:** When an action targets a `#stable_hash` whose cached native OS handle has
  been invalidated by a framework re-render (common in React, Electron, and Chromium DOM updates), the driver
  transparently performs a bounded local search using the hash's recorded semantic path before failing with
  `ElementNotFound`.

### 5.2 Deterministic 64-Bit `stable_hash` Algorithm & Collision Resolution

Every `UiNode` carries a deterministic 64-bit `stable_hash` computed via `XXH3_64` over a canonical set of intrinsic
semantic attributes. The hash is engineered to remain invariant under layout wrapper changes, window resizing,
scrolling, and dynamic content edits, while remaining distinct across sibling controls.

#### A. Canonical Hash Input Tuple

During post-pruning tree finalization, the hasher feeds the following fields in fixed canonical order with explicit
field-delimiter tags:

1. **Application Scope (`process_name`):** Normalized lowercase executable name (e.g., `"code"`, `"chrome"`) so hashes
   from different applications never collide in `Desktop` scope.
2. **Semantic Ancestor Chain:** The ordered sequence of `(Role, normalized_name)` pairs for semantic landmark ancestors
   (`Window`, `Dialog`, `ToolBar`, `MenuBar`, `Menu`, `TabPanel`, `Table`, `Tree`, `Region`), intentionally excluding
   anonymous layout containers (`Pane`, `Group`) so wrapper flattening never alters descendant hashes.
3. **Canonical Node Role (`Role`):** The node's 16-bit canonical role discriminant.
4. **Developer Automation Identifier (`automation_id`):** When exposed by the native framework (`AutomationId` on
   Windows, `AXIdentifier` on macOS, `accessible-id` on Linux), included as the strongest developer-assigned anchor.
5. **Normalized Static Label (`name`):** Trimmed, whitespace-collapsed accessible name—*excluded* for `TextField`,
   `TextArea`, `SearchBox`, and `SpinButton` nodes whose OS `Name` mirrors user-typed values rather than a static field
   label.
6. **Same-Signature Sibling Disambiguator (`same_role_name_ordinal`):** Zero-based ordinal index among siblings sharing
   the identical `(Role, automation_id, normalized_name)` signature under the same semantic parent.

#### B. Collision Resolution & Uniqueness Guarantee

* **Per-Snapshot Collision Salting:** Within a single `UiSnapshot`, `optikos-core` tracks all emitted `stable_hash`
  values in a flat hash set. If two distinct nodes ever produce an identical 64-bit digest (due to duplicate identical
  controls inside unindexed containers), the second node's hash is deterministically re-mixed with its full pre-order
  path signature and incremented collision counter (`0x01`, `0x02`...), guaranteeing 100% uniqueness within any
  snapshot.
* **Excluded Volatile Properties:** `ref_id`, `bounds`, `OFFSCREEN`/`FOCUSED`/`CHECKED`/`EXPANDED` runtime flags, and
  mutable `value` contents are strictly excluded from the hash input so interacting with a control never changes its
  `stable_hash`.

### 5.3 Declarative Selector & Query DSL (`SelectorQuery`)

Optikos provides a lightweight, composable selector language (`SelectorQuery`) that can be evaluated either in-memory
over an existing `UiSnapshot` or lazily against the live OS accessibility tree during traversal. Both human CLI users
and structured JSON/FFI callers share the exact same query AST.

#### A. Supported Predicate Operators

| Predicate Field   | Supported Operators                                                                                                                                                                                                                                      | Example Expression                              | Matching Semantics                                                                            |
|:------------------|:---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|:------------------------------------------------|:----------------------------------------------------------------------------------------------|
| **`role`**        | `=`, `!=`, `in`                                                                                                                                                                                                                                          | `role=Button`, `role in [TextField, SearchBox]` | Matches canonical `Role` enum discriminants (case-insensitive).                               |
| **`name`**        | `=`, `!=`, `~=`, `^=`, `$=`, `/regex/` \vert{} `name~="Submit"`, `name^="File"` \vert{} Exact (`=`), substring (`~=`), prefix (`^=`), suffix (`$=`), or bounded regex match against `node.name` (case-insensitive by default; `==` enforces exact case). |
| **`value`**       | `=`, `!=`, `~=`, `/regex/`                                                                                                                                                                                                                               | `value~="error"`                                | Matches string representation of `node.value` (never matches `"[REDACTED]"` password fields). |
| **`description`** | `=`, `~=`                                                                                                                                                                                                                                                | `description~="Close tab"`                      | Matches secondary tooltip or ARIA description text.                                           |
| **`cap`**         | `has`, `!has`                                                                                                                                                                                                                                            | `cap has CLICKABLE && !has DISABLED`            | O(1) bitwise check against `node.capabilities` bitmask flags.                                 |
| **`id`**          | `=`, `~=`                                                                                                                                                                                                                                                | `id="btnLogin"`                                 | Matches `platform_meta.automation_id` / `AXIdentifier` when available.                        |
| **`bounds`**      | `visible`, `within(x,y,w,h)`                                                                                                                                                                                                                             | `bounds is visible`                             | Filters nodes with non-zero area and neither `OFFSCREEN` nor `OCCLUDED` flags set.            |

#### B. Combinators & Structural Path Traversal

* **Boolean Combinators:** Predicates compose via logical AND (`&&`), logical OR (`||`), negation (`!`), and explicit
  parentheses `(...)`.
* **Descendant & Direct-Child Combinators:**
    * `A >> B` *(Descendant)*: Matches any node satisfying `B` that has an ancestor satisfying `A` (e.g.,
      `role=Dialog >> role=Button && name="Confirm"`).
    * `A > B` *(Direct Semantic Child)*: Matches any node satisfying `B` whose immediate post-pruning parent satisfies
      `A` (e.g., `role=Menu > role=MenuItem`).
* **Positional & Ordinal Filters:** Suffix modifiers `:first`, `:last`, `:nth(k)` (0-indexed), and `:limit(n)` halt live
  OS traversal immediately once the requested count of matching nodes is found.
* **Bounded Regex Safety:** Regular expression predicates compile via a linear-time NFA engine (`regex` crate without
  backtracking) with a strict pattern length cap (`256` chars) to eliminate ReDoS vulnerabilities from untrusted
  queries.

### 5.4 Live Handle Caching & Stale Reference Resolution

Re-traversing the entire desktop accessibility tree just to execute an action on `@14` immediately after a snapshot
would double actuation latency. Each platform driver maintains an in-memory **Live Handle Cache** (`HandleRegistry`)
that maps snapshot identifiers directly to retained native OS element handles (`IUIAutomationElement`, `AXUIElementRef`,
or D-Bus `(bus_name, object_path)` pairs).

#### A. Cache Structure & Lifecycle

* **Dual-Indexed Storage:** The registry indexes retained native element handles by `(snapshot_id, ref_id)` for O(1)
  ephemeral lookup and by `stable_hash` (storing the most recent live handle plus its semantic ancestor hint path) for
  cross-snapshot resolution.
* **Bounded Ring-Buffer Retention:** To prevent native COM/CoreFoundation handle leaks in long-running sessions, the
  registry retains handles only for the most recent `N` snapshots (default `N = 3`, configurable up to `16`). When a
  snapshot slot is evicted from the ring buffer, its native OS handles are deterministically released (`Release()` /
  `CFRelease()`).
* **Explicit Session Flush:** Callers can invoke `clear_cache()` at any time (or automatically upon window close /
  process exit events) to immediately release all retained native references.

#### B. Stale Handle Detection & Transparent Recovery

Native OS handles can become stale mid-session when web frameworks re-mount DOM subtrees or virtualized lists recycle
item containers. When `execute_action` resolves a `NodeTarget`, the driver executes a three-step verification and
recovery pipeline:

1. **Liveness Probe:** The driver performs a lightweight native attribute check on the cached OS handle (e.g., querying
   `CurrentProcessId` on UIA, `AXRole` on macOS, or `GetState` on AT-SPI2). If the OS returns an invalid-element or
   disconnected-object error (`UIA_E_ELEMENTNOTAVAILABLE`, `kAXErrorInvalidUIElement`,
   `org.freedesktop.DBus.Error.UnknownObject`), the handle is marked stale and evicted.
2. **Stale `@ref` Rejection:** If the caller addressed the node via ephemeral `@ref` and the handle is stale or belongs
   to an evicted `snapshot_id`, the engine immediately fails with `OptikosError::StaleRef` (carrying the expired
   `snapshot_id` and `ref_id`) so the caller never accidentally interacts with a newly shifted element at that index.
3. **Transparent `stable_hash` Re-Binding:** If the caller addressed the node via `#stable_hash` and the cached handle
   is stale, the driver automatically runs a bounded local re-query anchored at the target's recorded window and
   semantic landmark parent (`Dialog`, `ToolBar`, `Menu`, `Window`) to locate the re-rendered node with matching
   `stable_hash`, updates the cache entry, and proceeds with actuation—returning `OptikosError::ElementNotFound` only if
   the element no longer exists in the live tree.

## 6. Actuation & Input Execution Engine

### 6.1 Action Taxonomy & Pre-Execution Validation

Optikos exposes a finite, strongly typed `Action` catalog covering semantic control manipulation, text input, keyboard
shortcuts, pointer synthesis, and window management. Every action carries explicit execution options (`ActionOptions`)
and passes through a deterministic pre-flight validator before touching native OS APIs.

#### A. Canonical Action Catalog

| Category             | Action Variants                                                                                  | Parameters                                                                        | Target Requirement                                                                  |
|:---------------------|:-------------------------------------------------------------------------------------------------|:----------------------------------------------------------------------------------|:------------------------------------------------------------------------------------|
| **Semantic Control** | `Click`, `DoubleClick`, `RightClick`, `Toggle`, `Select`, `Expand`, `Collapse`, `ScrollIntoView` | Optional `force_hardware: bool`                                                   | Requires valid `NodeTarget` (`@ref`, `#stable_hash`, or `SelectorQuery`).           |
| **Text & Value**     | `SetText`, `AppendText`, `ClearText`, `SetRangeValue`                                            | `text: String`, `clear_first: bool`, `entry_mode: TextEntryMode`, or `value: f64` | Requires `EDITABLE` or `RANGE_VALUE` capability flag on target node.                |
| **Scrolling**        | `Scroll`                                                                                         | `direction: Up/Down/Left/Right`, `amount: Page/Line/Pixels(i32)`                  | Targets either a `SCROLLABLE` container node or the active viewport at cursor.      |
| **Keyboard**         | `KeyPress`, `KeyCombo`, `KeyDown`, `KeyUp`                                                       | Normalized `KeyCode` + `ModifierMask` (`Ctrl`, `Alt`, `Shift`, `Meta`)            | Optional `NodeTarget` (focuses target first if supplied; otherwise sends globally). |
| **Raw Pointer**      | `MouseMove`, `MouseClickAt`, `DragAndDrop`                                                       | Physical `(x, y)` coordinates or `(source_target, dest_target)`, `MouseButton`    | Used for custom canvas elements, sliders without range patterns, or drag-and-drop.  |
| **Window & Focus**   | `Focus`, `ActivateWindow`, `MinimizeWindow`, `MaximizeWindow`, `RestoreWindow`, `CloseWindow`    | Target window or focusable node                                                   | Operates on top-level window handle or focusable control.                           |

#### B. Pre-Execution Validation Pipeline

Before dispatching any action to the native OS driver, `optikos-core` enforces four pre-flight invariants:

1. **Target Liveness & Uniqueness:** If `NodeTarget` is a `SelectorQuery`, the query must resolve to either an
   unambiguous single node or explicit `:first` modifier; ambiguous multi-match queries fail fast with
   `OptikosError::AmbiguousTarget` (listing the matching count and `ref_id`s) unless `allow_first_match = true` is
   specified.
2. **State & Capability Gate:** Inspects the target node's `Capabilities` bitmask. Attempting `SetText` on a `READONLY`
   field or `Click`/`Toggle` on a `DISABLED` control immediately returns `OptikosError::InvalidControlState` without
   hanging on a silent OS no-op.
3. **Viewport & Occlusion Check:** For actions requiring physical pointer synthesis (or when `require_visible = true`),
   checks `OFFSCREEN` and `OCCLUDED` flags. If `OFFSCREEN` is set and `auto_scroll_into_view = true` (default), the
   engine invokes `ScrollIntoView` automatically and re-samples bounds before proceeding.
4. **Execution Outcome (`ActionOutcome`):** Every completed action returns a structured outcome record specifying
   `status` (`ExecutedSemantic`, `ExecutedHardwareFallback`, or `NoOpAlreadyInTargetState`), `resolved_target` (`ref_id`
   and `stable_hash`), and `elapsed_ms`.

### 6.2 Semantic-First Pattern Dispatch vs. Coordinate Hardware Fallback

Optikos executes every node-targeted interaction using a **semantic-first, hardware-fallback** execution model. Native
accessibility control patterns are always attempted first because they operate reliably even when a window is partially
obscured, avoid stealing mouse cursor focus from the user, and trigger framework event handlers atomically.

#### A. Tier 1: Native Semantic Control Patterns

When `force_hardware = false` (the default), the platform driver invokes the OS accessibility pattern corresponding to
the requested action:

| Canonical Action          | Windows (UI Automation)                                               | Linux (AT-SPI2)                                            | macOS (Accessibility API)                                           |
|:--------------------------|:----------------------------------------------------------------------|:-----------------------------------------------------------|:--------------------------------------------------------------------|
| **`Click`**               | `InvokePattern::Invoke()` (or `LegacyIAccessible::DoDefaultAction()`) | `Action::DoAction("click" / "press" / "activate")`         | `AXUIElementPerformAction(kAXPressAction)`                          |
| **`Toggle`**              | `TogglePattern::Toggle()`                                             | `Action::DoAction("toggle")`                               | `AXUIElementPerformAction(kAXPressAction)`                          |
| **`Select`**              | `SelectionItemPattern::Select()`                                      | `Selection::SelectChild()` or `Action::DoAction("select")` | `AXUIElementSetAttributeValue(kAXSelectedAttribute, true)`          |
| **`Expand` / `Collapse`** | `ExpandCollapsePattern::Expand()` / `Collapse()`                      | `Action::DoAction("expand" / "contract")`                  | `AXUIElementSetAttributeValue(kAXExpandedAttribute, bool)`          |
| **`SetRangeValue`**       | `RangeValuePattern::SetValue(v)`                                      | `Value::SetCurrentValue(v)`                                | `AXUIElementSetAttributeValue(kAXValueAttribute, num)`              |
| **`ScrollIntoView`**      | `ScrollItemPattern::ScrollIntoView()`                                 | `Component::ScrollTo(ATSPI_SCROLL_ANYWHERE)`               | `AXUIElementPerformAction(kAXShowMenuAction)` / `AXScrollToVisible` |

**Idempotent State Short-Circuiting:** For stateful actions (`Toggle` toward an explicit target state, `Select`,
`Expand`, `Collapse`), the driver inspects current `Capabilities` flags (`CHECKED`, `SELECTED`, `EXPANDED`) first. If
the control is already in the desired state, the driver returns `ActionOutcome::NoOpAlreadyInTargetState` without firing
a redundant toggle that would invert the state.

#### B. Tier 2: Coordinate Hardware Synthesis Fallback

Many custom-drawn widgets (Electron/Chromium canvas buttons, game HUDs, custom Qt/GTK controls, owner-drawn Win32
toolbars) expose valid bounding rectangles in the accessibility tree but omit or stub out native `Invoke`/`Press`
patterns. Optikos automatically transitions to Tier 2 hardware input synthesis when:

* The target node lacks the required semantic capability flag (e.g., `Click` requested on a node without `CLICKABLE`),
* The native pattern call returns an unsupported-pattern or no-op error (`E_NOTIMPL`, `UIA_E_NOTSUPPORTED`,
  `kAXErrorActionUnsupported`), or
* The caller explicitly sets `force_hardware = true`.

**Safe Hardware Fallback Execution Steps:**

1. **Viewport & Hit-Test Guard:** Verifies that the node's pre-computed `(center_x, center_y)` lies within active
   display bounds and invokes `hit_test(center_x, center_y)` to confirm the target (or a descendant inside its bounds)
   is topmost at that pixel. If another modal or unrelated window covers `(center_x, center_y)`, execution aborts with
   `OptikosError::TargetOccluded` rather than clicking the wrong window.
2. **Focus & Cursor Restoration (Optional):** Synthesizes physical pointer events (`SendInput` on Windows,
   `CGEventCreateMouseEvent` on macOS, `uinput`/`XTest`/Wayland virtual pointer on Linux) at `(center_x, center_y)`
   using physical virtual-desktop pixel coordinates, optionally restoring the prior cursor position
   (`restore_cursor = true`) after the click completes.

### 6.3 Text Entry, IME Composition & Clipboard Injection Strategies

Programmatic text entry across native toolkits, web browsers, and multi-script Unicode/IME environments requires
adaptive dispatch because no single OS mechanism succeeds universally. Optikos implements a three-tier `TextEntryMode`
pipeline (`Auto` by default, or explicitly selectable per action).

#### A. Text Entry Modes

| Mode                               | Mechanism                                                                                                                      | OS Implementation                                                                                                                          | Best Suited For                                                                                                                          |
|:-----------------------------------|:-------------------------------------------------------------------------------------------------------------------------------|:-------------------------------------------------------------------------------------------------------------------------------------------|:-----------------------------------------------------------------------------------------------------------------------------------------|
| **`SemanticValue`** *(Tier 1)*     | Direct accessibility value assignment                                                                                          | `ValuePattern::SetValue()` (Windows), `EditableText::SetTextContents()` (Linux), `AXUIElementSetAttributeValue(kAXValueAttribute)` (macOS) | Native Win32/WPF/Cocoa inputs; atomic, instant, and works even when unfocused.                                                           |
| **`UnicodeKeystrokes`** *(Tier 2)* | Focus target, clear via `Ctrl/Cmd+A` + `Backspace` (if `clear_first = true`), and emit OS Unicode key events                   | `SendInput` with `KEYEVENTF_UNICODE` (Windows), `CGEventKeyboardSetUnicodeString` (macOS), `uinput`/XKB key events (Linux)                 | React/Vue/Angular web inputs, Electron apps, and terminals that ignore `ValuePattern` unless real keyboard `input`/`change` events fire. |
| **`ClipboardPaste`** *(Tier 3)*    | Snapshot existing clipboard contents, write payload, focus target, send `Ctrl/Cmd+V`, then restore previous clipboard contents | Native OS clipboard APIs (`OpenClipboard`, `NSPasteboard`, Wayland/X11 clipboard) + synthetic paste chord                                  | Large multi-paragraph payloads (`> 256` chars), complex Unicode/Indic/CJK strings, and high-latency remote/Electron editors.             |

#### B. `Auto` Mode Routing & Security Invariants

* **Adaptive Selection (`TextEntryMode::Auto`):**
    1. If the target has `EDITABLE` set and the payload is single-line ASCII/BMP text without rich-editor indicators,
       the driver attempts `SemanticValue` first and verifies via immediate attribute readback that the control accepted
       the string.
    2. If `SemanticValue` is unsupported or readback indicates the framework ignored the mutation (typical of controlled
       React inputs), the driver automatically focuses the control and falls back to `UnicodeKeystrokes` (for strings
       `<= 256` characters) or `ClipboardPaste` (for longer strings).
* **Credential Clipboard Hygiene:** If the target node has the `PASSWORD` capability flag set, `ClipboardPaste` is
  **strictly forbidden** (even under `Auto` mode) so sensitive secrets never touch the shared OS clipboard or OS
  clipboard history managers. Password inputs use `SemanticValue` or `UnicodeKeystrokes` exclusively, and input strings
  are zeroized in memory immediately after dispatch.
* **Configurable Inter-Key Pacing:** `UnicodeKeystrokes` supports an optional `key_delay_ms` parameter (default `0 ms`,
  configurable up to `100 ms`) for legacy applications or terminal emulators that drop rapid synthetic keystrokes.

### 6.4 Window Management, Focus Control & Post-Action Verification

Reliable desktop automation requires deterministic window activation and bounded post-action state settlement so
subsequent perception steps never read stale pre-click UI trees.

#### A. Cross-Platform Window Activation & Focus Control

Operating systems restrict background processes from stealing foreground focus arbitrarily (for example, Windows
foreground lock timeouts and macOS space switching). Each driver implements standardized window-lifecycle actions:

* **`ActivateWindow`:** Restores the window if minimized (`ShowWindow(SW_RESTORE)` / unminiaturize), raises its Z-order
  to the foreground, and transfers OS keyboard focus to the window's active root (`SetForegroundWindow` with
  thread-input attachment fallback on Windows, `NSRunningApplication::activate` + `AXMain` on macOS,
  `_NET_ACTIVE_WINDOW` / XDG activation token on Linux).
* **`Focus` (Control-Level):** Ensures the owning top-level window is active if required by the toolkit, then invokes
  native element focus (`IUIAutomationElement::SetFocus`, `AXUIElementSetAttributeValue(kAXFocusedAttribute, true)`, or
  `Component::GrabFocus`) and verifies the `FOCUSED` state flag.
* **Window Geometry Actions (`MinimizeWindow`, `MaximizeWindow`, `RestoreWindow`, `CloseWindow`):** Dispatched via
  native window patterns (`WindowPattern::SetWindowVisualState` / `Close` on Windows, `AXMinimized` / `AXFullScreen` /
  `AXCloseButton` on macOS, window-manager state atoms on Linux).

#### B. Post-Action Settlement & Verification (`SettlePolicy`)

Desktop UI toolkits frequently process click and text mutations asynchronously across frame ticks. Every `ActionOptions`
accepts an optional `SettlePolicy`:

| Policy Mode                                                                           | Behavior                                                                                                                                                                                                                           | Default Use Case                                                                              |
|:--------------------------------------------------------------------------------------|:-----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|:----------------------------------------------------------------------------------------------|
| **`None`**                                                                            | Returns immediately after the native OS call or input event synthesis completes.                                                                                                                                                   | High-throughput batch keystrokes or fire-and-forget actions.                                  |
| **`FixedDelay(ms)`**                                                                  | Sleeps for a bounded duration (`10 ms`–`2,000 ms`) before returning `ActionOutcome`.                                                                                                                                               | Legacy applications that do not emit accessibility mutation events.                           |
| **`UntilTreeQuiet(quiet_window_ms, max_wait_ms)`** *(Default for clicks/navigations)* | Subscribes to transient OS accessibility structure/property events on the target process and returns as soon as no structural mutations occur for `quiet_window_ms` (default `50 ms`), capped at `max_wait_ms` (default `500 ms`). | Menu openings, dialog transitions, and async SPA page updates without fixed sleep bloat.      |
| **`VerifyCondition(SelectorQuery, timeout_ms)`**                                      | Polls or awaits an accessibility event until a caller-supplied post-condition predicate becomes true (or times out with `OptikosError::PostConditionTimeout`).                                                                     | Deterministic step gating (e.g., clicking "Save" and waiting until `role=Dialog` disappears). |

## 7. Advanced Runtime & Edge-Case Capabilities

### 7.1 Virtualized Lists, Tables & Offscreen Viewport Hydration

Modern desktop toolkits (WPF `VirtualizingStackPanel`, WinUI `ListView`, macOS `NSTableView`/`NSOutlineView`, GTK
`GtkListView`, and virtualized web grids) instantiate accessibility nodes only for rows currently visible inside the
scroll viewport. Offscreen items either appear as hollow placeholders carrying the `VIRTUALIZED` flag or are omitted
entirely from the child list until scrolled into view.

#### A. Virtualized Container Detection & Metadata

* **Capability Flagging:** Any `List`, `Table`, `Tree`, or `Grid` exposing native virtualization interfaces
  (`ItemContainerPattern`, `VirtualizedItemPattern`, `AXRows` with deferred realization, or
  `ATK_STATE_MANAGES_DESCENDANTS`) is tagged with `Capabilities::VIRTUALIZED`.
* **Viewport Range Metadata:** When exposed by the container's scroll or table pattern, the node's `platform_meta`
  records total row/item count and visible index range so callers know additional offscreen items exist without assuming
  the visible slice is the entire dataset.

#### B. On-Demand Item Realization & Bounded Auto-Scroll Search

Optikos supports two deterministic mechanisms for interacting with unrealized offscreen items without hanging on
100,000-row tables:

1. **Direct Native Realization (`RealizeItem`):** When targeting a placeholder node carrying `VIRTUALIZED` (or
   addressing an indexed container item), the driver invokes native realization (`VirtualizedItemPattern::Realize()`
   followed by `ScrollItemPattern::ScrollIntoView()` on Windows) to force the UI framework to materialize the item's
   full semantic subtree before returning or clicking.
2. **Bounded Viewport Scroll Search (`ScrollFind`):** When a `SelectorQuery` specifies `scroll_to_find = true` against a
   `SCROLLABLE` / `VIRTUALIZED` container, the engine performs an incremental page-by-page scroll loop
   (`Scroll(Down, Page)`), evaluating the predicate on each newly realized viewport slice. Traversal halts immediately
   upon finding the first match, reaching the end of the scroll range (`vertical_scroll_percent >= 99.9%`), or hitting a
   hard ceiling of `max_scroll_pages` (default `20` pages) to prevent infinite loops on endless feeds.

### 7.2 WebViews, Electron, Chromium & Shadow DOM Piercing

A substantial portion of modern desktop software is built on embedded web runtimes—including Electron, Tauri, WebView2
(Chromium), CEF, and WKWebView. Unlike native OS controls, embedded web engines expose lazy-initialized accessibility
trees, cross-origin iframes, and encapsulated Web Component Shadow DOM boundaries. Optikos handles embedded web surfaces
natively through OS accessibility bridges without requiring Chrome DevTools Protocol (CDP) debug ports or browser
extensions.

#### A. Lazy Accessibility Tree Activation

Chromium, Electron, and WebKit keep their internal accessibility tree dormant until an assistive technology client
queries the host window, avoiding unnecessary memory and layout overhead during normal browsing:

* **Automatic Tree Wake-Up:** When a driver encounters a web host container (`Chrome_WidgetWin_1`, `WebView2`,
  `AXWebArea`, or AT-SPI2 `DocumentWeb`), it queries the root document role and child count to trigger the runtime's
  native accessibility tree materialization, waiting up to `per_call_ipc_timeout_ms` for initial tree population if the
  document is still hydrating.
* **Subtree Boundary Tagging:** Web document roots are normalized to `Role::Document` (or `Role::WebArea`) so callers
  and `SelectorQuery` expressions can scope queries specifically to web content (`role=Document >> role=Button`).

#### B. Shadow DOM & Nested Iframe Traversal

* **Transparent Shadow DOM Piercing:** Because Chromium and WebKit flatten open Shadow DOM trees directly into the
  platform accessibility tree (`AXTree` / UIA / AT-SPI2), Optikos traverses inside custom Web Components (`<sl-button>`,
  `<fluent-text-field>`, Monaco editor widgets) seamlessly without special shadow-root syntax—and collapses intermediate
  anonymous shadow-host `Generic`/`Group` wrappers during Stage 4 pruning.
* **Same-Process & Out-of-Process Iframes (OOPIFs):** Nested `<iframe>` documents appear as child `Role::Document` nodes
  within the parent page tree. Drivers recurse across iframe document boundaries transparently while tracking frame
  depth against `max_depth` and normalizing iframe-relative coordinates into global screen-space `BoundingBox`
  coordinates.
* **Cross-Origin Coordinate & Hit-Test Alignment:** For out-of-process iframes (such as embedded payment widgets or
  OAuth login frames), the driver resolves the child frame's physical screen offset via the host browser's accessibility
  geometry so `MouseClickAt` and hardware fallback clicks target exact screen pixels.

### 7.3 Real-Time Accessibility Event Streaming & Mutation Watchers

Polling full desktop snapshots repeatedly in background loops wastes CPU cycles and misses transient UI feedback such as
toast notifications, live-region status updates, and context-menu openings. Optikos exposes an event-driven subscription
layer (`EventStream`) built atop native OS accessibility notification hooks.

#### A. Canonical Event Taxonomy (`UiEvent`)

| Event Variant          | Payload                                                                                              | Native OS Mapping                                                                                                                                                          | Primary Use Case                                                                      |
|:-----------------------|:-----------------------------------------------------------------------------------------------------|:---------------------------------------------------------------------------------------------------------------------------------------------------------------------------|:--------------------------------------------------------------------------------------|
| **`FocusChanged`**     | `window_id`, `node` (`UiNode` summary), `previous_hash`                                              | `UIA_AutomationFocusChangedEventId` (Win), `focus:` / `object:state-changed:focused` (Linux), `kAXFocusedUIElementChangedNotification` (macOS)                             | Screen-reader tracking and passive user-activity observation.                         |
| **`WindowLifecycle`**  | `kind` (`Opened`, `Closed`, `Activated`, `Minimized`, `Restored`), `WindowContext`                   | `UIA_Window_WindowOpenedEventId` / `WindowClosedEventId`, `window:activate` / `create` / `destroy`, `kAXWindowCreatedNotification` / `kAXFocusedWindowChangedNotification` | Detecting modal dialogs, popup windows, and app switches immediately.                 |
| **`StructureChanged`** | `window_id`, `parent_hash`, `change_type` (`ChildrenAdded`, `ChildrenRemoved`, `SubtreeInvalidated`) | `UIA_StructureChangedEventId`, `object:children-changed`, `kAXUIElementDestroyedNotification` / `kAXLayoutChangedNotification`                                             | Driving `UntilTreeQuiet` settlement and triggering targeted incremental re-snapshots. |
| **`PropertyChanged`**  | `stable_hash`, `property` (`Name`, `Value`, `Capabilities`), `new_value`                             | `UIA_AutomationPropertyChangedEventId`, `object:property-change` / `state-changed`, `kAXValueChangedNotification` / `kAXTitleChangedNotification`                          | Monitoring progress bars, form validation messages, and button enablement.            |
| **`LiveRegionAlert`**  | `window_id`, `node` (`UiNode`), `politeness` (`Polite` / `Assertive`)                                | `UIA_LiveRegionChangedEventId`, `object:announcement`, `kAXAnnouncementRequestedNotification`                                                                              | Capturing ARIA live alerts, status banners, and screen-reader announcements.          |

#### B. Backpressure, Coalescing & Thread Isolation

* **Dedicated OS Event Pump Thread:** Native accessibility callbacks require an active message loop or run loop
  (`CoInitializeEx` + STA/MTA pump on Windows, GLib/D-Bus main loop on Linux, `CFRunLoop` on macOS). Each driver
  isolates event listeners on a dedicated worker thread so callers never block on OS pump internals.
* **Bounded Ring-Buffer & Coalescing:** Events are pushed into a bounded, non-blocking lock-free channel (default
  capacity `512` events). Under high-frequency burst mutations (such as rapid terminal scrolling), consecutive
  `StructureChanged` or `PropertyChanged` events on the same `stable_hash` within a `16 ms` frame window are coalesced
  into the latest state; if the consumer falls behind capacity, the oldest unconsumed events are dropped and flagged via
  an `EventsDropped(count)` marker rather than stalling the OS hook.

### 7.4 Multi-Monitor DPI Scaling, High-Contrast & System Zoom Resilience

Desktop environments routinely span heterogeneous multi-monitor setups (e.g., a 4K primary laptop panel at 200% scale
alongside an external 1080p monitor at 100% scale, including negative coordinates when secondary displays sit left of or
above the primary origin) as well as OS accessibility visual modes. Optikos enforces strict coordinate normalization so
spatial queries and hardware fallback clicks remain accurate across any display topology.

#### A. Per-Monitor DPI Awareness & Coordinate Normalization

* **Per-Monitor V2 DPI Context:** Drivers declare per-monitor DPI awareness
  (`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` on Windows; native physical/logical backing scale factor resolution via
  `NSScreen.backingScaleFactor` on macOS and Wayland fractional-scale / X11 RandR output metrics on Linux) rather than
  letting the OS silently virtualize window coordinates.
* **Canonical Virtual-Desktop Pixel Space:** All `BoundingBox` fields (`x`, `y`, `width`, `height`, `center_x`,
  `center_y`) emitted in `UiNode` are normalized to physical virtual-desktop screen pixels relative to the primary
  display's top-left `(0, 0)` origin (supporting negative `x`/`y` coordinates for left/top secondary monitors).
* **Mixed-DPI Window Spanning:** When a window straddles two monitors with different DPI scale factors, or when a legacy
  DPI-unaware Win32 window reports logical points instead of physical pixels, the driver converts coordinates using the
  owning monitor's effective DPI scale factor (`PhysicalToLogicalPointForPerMonitorDPI` /
  `LogicalToPhysicalPointForPerMonitorDPI`) before emitting `BoundingBox` or dispatching `SendInput` / `CGEvent` pointer
  events.

#### B. High-Contrast Themes, Reduced Motion & System Zoom Resilience

* **Semantic State Over Visual Styling:** Because `optikos-core` relies exclusively on semantic roles, `Capabilities`
  bitmasks, and text/value attributes—never color-threshold heuristics or pixel template matching—enabling Windows High
  Contrast themes, macOS Increase Contrast / Invert Colors, or Dark Mode has zero impact on perception accuracy or
  `stable_hash` stability.
* **System Screen Magnifier Compatibility:** When OS screen magnification (Windows Magnifier, macOS Zoom, GNOME Zoom) is
  active, accessibility APIs continue reporting unmagnified virtual-desktop element bounds while input injection routes
  through the OS compositor's inverse-zoom transform, ensuring `MouseClickAt` lands on the true underlying control
  rather than shifted magnified coordinates.
* **Display Topology Metadata (`DisplayInfo`):** Each `UiSnapshot` header optionally includes the active monitor layout
  table (`display_id`, `bounds`, `scale_factor`, `is_primary`) so downstream multi-monitor orchestrators can reason
  about screen boundaries cleanly.

## 8. Security, Privacy & Execution Guardrails

### 8.1 Credential, Password & Sensitive Field Redaction Engine

Because Optikos bridges raw desktop interfaces directly to external or local AI models, diagnostic logs, and FFI
consumers, any unredacted password, API token, OTP code, or private key visible in the accessibility tree poses an
immediate data-exfiltration risk. `optikos-core` enforces mandatory, non-bypassable redaction during node
normalization—before snapshots ever leave the core boundary or enter diff/serialization buffers.

#### A. Multi-Signal Sensitive Field Detection

A node is classified as sensitive whenever **any** of the following four signals triggers:

1. **Native OS Password Flag (`Capabilities::PASSWORD`):** Set immediately when the OS accessibility provider marks the
   control as protected (`IsPassword = true` on Windows UIA, `AXSecureTextField` on macOS, `ATK_ROLE_PASSWORD_TEXT` /
   `ATK_STATE_SENSITIVE` on Linux).
2. **Semantic Label & Identifier Heuristics:** Case-insensitive token matching on `name`, `description`, or
   `automation_id` for `TextField` / `TextArea` controls containing credential keywords (`password`, `passcode`, `pin`,
   `secret`, `api_key`, `access_token`, `private_key`, `cvv`, `ssn`, `otp`, `2fa`, `recovery_code`), unless explicitly
   overridden by a caller-supplied allowlist rule.
3. **High-Entropy Secret Pattern Scanner (Optional Policy):** When `redact_secret_patterns = true` is enabled in
   `SecurityPolicy`, `optikos-core` scans editable text values against compiled linear-time regex signatures for common
   bearer tokens, PEM private key headers (`-----BEGIN ... PRIVATE KEY-----`), and high-entropy API key prefixes (`sk-`,
   `ghp_`, `AKIA`).
4. **Application-Declared Sensitive Subtrees:** Entire windows or containers belonging to password managers (e.g.,
   1Password, Bitwarden, KeePassXC, macOS Keychain Access) or OS credential prompts (`CredentialUIBroker.exe`,
   `SecurityAgent`, `polkit`) are flagged as protected vault surfaces.

#### B. Redaction Transformation & Invariants

* **Deterministic Mask Replacement:** On any redacted node, `node.value` is replaced at construction time with the
  literal sentinel `"[REDACTED]"`, and `node.name` is scrubbed if the toolkit mirrors typed input into `Name` (as Win32
  edit controls frequently do).
* **Structural Metadata Preserved:** The node's `role`, `capabilities` (`EDITABLE | PASSWORD | FOCUSABLE`), `bounds`,
  `ref_id`, and `stable_hash` remain intact so an authorized workflow can still locate and populate a login field using
  `SetText` without reading pre-existing secret contents.
* **Non-Bypassable Core Enforcement:** Redaction runs inside `optikos-core` prior to `UiSnapshot` emission; neither CLI
  flags nor FFI callers can disable `Capabilities::PASSWORD` redaction.

### 8.2 Application Allowlists, Denylists & Elevation Boundary Enforcement

An unconstrained desktop accessibility engine can inspect and drive every open window on a user's workstation—including
banking tabs, encrypted messaging apps, terminal sessions, and administrative system dialogs. Optikos enforces
process-level access control and OS privilege-boundary rules via a declarative `AccessControlPolicy`.

#### A. Process & Window Scope Filtering (`AccessControlPolicy`)

Callers configure `AccessControlPolicy` at engine initialization (or per session) using normalized executable names,
bundle identifiers, or window title patterns:

| Policy Mode                        | Behavior                                                                                                                                                                                                              | Default Built-In Rules                                                                                                                                                                                             |
|:-----------------------------------|:----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|:-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| **`Denylist` *(Default)***         | Permits perception and actuation across all standard desktop applications except explicitly blocked processes/windows.                                                                                                | Blocks OS lock screens (`LockApp.exe`, `loginwindow`, `gnome-screensaver`), system credential brokers (`CredentialUIBroker.exe`, `SecurityAgent`, `polkit`), and known password vaults unless explicitly opted in. |
| **`Allowlist` *(Strict Sandbox)*** | Blocks all desktop applications by default; only processes matching explicit allowlist entries (`process_name` or `bundle_id`) are visible or actionable.                                                             | Empty by default; ideal for enterprise RPA workers or scoped AI agents restricted to specific target apps.                                                                                                         |
| **`ReadOnly` Process Tag**         | Allows perception (`capture_snapshot`) on designated sensitive applications (e.g., banking browsers, production SSH terminals) while rejecting all `execute_action` calls with `OptikosError::ActionBlockedByPolicy`. | Configurable per process or window title regex.                                                                                                                                                                    |

* **Early Driver-Level Short-Circuit:** When `Desktop` scope traverses top-level windows, denied processes are skipped
  at the window-enumeration header *before* traversing child accessibility nodes, emitting only a minimal stub
  (`WindowContext` with `access_blocked = true`) or omitting the window completely per policy.

#### B. OS Privilege & Elevation Boundary Enforcement

* **No Silent Privilege Escalation:** Optikos runs strictly within the security context of its host user process. On
  Windows, an unelevated `optikos` instance will never bypass User Interface Privilege Isolation (UIPI) to inject
  synthetic input into Administrator/SYSTEM windows (`IntegrityLevel >= High`), returning
  `OptikosError::ElevationBoundaryDenied` instead of hanging or failing silently.
* **Explicit OS Consent & TCC / Accessibility Permissions:** On macOS, the driver verifies `AXIsProcessTrusted()` before
  initialization and surfaces structured diagnostic guidance (`OptikosError::AccessibilityPermissionDenied`) without
  attempting private TCC database manipulation. On Linux Wayland compositors, input injection explicitly negotiates
  standard `org.freedesktop.portal.RemoteDesktop` / `InputCapture` user-consented portals rather than bypassing
  compositor isolation.

### 8.3 Action Rate Limiting, Destructive-Action Gating & Audit Logging

Autonomous agents operating in tight perception-action loops can enter runaway click storms, execute irreversible
destructive actions (file deletion, financial transfers, system shutdowns), or leave zero forensic trail after an
unintended state mutation. Optikos embeds runtime execution throttles, high-risk action gates, and structured audit
logging directly inside `optikos-core`.

#### A. Token-Bucket Rate Limiting & Loop Guards

* **Action Rate Limiter:** `ExecutionGuardPolicy` enforces a configurable token-bucket rate limit
  (`max_actions_per_second`, default `20 actions/sec`; `burst_capacity`, default `5`) across `execute_action` calls.
  Requests exceeding the rate budget either wait up to a bounded throttle window or fail immediately with
  `OptikosError::RateLimitExceeded`.
* **Identical-Action Loop Breaker:** If an automated caller dispatches the exact same `(Action, stable_hash)` pair more
  than `max_consecutive_identical_actions` times (default `5`) within a `3,000 ms` window without an intervening tree
  mutation, the core aborts with `OptikosError::ActionLoopDetected` to break infinite agent retry loops.
* **Emergency Hardware Kill-Switch:** Moving the physical mouse cursor rapidly into the primary display's `(0, 0)`
  corner (when `enable_corner_abort = true`) or pressing a configurable global abort chord immediately halts in-flight
  multi-step actuation sequences with `OptikosError::UserAborted`.

#### B. Destructive-Action Gating (`ConfirmationHook`)

When `require_confirmation_for_destructive = true` is active, `optikos-core` inspects the target node's semantic labels
(`name`, `description`) and owning dialog context against a configurable destructive-keyword classifier (`Delete`,
`Remove permanently`, `Format`, `Erase`, `Uninstall`, `Purchase`, `Transfer`, `Send`, `Shut down`, `Restart`) as well as
high-risk OS key chords (`Alt+F4`, `Cmd+Q`, `Shift+Delete`). Matching actions suspend prior to OS dispatch and invoke a
host-registered `ConfirmationHook` callback (returning `Allow`, `Deny`, or `Timeout`), failing with
`OptikosError::ConfirmationDenied` if rejected or unconfirmed.

#### C. Append-Only Structured Audit Trail

* **Tamper-Evident JSONL Event Log:** When `audit_log_path` is configured, every `capture_snapshot` and `execute_action`
  invocation appends a structured audit record containing monotonic UTC timestamp, `session_id`, caller identity, target
  `process_name`, `stable_hash`, `role`, `Action` variant, `ActionOutcome`, and `elapsed_ms`.
* **Strict Secret Exclusion in Audit Logs:** Text payloads passed to `SetText` / `AppendText` on `PASSWORD` or redacted
  fields are logged strictly as `"[REDACTED]"` (with character length only, e.g., `len=16`), ensuring diagnostic audit
  files never leak user credentials on disk.

### 8.4 Memory Zeroization, IPC Isolation & Untrusted Tree Hardening

Because Optikos ingests live accessibility trees from arbitrary third-party applications—including untrusted web pages
inside browsers and Electron containers—the engine treats all incoming OS accessibility strings, attributes, and tree
topologies as adversarial untrusted input.

#### A. Cryptographic Memory Zeroization of Sensitive Payloads

* **Zero-on-Drop Secret Buffers:** Any transient string buffer holding text destined for a `PASSWORD` field (via
  `SetText` or `AppendText`) is wrapped in a `Zeroizing` memory guard that overwrites the backing heap allocation with
  zeros (`volatile_write` / `SecureZeroMemory` semantics) immediately upon dispatch completion or error return,
  preventing secrets from lingering in freed heap pages or swap files.
* **No Secret Retention in `HandleRegistry` or Diff History:** Snapshot ring buffers and incremental diff histories
  store post-redaction `UiNode` records exclusively; raw unredacted credential values are never cached across frames.

#### B. Untrusted Accessibility Tree & Prompt-Injection Hardening

Malicious websites or documents can embed hidden offscreen text nodes containing adversarial instructions (indirect
prompt injection) or craft pathological cyclic/deeply nested DOM trees intended to exhaust host memory:

* **Resource & String Length Caps:** Every string attribute (`name`, `value`, `description`) ingested from an OS driver
  is truncated at a hard per-field byte ceiling (`max_field_bytes`, default `8,192` bytes for `value` and `1,024` bytes
  for `name`/`description`, aligned on valid UTF-8 codepoint boundaries) to defeat multi-megabyte DOM attribute memory
  bombs.
* **Cycle Detection & Depth Ceilings:** Drivers maintain a visited native-handle/runtime-ID set during traversal and
  enforce `max_depth` (default `64`) and `max_nodes` (default `15,000`), preventing infinite recursion on malformed
  custom accessibility providers.
* **Untrusted Content Provenance Tagging (`TRUSTED_CHROME` vs. `UNTRUSTED_CONTENT`):** Nodes originating inside
  `Role::Document` / `Role::WebArea` subtrees carry an `UNTRUSTED_CONTENT` provenance marker in `platform_meta`,
  enabling downstream AI orchestrators to isolate untrusted webpage text from trusted native OS controls during LLM
  prompt assembly.

#### C. Local IPC & FFI Boundary Hardening

* **No Implicit Network Listeners:** `optikos-core` and `optikos-cli` never bind TCP/UDP network sockets by default.
  Local daemon mode (when explicitly enabled) communicates strictly over OS-authenticated local channels—Named Pipes
  with current-user DACL ACLs on Windows, or `0600` mode Unix Domain Sockets (`$XDG_RUNTIME_DIR/optikos.sock` /
  `/tmp/optikos-$UID.sock`) on Linux and macOS—rejecting connections from any other UID/SID.
* **FFI Pointer & Bounds Validation:** Every C-ABI entry point validates non-null pointers, UTF-8 validity, and
  caller-supplied buffer lengths before constructing Rust slices, catching panics at the FFI boundary (`catch_unwind`)
  so an invalid host call returns a structured error code rather than aborting the host process.

## 9. Serialization, FFI & Integration Interfaces

### 9.1 Token-Optimized Text DSL vs. Structured JSON / Binary Wire Formats

Different consumers of Optikos optimize for fundamentally different budgets: LLM agents pay per input token and degrade
on deeply nested JSON punctuation, whereas programmatic orchestrators, IPC daemons, and FFI hosts require strongly typed
schemas and sub-millisecond serialization. `optikos-core` supports three deterministic output representations
(`OutputFormat`) from the exact same `UiSnapshot` and `SnapshotDelta` structures.

#### A. Format Comparison Matrix

| Format                | Identifier                          | Primary Consumer                                               | Size / Overhead Profile                       | Key Characteristics                                                                                                                                    |
|:----------------------|:------------------------------------|:---------------------------------------------------------------|:----------------------------------------------|:-------------------------------------------------------------------------------------------------------------------------------------------------------|
| **Compact Text DSL**  | `OutputFormat::CompactDsl`          | LLMs, Vision-Language Models, CLI human inspection             | **70%–85% fewer tokens** than equivalent JSON | Indentation-scoped line-per-node layout (`@ref [Role] "name" = "value" {flags} (x,y,w,h) #hash`), omitting empty attributes and redundant punctuation. |
| **Structured JSON**   | `OutputFormat::Json` / `JsonPretty` | Web runtimes, Python/TypeScript SDKs, audit logs               | Standard UTF-8 JSON                           | Full schema fidelity (`UiSnapshot`, `SnapshotDelta`, `ActionOutcome`), deterministic field ordering, and optional `omit_null_fields` compaction.       |
| **Binary Wire Frame** | `OutputFormat::Binary`              | High-frequency IPC daemons, C-ABI shared memory, local engines | **< 0.15 ms** encode/decode for 2,000 nodes   | Versioned header (`magic`, `schema_version`, `byte_len`, `crc32`) followed by canonical little-endian binary encoding (MessagePack / Bincode layout).  |

#### B. Compact Text DSL Grammar & Token Budget Controls

* **Line-Level Grammar:** Each surviving semantic node renders on a single indented line:
  `  @14 [Button] "Submit Order" {clickable,focused} (420,610,120,36) #9f4b2a1c08e3d711`
    * Optional segments (`"value"`, `{flags}`, `(bounds)`, `#hash`) are suppressed individually via `DslRenderOptions`
      when the caller does not need spatial coordinates or cross-snapshot hashes, further cutting prompt size.
* **Header & Delta Rendering:** Snapshots open with a single metadata header line
  (`# snapshot=42 app="chrome.exe" title="Checkout" viewport=1920x1080 nodes=84`), and incremental `SnapshotDelta`
  payloads render only `ADDED`, `REMOVED`, and `MODIFIED` node lines rather than re-emitting unchanged subtrees.
* **Strict Token Ceiling (`max_estimated_tokens`):** When an LLM caller specifies a prompt token budget (e.g.,
  `max_estimated_tokens = 2048`), the serializer truncates low-priority offscreen/non-interactive leaves first and
  appends a summary footer (`... [truncated 312 offscreen nodes; narrow scope or query subtree]`) so model context
  windows never overflow unpredictably.

### 9.2 Zero-Copy C-ABI Foreign Function Interface (`optikos-ffi`)

To enable native integration across C, C++, Kotlin/JVM (JNI / Panama FFM), Python (`ctypes` / `cffi`), Swift, and C#
without spawning subprocesses or paying pipe-serialization latency, `optikos-ffi` exposes a stable, panic-safe
C99-compatible ABI (`liboptikos.dll` / `liboptikos.so` / `liboptikos.dylib`).

#### A. Opaque Handle Lifecycle & Thread-Safety Guarantees

* **Opaque Session Pointer (`OptikosEngine*`):** Callers initialize an engine instance via
  `optikos_engine_new(config_json_ptr, config_len, out_engine_ptr)` and release all native OS drivers, background event
  threads, and cached handles deterministically via `optikos_engine_free(engine_ptr)`.
* **Multi-Thread Reentrancy:** `OptikosEngine*` is safe to share across host threads (`Send + Sync` internally).
  Platform drivers automatically marshal COM/STA or main-thread accessibility calls onto dedicated OS worker threads so
  host GUI threads never deadlock.
* **ABI Versioning & Feature Probing:** `optikos_abi_version()` returns a packed `(major, minor, patch)` integer, and
  `optikos_capabilities_flags()` reports compiled platform drivers and active OS permissions before the host allocates
  session state.

#### B. Zero-Copy Buffer Ownership & Error Reporting Model

To eliminate double-copying multi-kilobyte snapshot payloads across the FFI boundary:

| C-ABI Symbol              | Signature Role                                               | Memory Ownership & Lifetime Contract                                                                                                  |
|:--------------------------|:-------------------------------------------------------------|:--------------------------------------------------------------------------------------------------------------------------------------|
| **`OptikosSlice`**        | `{ const uint8_t* ptr; size_t len; }`                        | Read-only borrowed view passed *from* host *to* Optikos for input strings/buffers; valid only for the duration of the FFI call.       |
| **`OptikosBuffer`**       | `{ uint8_t* ptr; size_t len; size_t cap; uint32_t format; }` | Heap-allocated output buffer owned by Rust and handed directly to the host for zero-copy reading (`CompactDsl`, `Json`, or `Binary`). |
| **`optikos_buffer_free`** | `(OptikosBuffer buf) -> void`                                | Must be called by the host once it finishes reading `OptikosBuffer` so Rust frees the exact backing allocation.                       |
| **`optikos_last_error`**  | `(OptikosEngine* engine) -> OptikosSlice`                    | Thread-local UTF-8 diagnostic message populated whenever any FFI function returns a non-zero `OptikosStatus` error code.              |

* **Panic Isolation Boundary:** Every `extern "C"` entry point wraps execution inside `std::panic::catch_unwind`. If an
  internal invariant ever panics, the boundary catches it, records the diagnostic string in thread-local storage, and
  returns `OPTIKOS_STATUS_INTERNAL_PANIC` rather than unwinding across C stack frames.

### 9.3 Command-Line Interface (`optikos-cli`) & Daemon IPC Protocol

`optikos-cli` provides both an immediate stateless command-line utility for shell scripts and human debugging, and a
stateful local background daemon (`optikos daemon`) that preserves `HandleRegistry` state, live OS handles, and
accessibility event subscriptions across rapid multi-step agent turns.

#### A. Core CLI Command Surface

| Command                | Arguments & Flags                                                                                      | Behavior                                                                                                                                      |
|:-----------------------|:-------------------------------------------------------------------------------------------------------|:----------------------------------------------------------------------------------------------------------------------------------------------|
| **`optikos snapshot`** | `--scope <active\|desktop\|pid\|title>`, `--format <dsl\|json\|binary>`, `--delta`, `--max-tokens <N>` | Captures the semantic UI tree for the target scope and writes serialized output to `stdout` (or `--out <path>`).                              |
| **`optikos query`**    | `<selector_dsl>`, `--scope <...>`, `--json`                                                            | Evaluates a `SelectorQuery` expression against the target scope and prints all matching nodes (`@ref`, `#stable_hash`, bounds, capabilities). |
| **`optikos act`**      | `<action_verb> <target> [payload]`, `--hardware`, `--settle <policy>`                                  | Dispatches a single action (`click`, `set-text`, `toggle`, `select`, `scroll`, `key`, `focus`) and outputs the structured `ActionOutcome`.    |
| **`optikos watch`**    | `--scope <...>`, `--events <focus,window,structure,property,alert>`                                    | Streams real-time `UiEvent` records as newline-delimited JSON (`JSONL`) to `stdout` until interrupted.                                        |
| **`optikos doctor`**   | `--verbose`                                                                                            | Checks OS accessibility permissions (UIA, AT-SPI2 D-Bus, macOS TCC trust), active display DPI topology, and driver health.                    |
| **`optikos daemon`**   | `--socket <path>`, `--idle-timeout <sec>`                                                              | Starts the persistent local IPC server so sequential CLI invocations reuse cached OS handles without cold-start COM/D-Bus initialization.     |

#### B. Persistent Daemon & Length-Prefixed IPC Wire Protocol

When `optikos-cli` runs with `--daemon` (or detects an active local daemon socket), it avoids per-command OS driver
initialization overhead (`~15–40 ms` saved per turn) and maintains continuous `@ref` / `#stable_hash` handle continuity
across turns:

* **Framing:** Length-prefixed binary frames (`[u32_le payload_length][u8 format_tag][payload_bytes]`) over
  OS-authenticated local Named Pipes (Windows) or `0600` Unix Domain Sockets (Linux/macOS).
* **Multiplexed Request-Response & Event Push:** Each request carries a `u64 request_id`, allowing concurrent
  `capture_snapshot` and `execute_action` calls alongside asynchronous `UiEvent` push frames over a single duplex
  connection.
* **Exit Codes:** Standardized process exit codes (`0` = success, `2` = invalid arguments/selector syntax, `3` = target
  not found/ambiguous, `4` = occluded/invalid control state, `5` = security/policy/permission denied, `10` = internal
  driver error) enable deterministic shell scripting without parsing error strings.

### 9.4 Host Language Bindings & AI Orchestrator Integration Patterns

Optikos is intentionally decoupled from any single LLM vendor, agent framework, or host programming language. Thin
idiomatic wrappers sit atop `optikos-ffi` (for in-process zero-copy access) or `optikos-cli` / daemon IPC (for
out-of-process tool calling), exposing a uniform perception-action contract.

#### A. Host Language Integration Tiers

| Integration Target                 | Transport Layer                                                           | Recommended Usage Pattern                                                                                                                              |
|:-----------------------------------|:--------------------------------------------------------------------------|:-------------------------------------------------------------------------------------------------------------------------------------------------------|
| **Native Rust Hosts**              | Direct Cargo dependency on `optikos-core` (`OptikosEngine`)               | Zero-overhead in-process calls; full access to typed `UiSnapshot`, `SnapshotDelta`, `SelectorQuery`, and `EventStream` channels.                       |
| **JVM / Kotlin Desktop Hosts**     | Java Panama Foreign Function & Memory (FFM) API or JNI over `optikos-ffi` | Direct `OptikosBuffer` reading via `MemorySegment` without intermediate JSON string allocation; ideal for native desktop runtimes.                     |
| **Python AI Orchestrators**        | `ctypes` / `cffi` wrapper over `optikos-ffi` (or MCP stdio bridge)        | Sub-millisecond snapshot retrieval inside local model loops; passes `CompactDsl` strings directly into LLM context windows.                            |
| **TypeScript / Node / MCP Agents** | Model Context Protocol (MCP) stdio/IPC adapter backed by `optikos daemon` | Exposes `desktop_snapshot`, `desktop_query`, `desktop_act`, and `desktop_watch` as standard JSON-Schema tool definitions for any MCP-compatible model. |

#### B. Canonical Perception-Action Loop & Token-Saving Patterns

To minimize end-to-end latency and LLM token consumption in autonomous desktop workflows, orchestrators follow a
three-phase execution pattern:

1. **Initial Grounding (`CompactDsl` Snapshot):** Capture the target window (`CaptureScope::ActiveWindow` or
   `ProcessName`) in `CompactDsl` format. The model receives a clean, indented list of interactive controls tagged with
   `@ref` and `#stable_hash`.
2. **Scoped Actuation & Settlement:** The model emits a structured tool call (`Click(@14)` or
   `SetText(role=TextField && name~="Search", "invoice")`) with `SettlePolicy::UntilTreeQuiet`. Optikos executes the
   semantic pattern (falling back to hardware synthesis only if needed), waits for UI mutations to settle, and returns
   `ActionOutcome`.
3. **Delta-Only Continuation (`SnapshotDelta`):** On subsequent turns, the orchestrator requests `capture_delta` instead
   of a full tree dump. If only a status badge or list selection changed, the prompt receives a 3-line diff (`MODIFIED`,
   `ADDED`, `REMOVED`) rather than re-transmitting hundreds of unchanged controls—falling back to a full snapshot only
   when `requires_full_resync = true` (such as after a window switch or major navigation).

## 10. Platform Driver Specifications (Windows, Linux, macOS)

### 10.1 Windows Driver (`optikos-win`) — UI Automation & Win32 Input

The Windows driver targets Windows 10 (1809+) and Windows 11, pairing the native COM **Microsoft UI Automation (
`IUIAutomation`)** framework with Win32 window-management and hardware input synthesis APIs (`SendInput`).

#### A. COM Threading & Single-Pass `IUIAutomationCacheRequest` Traversal

* **Dedicated MTA/STA Worker Thread:** Because UIA calls against out-of-process HWND providers can deadlock if invoked
  directly on a thread pumping single-threaded COM messages, `optikos-win` runs all UIA tree walks and event
  subscriptions on a dedicated background worker thread initialized with `COINIT_MULTITHREADED` (`MTA`), communicating
  with callers over bounded message channels.
* **Batched Property Prefetching:** Before walking a window subtree, the driver constructs an
  `IUIAutomationCacheRequest` configured with `TreeScope_Subtree` (or depth-bounded `TreeScope_Children`) and
  `AutomationElementMode_None` where cached properties suffice, prefetching `ControlType`, `Name`, `AutomationId`,
  `ClassName`, `BoundingRectangle`, `IsEnabled`, `IsOffscreen`, `IsKeyboardFocusable`, `HasKeyboardFocus`, `IsPassword`,
  `RuntimeId`, and active control patterns (`Value`, `Toggle`, `SelectionItem`, `ExpandCollapse`, `RangeValue`,
  `Scroll`, `Grid`, `Table`) in a single cross-process RPC round-trip.
* **Legacy MSAA Fallback Bridge:** For older Win32 controls (custom-drawn toolbars, legacy MFC/VB6 grids) that expose
  incomplete UIA trees, the driver automatically queries `LegacyIAccessiblePattern` (`IAccessible`) to recover missing
  roles, names, and default actions.

#### B. Control Pattern Dispatch & Win32 Hardware Input Fallback

* **Semantic Pattern Execution:** Primary actions invoke native UIA interfaces directly—`InvokePattern::Invoke()`,
  `TogglePattern::Toggle()`, `SelectionItemPattern::Select()`, `ExpandCollapsePattern::Expand()` / `Collapse()`,
  `ValuePattern::SetValue()`, `RangeValuePattern::SetValue()`, and `ScrollPattern::Scroll()` / `SetScrollPercent()`.
* **Coordinate Hardware Synthesis (`SendInput`):** When `ActionMode::HardwareFallback` triggers, the driver validates
  window foreground state (`SetForegroundWindow` with `AttachThreadInput` fallback), converts virtual-desktop physical
  pixel coordinates into normalized `[0, 65535]` absolute mouse space
  (`MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`), and dispatches atomic `INPUT` arrays
  (`MOUSEEVENTF_LEFTDOWN` / `LEFTUP`, `MOUSEEVENTF_WHEEL`, `KEYEVENTF_UNICODE`, or virtual-key `KEYEVENTF_SCANCODE`
  events).
* **UIPI & Elevation Detection:** Before dispatching input to an `HWND`, the driver queries the target process token's
  integrity level (`GetTokenInformation(TokenIntegrityLevel)`); if the target runs at a higher integrity level (`High` /
  `System`) than the unelevated host, it immediately fails fast with `OptikosError::ElevationBoundaryDenied`.

### 10.2 Linux Driver (`optikos-linux`) — AT-SPI2 D-Bus, X11 & Wayland Portals

The Linux driver targets modern X11 and Wayland desktop sessions (GNOME, KDE Plasma, wlroots-based compositors),
unifying semantic perception via the **AT-SPI2 (Assistive Technology Service Provider Interface)** D-Bus protocol with
display-server-aware input synthesis across X11 and XDG Desktop Portals.

#### A. AT-SPI2 D-Bus Discovery, Tree Caching & Semantic Actions

* **Accessibility Bus Resolution:** At initialization, `optikos-linux` queries `org.a11y.Bus.GetAddress` on the
  session D-Bus (honoring `AT_SPI_BUS_ADDRESS` when set) and establishes an asynchronous `zbus` connection to
  `org.a11y.atspi.Registry` (`Desktop` root object).
* **Batched `GetItems` Tree Retrieval:** Rather than making recursive per-node D-Bus round-trips across thousands of
  GTK/Qt/Chromium widgets, the driver invokes `org.a11y.atspi.Cache.GetItems` where supported by the toolkit bridge, and
  falls back to bounded asynchronous batched `GetChildren` / `GetState` / `GetExtents` pipelines
  (`ATSPI_COORD_TYPE_SCREEN`) for legacy providers.
* **Toolkit Accessibility Activation:** For Electron and Chromium applications on Linux that require explicit
  accessibility activation, the driver toggles `org.a11y.Status.ScreenReaderEnabled` / `IsEnabled` on the session bus if
  inactive, prompting Chromium/GTK/Qt bridges to expose their full semantic trees.
* **AT-SPI2 Interface Action Dispatch:** Semantic actions map directly to `org.a11y.atspi.Action.DoAction` (matching
  canonical action names such as `click`, `press`, `toggle`, `expand`), `org.a11y.atspi.EditableText.SetTextContents` /
  `InsertText`, `org.a11y.atspi.Selection.SelectChild`, and `org.a11y.atspi.Value.SetCurrentValue`.

#### B. Display-Server Backend Routing (X11 vs. Wayland Portals)

Because Wayland compositors isolate global window coordinates and block arbitrary client-injected pointer/keyboard
events by default, the Linux driver dynamically selects the active display backend at runtime (`XDG_SESSION_TYPE`):

| Capability                          | X11 Backend (`XTest` / `EWMH`)                                                                                    | Wayland Backend (`XDG Desktop Portal` / Compositor Protocol)                                                                                                                                                                                                       |
|:------------------------------------|:------------------------------------------------------------------------------------------------------------------|:-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| **Window Enumeration & Activation** | Queries `_NET_CLIENT_LIST`, `_NET_ACTIVE_WINDOW`, `_NET_WM_PID`, and window frame extents via XCB/X11 atoms.      | Enumerates top-level application windows via AT-SPI2 `Application` / `Frame` accessible objects and requests activation via `org.freedesktop.portal.Request` / XDG activation tokens.                                                                              |
| **Global Screen Coordinates**       | Direct root-window screen coordinates via `ATSPI_COORD_TYPE_SCREEN` and `XTranslateCoordinates`.                  | Uses compositor-reported screen extents from AT-SPI2 (`ATSPI_COORD_TYPE_SCREEN`) when exposed, or window-relative `ATSPI_COORD_TYPE_WINDOW` coordinates mapped into portal pointer space.                                                                          |
| **Hardware Input Fallback**         | Dispatches `XTestFakeMotionEvent`, `XTestFakeButtonEvent`, and `XTestFakeKeyEvent` via the X11 `XTEST` extension. | Negotiates a user-consented `org.freedesktop.portal.RemoteDesktop` session (`NotifyPointerMotionAbsolute`, `NotifyPointerButton`, `NotifyKeyboardKeycode`)—or uses `uinput` / `zwlr_virtual_pointer_v1` only when explicitly permitted by host environment policy. |

### 10.3 macOS Driver (`optikos-mac`) — Accessibility API (`AXUIElement`) & Quartz Events

The macOS driver targets macOS 13 (Ventura) and later across Apple Silicon and Intel architectures, combining the
CoreFoundation **Accessibility API (`HIServices` / `AXUIElementRef`)** with **CoreGraphics Quartz Event Services (
`CGEvent`)** and AppKit window metadata.

#### A. TCC Permission Verification & Batched `AXUIElement` Traversal

* **Privacy & TCC Trust Gate:** At initialization, `optikos-mac` calls `AXIsProcessTrustedWithOptions`
  (without prompting unless requested by the caller) to verify Accessibility permission under Privacy & Security,
  returning `OptikosError::AccessibilityPermissionDenied` with bundle-specific diagnostic guidance when untrusted.
* **Electron & Chromium Manual Tree Activation:** Unlike native AppKit/SwiftUI views, Chromium and Electron applications
  on macOS keep their accessibility bridge dormant until the `AXManualAccessibility` attribute is explicitly set to
  `true` (`kCFBooleanTrue`) on the application's top-level `AXUIElementRef`. The driver automatically sets
  `AXManualAccessibility = true` (and `AXEnhancedUserInterface = true` where supported) upon encountering
  Chromium/Electron bundle identifiers.
* **Batched Attribute Fetching (`AXUIElementCopyMultipleAttributeValues`):** To avoid high-latency Mach IPC round-trips
  per property, the driver fetches `kAXRoleAttribute`, `kAXSubroleAttribute`, `kAXTitleAttribute`,
  `kAXDescriptionAttribute`, `kAXIdentifierAttribute`, `kAXValueAttribute`, `kAXEnabledAttribute`,
  `kAXFocusedAttribute`, `kAXPositionAttribute`, `kAXSizeAttribute`, `kAXChildrenAttribute`, and
  `kAXVisibleChildrenAttribute` in a single batched call per node, prioritizing `kAXVisibleChildrenAttribute` on large
  tables and outlines to bypass offscreen virtualized rows.
* **Per-Application IPC Timeout (`AXUIElementSetMessagingTimeout`):** Every application handle is configured with
  `AXUIElementSetMessagingTimeout(app_ref, timeout_secs)` matching `per_call_ipc_timeout_ms` so a hung or beachballing
  target app never stalls the traversal worker.

#### B. `AXAction` Dispatch & Quartz `CGEvent` Synthesis

* **Semantic Accessibility Actions:** Primary actions invoke `AXUIElementPerformAction` (`kAXPressAction`,
  `kAXConfirmAction`, `kAXIncrementAction`, `kAXDecrementAction`, `kAXShowMenuAction`, `kAXRaiseAction`) and
  `AXUIElementSetAttributeValue` (`kAXValueAttribute`, `kAXSelectedAttribute`, `kAXFocusedAttribute`) directly on the
  retained `AXUIElementRef`.
* **CoreGraphics Hardware Input Fallback (`CGEvent`):** When coordinate synthesis is required, the driver activates the
  owning `NSRunningApplication`, converts top-left global Quartz display coordinates (accounting for Retina
  `backingScaleFactor`), and posts synthesized `CGEventCreateMouseEvent` (`kCGEventMouseMoved`, `kCGEventLeftMouseDown`,
  `kCGEventLeftMouseUp`, `kCGEventScrollWheel`) and `CGEventCreateKeyboardEvent` (`CGEventKeyboardSetUnicodeString` for
  arbitrary UTF-16 text) events to `kCGHIDEventTap`.
* **System-Wide Menu Bar & Dock Access:** Using `AXUIElementCreateSystemWide()`, the driver exposes macOS's global
  top-of-screen `AXMenuBar` and `Dock` as first-class queryable containers even when the owning application window is
  minimized or off-center.

### 10.4 Cross-Platform Capability Parity Matrix & Graceful Degradation Rules

Because Windows UIA, Linux AT-SPI2, and macOS Accessibility expose different native primitives and security models,
`optikos-core` enforces a strict parity contract so cross-platform callers never encounter platform-specific crashes or
silent no-ops.

#### A. Platform Capability Parity Matrix

| Feature / Primitive                | Windows (`UIA` + `Win32`)                                                              | Linux (`AT-SPI2` + `X11` / `Wayland`)                          | macOS (`AXUIElement` + `CGEvent`)                                          |
|:-----------------------------------|:---------------------------------------------------------------------------------------|:---------------------------------------------------------------|:---------------------------------------------------------------------------|
| **Batched Tree Property Fetch**    | Native (`IUIAutomationCacheRequest`)                                                   | Native (`org.a11y.atspi.Cache.GetItems` + batched D-Bus)       | Native (`AXUIElementCopyMultipleAttributeValues`)                          |
| **Native Persistent Element ID**   | `GetRuntimeId()` integer array                                                         | D-Bus object path + unique bus name                            | Retained `AXUIElementRef` + `AXIdentifier` (supplemented by `stable_hash`) |
| **Semantic Pattern Execution**     | `Invoke`, `Toggle`, `Value`, `SelectionItem`, `ExpandCollapse`, `RangeValue`, `Scroll` | `Action.DoAction`, `EditableText`, `Selection`, `Value`        | `AXUIElementPerformAction` & `AXUIElementSetAttributeValue`                |
| **Coordinate Hardware Input**      | `SendInput` (virtual-desktop normalized)                                               | `XTest` (X11) / `RemoteDesktop` Portal (Wayland)               | `CGEvent` (`kCGHIDEventTap`)                                               |
| **Global Screen Coordinates**      | Full virtual-desktop pixels (Per-Monitor V2 DPI)                                       | Full screen pixels on X11; compositor/window-mapped on Wayland | Global Quartz top-left coordinates (Retina-normalized)                     |
| **Virtualized Item Realization**   | `VirtualizedItemPattern::Realize()` + `ScrollItemPattern`                              | Bounded `ScrollFind` viewport loop                             | `kAXVisibleChildrenAttribute` + bounded `ScrollFind`                       |
| **Real-Time Event Subscriptions**  | `IUIAutomationEventHandler` / `FocusChanged` / `StructureChanged`                      | AT-SPI2 D-Bus signals (`object:*`, `window:*`, `focus:`)       | `AXObserverCreate` + `CFRunLoop` notifications                             |
| **Electron / Chromium Activation** | Automatic on root document query                                                       | `org.a11y.Status.ScreenReaderEnabled` / `IsEnabled`            | `AXManualAccessibility = true` on app `AXUIElementRef`                     |

#### B. Graceful Degradation & Capability-Driven Fallback Rules

Whenever an OS driver encounters an unsupported primitive on a specific platform or toolkit, it degrades
deterministically through four rules rather than failing unexpectedly:

1. **Missing Native Runtime ID $\rightarrow$ Structural `stable_hash` Anchoring:** On macOS (where `AXUIElementRef`
   lacks a universal persistent integer runtime ID across process boundaries) or Linux widgets without D-Bus cache
   paths, `HandleRegistry` resolves targets primarily via `stable_hash` and `PathHint` re-anchoring.
2. **Unsupported Semantic Pattern $\rightarrow$ Bounding-Box Center Hardware Fallback:** When a control advertises
   `CLICKABLE` or `EDITABLE` (e.g., a custom Flutter, Unity, or raw SDL widget) without exposing a native `Invoke` or
   `EditableText` interface, `optikos-core` automatically falls back to `MouseClickAt(bounds.center)` + `TypeUnicode`
   (unless `ActionMode::SemanticOnly` was requested).
3. **Restricted Wayland Global Coordinates $\rightarrow$ Window-Relative Portal Dispatch:** On Wayland compositors that
   withhold global screen coordinates for background windows, `optikos-linux` activates the target window first
   and translates window-local `BoundingBox` offsets into active-window portal coordinates.
4. **Unsupported OS Capability $\rightarrow$ Explicit `UnsupportedOnPlatform` Status:** If a caller explicitly requests
   an operation prohibited by OS architecture (such as `ActionMode::HardwareFallback` on a headless Wayland session
   without a RemoteDesktop portal, or `MoveWindow` on a platform window refusing programmatic geometry changes), the
   driver returns `OptikosError::UnsupportedOnPlatform` immediately with a clear diagnostic reason.

## 11. Testing, Benchmarking & Implementation Roadmap

### 11.1 Deterministic Testing Architecture, Mock Platform Drivers & Golden Fixtures

Because live OS desktop environments are inherently stateful, slow, and difficult to reproduce across headless CI
runners, Optikos separates pure semantic logic verification from live OS integration testing using a three-tier test
harness.

#### A. Tier 1: Deterministic Mock Driver (`optikos-mock-driver`) & Core Unit Tests

* **In-Memory Virtual Accessibility Tree:** `optikos-mock-driver` implements the exact `PlatformDriver` trait against a
  deterministic, JSON-serializable virtual desktop fixture, simulating native runtime IDs, bounding boxes, capabilities,
  z-order occlusion, focus transitions, latency injection, and simulated IPC timeouts.
* **Pipeline & Invariant Coverage:** Every stage of the `optikos-core` pipeline—7-stage semantic pruning, `stable_hash`
  determinism across sibling insertions, `SnapshotDelta` Myers diffing, `SelectorQuery` recursive descent parsing,
  `HandleRegistry` stale-handle re-anchoring, password/secret redaction, rate limiting, and `CompactDsl` / `Binary`
  serialization—runs in under `500 ms` across hundreds of deterministic unit tests with zero OS GUI dependencies.

#### B. Tier 2: Golden Snapshot Fixtures & Property-Based Fuzzing

* **Real-World Captured Tree Fixtures:** Anonymized, redacted raw accessibility tree dumps captured from representative
  desktop applications (Chromium/Electron workspaces, native Win32/GTK/Cocoa settings panels, multi-thousand-row
  virtualized tables, and multi-monitor layouts) serve as golden fixtures to prevent regressions in pruning ratios, role
  normalization, and token budgets.
* **Parser & Untrusted-Tree Fuzzing:** Property-based and coverage-guided fuzzers target the `SelectorQuery` DSL parser,
  C-ABI FFI slice boundaries, and adversarial raw node trees (cyclic parent/child references, invalid UTF-8 sequences,
  extreme nesting depth, and zero-area overlapping boxes) to guarantee zero panics and bounded memory consumption.

#### C. Tier 3: Cross-Platform Headless & Virtual-Display Integration Suite

* **Controlled Testbed Application (`optikos-testapp`):** A lightweight, cross-platform native/webview test harness
  exposing deterministic buttons, text fields, password inputs, virtualized scroll lists, modal dialogs, and occluded
  overlays runs inside CI virtual displays (Windows Server / GitHub Actions desktop session, Linux `Xvfb` +
  `dbus-run-session` + AT-SPI2 registry, and macOS CI runner with Accessibility TCC pre-authorized) to validate
  end-to-end semantic pattern execution, hardware input fallback, and real-time `EventStream` delivery.

### 11.2 Latency, Memory & Token-Efficiency Benchmarking Suite

To ensure Optikos meets strict real-time responsiveness and context-window efficiency targets across commodity hardware,
the repository includes an automated `Criterion.rs` micro-benchmark suite alongside an end-to-end macro-benchmark
harness.

#### A. Performance Budgets & Target Service-Level Objectives (SLOs)

| Benchmark Workload                | Measured Scope                                                                | Target p50           | Target p99           | Memory / Size Budget                          |
|:----------------------------------|:------------------------------------------------------------------------------|:---------------------|:---------------------|:----------------------------------------------|
| **Core Pruning & Hashing**        | 3,000 raw nodes $\rightarrow$ pruned `UiSnapshot` + `stable_hash` (in-memory) | `< 1.2 ms`           | `< 2.5 ms`           | `< 1.5 MB` peak scratch allocation            |
| **Incremental Tree Diff**         | 1,000-node baseline vs. mutated snapshot (`SnapshotDelta`)                    | `< 0.4 ms`           | `< 0.9 ms`           | Zero heap growth on steady-state polls        |
| **Native Window Snapshot**        | Live medium-complexity app (`~400` raw nodes, e.g., Settings / Editor)        | `< 12 ms`            | `< 25 ms`            | `< 4 MB` transient working set                |
| **Heavy Browser / Electron DOM**  | Live complex web workspace (`~3,500` raw nodes)                               | `< 35 ms`            | `< 65 ms`            | `< 12 MB` transient working set               |
| **Semantic Action Dispatch**      | `Invoke` / `SetText` + `UntilTreeQuiet` (`50 ms` quiet window)                | `< 65 ms`            | `< 110 ms`           | Zero leaked OS handles across 10k cycles      |
| **Compact DSL Token Compression** | `CompactDsl` output vs. raw unpruned JSON accessibility dump                  | **>= 75% reduction** | **>= 70% reduction** | Preserves 100% of visible actionable controls |

#### B. Continuous Regression & Leak Detection Gates

* **Statistical CI Regression Tracking:** `Criterion.rs` benchmarks run against pinned golden fixtures on every release
  candidate, flagging any statistically significant latency regression exceeding `10%` in pruning, diffing, selector
  matching, or binary/DSL serialization.
* **Long-Horizon Handle & Memory Soak Test:** A 10,000-iteration perception-action soak loop runs under OS handle
  counters and allocator instrumentation (`GetProcessHandleCount` on Windows, `/proc/self/fd` on Linux, `task_info` Mach
  port counts on macOS) to verify zero COM reference leaks, zero D-Bus proxy accumulation, and zero `CFRelease`
  omissions.

### 11.3 Phased Implementation Milestones & Release Criteria

Optikos follows a staged, milestone-gated rollout so each layer—core semantic data models, native OS drivers, FFI/daemon
interfaces, and production hardening—ships with verified test and benchmark guarantees.

#### A. Delivery Phases & Scope

| Phase                                                | Target Deliverable                                           | Core Scope & Capabilities                                                                                                                                                                                                                                             | Exit & Release Criteria                                                                                                                                                 |
|:-----------------------------------------------------|:-------------------------------------------------------------|:----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|:------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| **Phase 1: Core Engine & Mock Harness**              | `optikos-core` (`v0.1`)                                      | Canonical `UiNode`, `Capabilities` bitmask, 7-stage semantic pruning, `stable_hash` fingerprinting, `SnapshotDelta` diffing, `SelectorQuery` DSL parser, `HandleRegistry`, redaction engine, `CompactDsl` / `Json` / `Binary` serializers, and `optikos-mock-driver`. | 100% pass rate on Tier 1/Tier 2 unit and golden fixture tests; core pruning `< 1.2 ms` p50 on 3,000-node fixtures; zero panics under fuzzing.                           |
| **Phase 2: Windows Driver & CLI**                    | `optikos-win` + `optikos-cli` (`v0.2`)              | Single-pass `IUIAutomationCacheRequest` traversal, MSAA fallback, UIA control patterns, Per-Monitor V2 DPI normalization, `SendInput` hardware fallback, UIPI elevation checks, and stateless CLI (`snapshot`, `query`, `act`, `doctor`).                             | End-to-end integration tests passing on Windows 10/11; live Chromium/Electron and Win32 capture within `< 35 ms` p50; zero COM handle leaks over 10k cycles.            |
| **Phase 3: Linux & macOS Parity**                    | `optikos-linux` + `optikos-mac` (`v0.3`) | AT-SPI2 D-Bus `GetItems` traversal, X11 (`XTest` / `EWMH`) and Wayland (`XDG RemoteDesktop` portal) backends, macOS `AXUIElement` batched attribute fetch, `AXManualAccessibility` activation, and `CGEvent` synthesis.                                               | Cross-platform capability parity matrix verified across Windows, Linux (X11 + Wayland), and macOS CI runners; graceful degradation rules validated.                     |
| **Phase 4: Real-Time Events, FFI & Daemon**          | `optikos-ffi` + `optikos daemon` (`v0.4`)                    | Event-driven `EventStream` subscriptions (`Focus`, `Window`, `Structure`, `Property`, `Alert`), `SettlePolicy::UntilTreeQuiet` event-driven waiting, persistent local IPC daemon, and zero-copy C99 ABI (`OptikosBuffer`).                                            | C/Python/JVM FFI smoke tests passing with zero memory leaks; daemon warm-snapshot latency `< 15 ms` p50; `watch` JSONL event streaming verified.                        |
| **Phase 5: Security Hardening & Production Release** | `optikos` (`v1.0.0`)                                         | Full `AccessControlPolicy` allowlist/denylist sandboxing, destructive-action `ConfirmationHook`, tamper-evident JSONL audit logging, cryptographic zeroization of password payloads, and multi-monitor mixed-DPI edge-case hardening.                                 | All Section 8 security invariants verified by adversarial tests; all Section 11.2 SLOs met; complete API, CLI, and C-ABI documentation frozen for semver compatibility. |

#### B. Semver & Stability Guarantees (`v1.0.0`+)

* **Public Rust & C-ABI Stability:** Beginning at `v1.0.0`, `optikos-core` public types, `SelectorQuery` DSL grammar,
  `CompactDsl` line format, and `optikos-ffi` C99 symbols adhere strictly to Semantic Versioning—additive fields use
  `#[non_exhaustive]` / versioned binary headers, and breaking ABI changes require a major version bump.
