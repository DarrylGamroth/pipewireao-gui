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
