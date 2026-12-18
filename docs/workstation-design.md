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

In the desktop or browser, choose **Expand** inside a controller block. In
the TUI, select a node marked `[+]` and press Enter. Page Up and Page Down
scroll the stages, directed links and external ports. Expansion stays local
to the view. The outer PipeWire links and port identities remain intact.

The [shared reader](../crates/client/src/filter_graph.rs) checks the selected
session, its NodeInfo publication and SHA-256, unique node names, object
serials and connection generation. The RTC supplies a version 1 JSON document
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
