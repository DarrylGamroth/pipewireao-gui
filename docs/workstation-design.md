# Workstation architecture

The desktop and browser share an egui workspace, source bindings, panel
implementations and the RTC request model. The desktop calls the native
adapters directly. The browser uses typed WebSocket messages to reach those
adapters in the bridge.

| Layer | Responsibility |
| --- | --- |
| [Shared client](../crates/client/) | Own snapshots, workspace and panel state, and operator intent. |
| [Native adapters](../crates/native/) | Own PipeWire proxies, buffer leases, native discovery, RTC transport, and local file decoding. |
| [Browser](../browser/) | Run the shared GUI in WASM, handle browser visibility, file UI, persistence, and worker downloads. |
| [Bridge](../crates/bridge/) | Serve correlation, admission, and bounded sample delivery to browser clients through the [PipeWire module](../modules/bridge/). |
| RTC | Own graph execution, scientific configuration, state and control results. |

Observation consumers receive owned samples. The bridge shares acquisition
while each client applies independent pacing. Closing or hiding a panel
removes its live observation demand. The workspace persists presentation state
and resolves new sources using the current connection generation.

The shared image viewer takes bounded owned scalar planes from live observation
and file readers. FITS-specific headers and container parsing stay with the
reader and file inspection panel. A future reader can provide dataset axes,
selected plane values, units and metadata to the existing viewer.

See the [development contract](development-contract.md), [client
interface](CLIENT_INTERFACE.md) and [frame order](PANEL_LIFECYCLE.md) for
implementation details.

## Expand a controller in the PipeWire graph

In the desktop or browser, click the compact Maximize icon beside the
controller name.
ELK lays out the stages and routes the published connections from left to
right inside the controller. Scroll the PipeWire canvas to follow a long
chain. Stages use the same curved links and port markers as the outer graph.
Hover over a stage for its implementation label or a wire for its
endpoints. Only observed PipeWire ports have selectable sockets.
Each stage shows its published inputs on the left and outputs on the
right. Click a stage to inspect its settings. Click the controller
background to clear selection or Restore to collapse the controller.

**Settings → Filter stage** shows the stage name, algorithm, input sources
and output destinations.

**Properties** shows the latest named PipeWire value, falling back to RTC
readback for absent keys. A dash means unavailable. Hover over a changed or
unavailable value to see its published startup setting. **Configuration**
shows structural settings. **Diagnostics** is collapsed by default and
contains property generations, parameter sequences and priming state.
Requested is the latest accepted revision. Active is the revision in use.
These values are read-only. Use the existing controller controls for edits.

In the TUI expand the node with Enter, then press `p` to switch between
wiring and properties. Startup differences appear inline. Press `D` in
properties to toggle diagnostics and use Page Up or Page Down to scroll.

Inside the controller, blue lines connect stages and gray lines connect
stages to the controller boundary. These colors describe wiring. Outside
the controller, PipeWire link colors describe the observed state. Blue
indicates active, amber indicates paused and red indicates an error.

In the TUI, select a node marked `[+]` and press Enter. Page Up and Page Down
scroll the stages, directed links and external ports. Expansion stays local
to the view. The outer PipeWire links and port identities remain intact.

Classic publishes offsets and feedback at several stages.

| RTC name | Meaning in Classic |
| --- | --- |
| `shape-offset` | DM shape offset. Shape control adds the requested shape in the active virtual mirror coordinates. Extrapolated actuators follow that shape. |
| `engineering-offset` | DM actuator offset. A separate adjustment in physical actuator order is added after extrapolation and before command limiting. The system flat is separate. |
| `pdm-command:constraint-feedback` | Requested minus limited command in physical actuator order. |
| `controller-constraint-feedback` | The same residual projected through the virtual mirror into controller coordinates. |
| `closed-loop-correction:constraint-feedback` | The previous successful frame’s controller residual, used for anti-windup. |

Classic pairs the last two endpoints internally using the runtime’s
`--feedback` option. The retained value starts at zero and updates after
successful publication. The graph shows the return path inside the controller
with a z⁻¹ marker. It requires no external PipeWire link.

The RTC publishes retained connections in version 2 as a per-graph
`feedback` array. Each binding names its internal output and input and
sets `delay_frames` to 1. The shared reader draws the declared return
even when **Connected ports only** hides external ports. The TUI shows
the same z⁻¹ annotation in its link list. Version 1 graphs show their
declared boundaries unchanged. Neither missing PipeWire ports nor names
imply feedback.

The [shared reader](../crates/client/src/filter_graph.rs) checks the selected
session, its NodeInfo publication and SHA-256, unique node names, object
serials and connection generation. The RTC supplies a versioned JSON document
in `pipewireao.rtc.session.graphs`, with the hex digest in
`pipewireao.rtc.session.graphs.sha256`. Missing or ambiguous data leaves the
ordinary PipeWire graph usable. Replacing the session, controller or
publication drops its expansion state.

## Share shape settings across clients

The RTC's engineering offset is the sum of the manual, modal and Fourier
contributions. That sum alone cannot identify the settings used to create it.
After a successful parameter submission the native adapter publishes a
bounded description of the issued edit on its own controller NodeInfo under
`pipewireao.ui.shape.v1`. The controller retains the last submission while
connected. No extra RTC operation or frame processing is involved.

The [shared editor](../crates/client/src/dm_control/settings.rs) accepts a
description only for the same session UUID, source serial and binding digest.
It recomposes the offset in command order and checks every Float32 bit against
readback. A matching description can arrive before or after the sample.
When the description is absent or ambiguous, the observed values become the
manual baseline. Peer updates never submit a command. Outstanding edits keep
their request and conflict checks. A busy rejection can be retried for
read-only observations within the existing retry window. Mutations and
unknown outcomes are never retried.

See the [graph and shape settings checks](graph-metadata-validation.md) for
the Classic payload, client test cases and deployment boundaries.
