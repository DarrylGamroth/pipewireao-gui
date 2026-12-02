# Internal compiled panel interface

Baseline: GUI `4ee903f`, 2026-10-13. Worktree `pipewireao-gui-panel-interface`,
branch `codex/panel-interface-20261013`. Design recorded before implementation.

## Decision and scope

Introduce two crate-internal traits for independently maintained compiled display
modules. `Panel` has a borrowed family-specific input, an associated action type,
rendering for `PanelContent`, and contextual help. `PanelPresentation` has an
owned serializable presentation type plus capture/restore hooks. The initial
implementations are `NdArrayPanel` and the DM `SurfacePanel`. Both produce
`Infallible` actions; `show_read_only` statically requires that action type.
Future control modules may use a concrete action type and explicit host mapping.
The traits confer no session or device authority.

Keep the existing closed configuration and `ViewPanel` registration adapter.
It supplies identity/title, headers, scoped Details, overlay state, binding
compatibility and host-owned snapshots. The traits do not duplicate those
identities or take native adapters, transports, buffer leases or client models.
Source selection, scientific admission and controls retain their domain owners.

This diagram shows where the trait boundary fits:

```mermaid
flowchart LR
    Config["Admitted configuration and ViewPanel identity"]
    Host["Host routing and owned snapshots"]
    Input["Ndarray or DM input borrow"]
    Panel["Panel display / Settings / help"]
    State["PanelPresentation typed display state"]
    Actions["Family-specific actions"]
    Admission["Existing host admission and dispatch"]
    Config --> Host
    Host --> Input
    Input --> Panel
    Panel --> State
    State --> Host
    Panel --> Actions
    Actions --> Admission
```

Read-only inputs have no action values to emit. Host observation reconciliation,
issued/latest edits, same-frame hide/cancel, outcome processing and dispatch
remain outside both traits, in the [existing frame order](PANEL_LIFECYCLE.md).
Native Shape control keeps its separate model/editor; its display can use the
shared DM presentation path without moving queue admission into the trait.

## Inputs, presentation and compatibility

- Ndarray input carries the existing view ID, owned-client snapshot borrow,
  square-element choice and pixel context (Details and optional overlay borrow).
  Source locks, exact selected-port identity and coherent WFS association remain
  unchanged. No universal RTC snapshot or action union is added.
- DM input carries existing preview or admitted native data, optional local
  draft, actuator selection/coarse state and Details. Existing validation of
  native draft length/finite values occurs at the trait entry before scientific
  rendering. Data remains a
  borrowed view of owned GUI state.
- Ndarray presentation captures its configured source, source selection criteria
  and `ArrayPresentation`; restore preserves exact-source checks, media-class
  filtering and runtime identity/error reset. Overlay state stays in ViewPanel.
- DM presentation uses the existing `DeformableMirrorPresentation` per panel;
  restore keeps normalization, product role and the smooth display choice.
- Operator schema 11 is unchanged. Workspace schema 8 stores the revised DM
  presentation without retired 3D fields. Versioning belongs to the existing
  host format, not a per-panel version constant. Binding/overlay compatibility
  remains explicit.

Actions are returned in a family-typed vector. Empty `Vec<Infallible>` outputs
allocate no element storage. Inputs are stack borrows; no trait objects, boxes,
workers, registration queues or native resources are introduced. GUI rendering
and persistence may allocate as before; this is not RTC timing qualification.

## Identifier preflight

| Identifier | Meaning and layer | Authority / rationale |
| --- | --- | --- |
| `Panel` | Compiled display/Settings/help module with specific inputs/actions; private implementation | Audit stage 3 and recommended panel boundary; user-authorized future extension |
| `PanelPresentation` | Capture/restore of typed display-only state; private implementation | Existing `ViewPresentation`, `ArrayPresentation`, DM presentation and workspace compatibility rules |
| `Input`, `Action`, `Presentation` | Associated types preserving family semantics; Rust implementation | Scoped family inputs and typed actions in the audit; no universal action union |
| `show_read_only` | Rendering restricted to `Panel<Action = Infallible>`; private implementation | Existing read-only display boundaries; Rust's uninhabited type |
| `NdArrayInput`, `NdArrayPresentation`, `SurfaceInput`, `SurfaceData` | Existing ndarray and DM input/presentation concepts bundled without new authority | Existing domain modules; source and product distinctions are retained |

## Delivery phases and acceptance

1. Define the small traits, document host ownership, and migrate ndarray display,
   help and presentation through its typed contract.
2. Migrate the DM actuator-map display/help/presentation through the same
   contract, preserving its fixture/native/draft variants and validation before
   clipping, readouts and layout work.
3. Verify two-family generic rendering, state capture/restore, independent
   instances/products, exact source compatibility, all content modes, and typed
   action delivery using a test-only action-producing module. Confirm existing
   observation/control regressions and native/browser compilation.
4. Run repository Rust/Julia/Clippy/format checks and browser workflows at DPR 1/2.
   Record changed host sites and remaining extension obligations in this document.

A new scientific kind still needs an approved schema, constructor/source
projection, typed presentation registration, and its admission semantics. The
existing primary `PanelTab::View` route handles configured kinds; adding a
special product/task identity requires the corresponding host role mapping.
There is no binary plugin discovery, public SDK or arbitrary-widget TOML design.

## Adding a compiled display

1. Define the module's borrowed input from admitted, owned GUI data. Keep native
   transports and control models in the host. Validate scientific input before
   rendering, including callers using the trait directly.
2. Implement `Panel` for display, Settings and contextual help. A display-only
   module uses `Infallible` and the shared `show_read_only` entry. An editor
   returns a concrete action type that the host explicitly maps and admits.
3. Implement `PanelPresentation` for display choices. Keep source compatibility
   checks with restoration. Register the typed state in `ViewPresentation` and
   apply the existing workspace migration rules if its serialized format changes.
4. Add the admitted configured kind and source projection to `ViewPanel`. Use the
   existing primary route unless the module requires a separately addressable
   product. Lifecycle reconciliation stays in the host, following the recorded
   frame order.
5. Exercise all content modes, independent instances, persistence, malformed
   inputs, observation retention and explicit action delivery. Include native
   and browser compilation and the shared interaction workflows.

The trait boundary is internal and may evolve with reviewed source changes.
Tests and browser fixtures provide software evidence; live RTC, non-gating
observation and physical-device qualification require separate system evidence.
Evidence is stored under `~/.cache/gui-panel-interface-20261013`; the shared
Cargo target is retained and large artifacts are not placed in `/tmp`.
