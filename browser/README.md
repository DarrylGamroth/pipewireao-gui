# Browser GUI

This WASM host uses the production client model, tiled workspace, graph
inspector, property editor, pixel viewer and time-series panels. It connects to
the standalone bridge through binary POD WebSockets. The desktop executable
keeps its direct native connection.

From this directory, build with an installed Trunk and WASM Rust target:

```sh
trunk build --release
```

Deploy the complete `browser/dist` directory. FITS downloads load the encoder
worker, its Wasm module and its JavaScript bindings from that directory.

From the repository root, build the bridge executable and its protocol module
using [the bridge guide](../docs/BRIDGE_IMPLEMENTATION.md#local-startup). Keep the
module in the configured PipeWire module search path, then start the executable
against the intended PipeWire remote:

```sh
cargo run --bin pipewireao-bridge -- \
  --token-file /path/to/private/bridge.token \
  --remote /path/to/intended/private/remote \
  --assets browser/dist \
  --view-config /path/to/operator-views.yaml \
  --allow-rtc-controls
```

With `--allow-rtc-controls`, **Connect** also attaches the RTC declared in
the view configuration. The session picker can attach a discovered RTC. Without
the flag, `/rtc` returns 404. A deliberate operation enables writes for that
connection. The bridge verifies native identity and fresh status before
submitting the operation. Reconnection starts read-only.

At `http://127.0.0.1:8080`, choose **Connect…**. If the bridge requires a
token, expand **Bridge token (if required)** and enter the token from the private
file. Choose **Connect**. If the connection fails, open **Reconnect…**.
The token field is visible there. Paste the 64 hexadecimal characters from
the bridge's token file and choose **Reconnect**. A WebSocket close code of
1006 can also indicate an interrupted connection.

The same HTTP port serves assets,
view configuration and the WebSockets. SSH forwarding uses the same origin/port setup described in
the bridge guide. For direct access on a trusted network, use an explicit
network address, for example `--listen 192.0.2.10:8080 --allow-insecure-network`,
and open `http://192.0.2.10:8080`. This uses plain HTTP, including the token and
samples. Add `--no-auth` instead of `--token-file FILE` to omit the token on
a trusted network; the browser then needs only **Connect**. Loopback
remains the default; use SSH forwarding for encrypted access.

The token is retained only in the current browser app's memory. It is not stored
in a URL, browser storage, workspace file or log. In token mode, configuration
loads require the same token. Each explicit connection gets a fresh client generation; samples
verify their own socket's native registry and identity. Old views cannot request
samples while a new configuration loads. Missing configuration clears previous
views and leaves graph inspection available.

Use **Connection…** to switch sessions or disconnect. **Settings → Appearance**
uses the same **System**, **Dark** and **Light** choices
as the native GUI. Session **Refresh** stays available during automatic reads;
clicks wait for the current read and coalesce into one explicit status request.
A disconnect or session change discards that queued read.

Use **Display rate** while disconnected to select 10, 15 or 30 Hz; 30 Hz
(33 ms) is the default. The selection applies when connecting and survives
reconnects. These are requested display rates, independent of the source clock.

Use existing YAML source bindings and generic `ndarray`, `video_source`,
`node_properties` and `time_series` views. The browser supports all twelve
`ViewBinding` roles and admits at most sixteen sample routes per client.
Different selectors use separate delivery sockets while sharing the backend's
native source reader; identical source, port, and selector requests share a socket.
The bridge admits sixteen source owners, sixty-four sample subscribers and 128
total HTTP/WebSocket connections. The backend shares each source's
native reader, pulling at the fastest active requested rate and delivering the
latest owned sample independently to each client. It deduplicates views sharing
a source and preserves
native shape, element type, layout, schema and SPA Header metadata. Observation
protocol v5 carries active ndarray selectors and typed owned exposure/reference timing alongside
opaque metadata bytes. Update the module and browser assets together; reload
browser clients after updating. Older observation protocols are rejected. Opening a
panel requests observation; hiding the last view for a stream closes it. The
client model prunes raw/classified samples when their last observation stops;
retired reader snapshots can hold owned bytes until dropped. Disconnect clears displayed samples.

Direct PipeWire writes require separate host permission through the module's
`engineering.allow-controls` property and an explicit operator opt-in. With
RTC permission, the bridge forwards lifecycle requests, declared scalar
settings, DM offsets and prepared artifact updates through the native session
client. RTC messages use a separate binary SPA POD WebSocket subprotocol,
bounded to 1 MiB per message and 65,536 Float32 values per vector. Browser
requests share the native operation permit. Sample credits are separate.

Configured panels can display DM and overlay bindings with their declared
shapes. Exact-port inspection shares the normal observation policy. Group
members match by native metadata in bounded history. Independently delivered
streams can miss a tuple. Unsupported bindings remain unavailable. The bridge uses the
shared `parse_and_validate_with_colormaps` path and freezes the view YAML plus
up to sixteen declared colormap catalogs at startup, each limited to 1 MiB.
Instrument-definition JSON is projected as read-only metadata; PipeWire
parameters remain binary POD. Resolution requires fresh native status, exact
retained label and remote, and a browser-generation check against the primary
registry identity and exact JSON hash before the existing resolver runs.
Compression is deferred.

Checks from the repository root:

```sh
cargo check-browser-live
python3 tools/browser-review/check_dependencies.py
```

For Chromium tests against synthetic endpoints, see [browser tests](../tools/browser-review/README.md).

## Browser workflows and permissions

The bridge provides observation, session selection, and FITS inspection by
default. Both frontends share panels, RTC submission, and the ordered
transaction controller. Use `--allow-rtc-controls` or the module property
`rtc.allow-controls = true` to permit RTC operations. The module property
`engineering.allow-controls = true` permits direct engineering access.
[Bridge configuration](../docs/BRIDGE_MODULE.md#trying-the-module)

RTC authorization covers session and group lifecycle, correction, simulator
management, and artifact transactions. Exact-port and application-stream
inspection use the observation connection. Existing
native owner validation still decides availability. A separate **Settings → Enable
direct engineering access** opt-in controls generic native properties and source
commands. Connecting and staging drafts grant no mutation authority.

**Connection…** opens the session picker. **PipeWire only** uses the
bridge's configured remote. **Reconnect** retries a lost connection. A failed
selection leaves the current attachment available, and other GUIs retain their
own connections. **File → Open view configuration…** selects YAML locally. If
it declares companion colormaps, select those files with the subsequent chooser.
The bridge validates their contents before accepting a new context. Host paths
and arbitrary commands cannot be supplied by the browser.

The display rate is in **Settings → Display rate**. Presentation,
workspace and appearance preferences use browser-origin storage; credentials,
native identities, access enablement, pending requests and file contents are not
saved. **File → Open FITS…** requires an active bridge connection. FITS inspection
uploads bounded chunks and uses the same native reader.
The bridge releases the decoded array after sending its last chunk and keeps
the upload available for another HDU read. Unfinished uploads and decoded
downloads expire after 30 seconds without a successful chunk. Cancel stops
the local transfer and closes the upload after any outstanding reply.
Prepared artifact handles keep native paths and file lifetimes on the host.
RTC 0.7.3 manages simulator startup through the HIL application. Simulator
settings and receipt-based reconnect require an older deployment that still
provides the simulator management service.

Artifact management uses the RTC-owned local endpoint at
`$XDG_RUNTIME_DIR/pipewireao/management.sock`; `PIPEWIREAO_MANAGEMENT_SOCKET`
selects another absolute endpoint on the bridge host. The bridge never starts
Julia or a management service. Owner installation/activation is separate from
GUI connections, and multiple clients share the owner's bounded worker.
The artifact catalog loads when its view or selector opens. The owner retires
its worker after one
minute idle following a completed reply. Cached GUI data remains available.
Without an endpoint, optional management is unavailable and observation/native
controls remain independent. Legacy helper command/root overrides have no effect.
Use a release build to stay within the bridge asset-size limits.
