# GUI development contract

## Purpose and authority

PipeWireAO GUI is an engineering client for
[PipeWireAO RTC](https://github.com/DarrylGamroth/pipewireao-rtc).
The RTC owns execution, graph realization, lifecycle, and control outcomes.
Scientific owners publish the geometry, units, schemas, and status that the GUI
uses for presentation and readback.

## Active RTC boundary

Show observed state using the current, verified session. Requests require an
explicit opt-in and fresh verification. After an accepted request, a timeout or
connection loss can leave the outcome unknown. Preserve received replies in
order and scope them to the original session. Never replay a write on
reconnect or infer a successful change from a local draft.

## GUI implementation boundary

Panels consume owned snapshots and emit typed intents. Preserve the setting
and layout schema when changing shared behavior. Discard native buffer views
before returning the buffer to PipeWire. Preserve unrelated metadata and
validate types before using facts for display, matching or export.

## Repository boundaries

Keep device, RTC, and scientific algorithms in the owner projects. Bind streams
by their advertised properties through operator-view YAML. Keep live
deployment profiles, calibration files, connection metadata and test captures
in their respective private repositories. Public examples and regressions use
synthetic data.

## Client architecture

Use the [shared client interface](CLIENT_INTERFACE.md) for discovery,
observation, RTC submission and result handling. The [panel
interface](PANEL_INTERFACE.md) defines the rendering boundary. See
[the frame order](PANEL_LIFECYCLE.md) before changing dispatch or state
reconciliation.

## Operator-view schema and kinds

Use the [operator-view reference](gui-guide.md#operator-view-configuration)
and the examples in [config](../config/). A view expresses presentation and
source bindings. RTC descriptions supply instrument geometry and coefficient
definitions at runtime.

### Browser RTC controls

The [bridge](BRIDGE_IMPLEMENTATION.md) owns the native transport. Its browser
clients need host permission, verified native identity and explicit operator
opt-in for writes. RTC and direct engineering permissions are independent.

## Workspace layout and presentation

Share panel behavior and labels across desktop and browser. Stream visible
images and DM panels only while displayed. New time and X–Y charts keep background history
while open by default. Honor saved settings and require explicit recording
for unchecked charts. Preserve user presentation state during disconnect,
hide, and restore.

## Change and validation discipline

Run formatting, native workspace tests, Clippy and the shared WASM check using
the [build instructions](../README.md#build-and-test). Use the [browser
tests](../tools/browser-review/README.md) for changes to browser input,
management, file handling or reconnect behavior. Verify module lifetime using
a [private PipeWire core](../tools/module-review/README.md). Keep fixtures
isolated from operational sessions and distinguish software results from
hardware or real-time qualification.
