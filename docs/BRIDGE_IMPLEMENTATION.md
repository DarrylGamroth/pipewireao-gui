# Standalone bridge

The standalone executable is a thin PipeWire module host. It loads
`libpipewire-module-protocol-web` into its own local context; the module owns
the existing HTTP/WebSocket server and native adapters. The CLI and profiles
below remain supported. See [module hosting](BRIDGE_MODULE.md).

The `pipewireao-bridge` executable runs a small HTTP and WebSocket service
on one port, bound to loopback by default. The existing `pipewireao-gui`
executable remains the default Cargo target. Both binaries use the same
extracted native worker implementation and UI-independent wakeup interface.
Each observation WebSocket keeps its own protocol generation. Read-only
WebSockets on the same configured remote share one native registry connection
and its immutable graph snapshots. Shared source readers and registries use
one PipeWire context and control loop. Engineering connections use dedicated
native workers. Losing the native registry retires it for all peers on that
connection. New sockets can attach to a replacement registry at the same
remote. Use the current socket's `Hello` and `Registry` and discard cached
identities when that connection retires.

`GET /` returns a short plain-text description unless `--assets DIR` supplies
compiled browser assets. `GET /view-config.yaml` returns operator YAML frozen
at startup from `--view-config FILE`. Up to sixteen declared colormap files are
also frozen and served as `GET /view-colormap/<index>.yaml`; each catalog is
limited to 1 MiB. `GET /instrument-definition` serves read-only owner JSON
metadata for identity checks and supported instrument displays. During
verification, the native client retries a busy Status on the same connection
within the five-second attachment deadline. These
configuration endpoints use the same authentication policy. `GET /events` and
`GET /samples` upgrade to uncompressed binary WebSockets. The paths share a
listener, but each connection is independent. `/events` supports `Hello`,
`Registry`, `Parameters`, and `Error`; `/samples` additionally supports
`Subscribe`, `Unsubscribe`, `Sample`, optional `History`, and `Ack`. Both observation endpoints
remain read-only. With host permission, `/rtc` uses the retained native session
client for RTC lifecycle, declared scalar settings, DM offsets and prepared
artifact updates. Property replies preserve native floating-point values,
including NaN and infinities. Floating-point writes require finite values.
The RTC connection starts read-only and the browser verifies
the selected native session. A deliberate edit or transaction Submit requests
enablement, awaits the correlated acknowledgement, then verifies fresh Status
before dispatch. Draft staging leaves write access disabled. Connection loss
cancels held edits. A new connection requires fresh enablement and sends no
prior edit again. Without RTC permission, `/rtc` returns 404. Messages are
limited to 1 MiB and vectors to 65,536 Float32 values. RTC requests share one
native operation permit across control clients, independent of `/samples`
credits.

When the host advertises `shape_settings_v1` in `/backend-capabilities`,
the browser may append one Bytes POD to DmOffset after the Float array.
It contains up to 16 KiB of UTF-8 JSON describing the issued contributions.
The adapter checks session and source identity and keeps the existing
admission and staging path for the vector. Older hosts receive the original
request. Other clients read the optional controller property through the
events registry. See [shared shape settings](workstation-design.md#share-shape-settings-across-clients).

A sample
subscription accepts only a declared `pipewireao.queue` source output. It
supports gray 8-bit and little-endian gray 16-bit video, plus rank-one and
rank-two ndarray outputs admitted by the existing PipeWireAO queue formats.
The requested observation interval is 20–10,000 ms. Subscribe means requested,
not proof that capture has become active.

### Chart history

Use `--retain-chart-history` with `--view-config` (module property
`history.retain-charts=true`) to observe up to eight distinct configured
chart bindings on the default remote before a client connects. This is
opt-in. The recorder rechecks the live registry every 500 ms. Ambiguous,
missing or unverified matches receive no lease. Each read-only lease uses
the shared native reader at its minimum observation period of 20 ms.
Selected sessions do not inherit the default remote's recorded samples.

The configured recorder retains ten seconds by default. Set
`--history-seconds 30` (module property `history.seconds=30`) to request
a different horizon between 0.001 and 86,400 seconds. A chart with
`sample_period_seconds` uses the sequence difference times that period.
Other charts use the difference between source timestamps. When several
configured charts share a binding, the recorder keeps the union of their
windows, including samples exactly at the boundary. The recorder expires
samples as new data arrives. A stopped source does not advance its clock.

The recorder shares one bounded raw history per source with connected
readers. Each subscription has its own position. Reading history does
not consume another subscription's samples. Source or format replacement,
a new acquisition domain or generation, and source clock regression
invalidate old positions. If a reader falls behind the retained window,
it gets the available suffix. The time setting applies to recorder leases.
It does not change the read cadence, enlarge the following hard bounds,
or set a client's visible window.

Each active raw source can retain up to 8,192 timestamped samples with an
8 MiB budget for payload and estimated record size. The client caches up
to 16 sources. Retention accepts vectors and one- or two-row or column
arrays up to 4,096 bytes per frame. It excludes Welch spectra. Source,
format and acquisition changes invalidate history. The recorder skips
indicator, spectrum and classification-specific bindings. History contains
only observed samples and never drives controls or grouped acquisition.

### Observation metadata

The bridge is optional sample observation. It preserves validated owner identity
and independent optical/electrical classification facts without establishing
hardware authority, units or a qualified physical timebase. `Hello` advertises
support for owned acquisition identity. Each sample reports whether its physical
identity tuple is present; SPA Header publication fields never supply that tuple.

Source-published ndarray channel descriptions are cold, read-only metadata in
the `/events` Registry, carried as the exact bounded native String. The extended
Registry rows also preserve client IDs and Port/link object serials for exact upstream queue
resolution. The portable client accepts earlier row layouts; named resolution
requires current identities and descriptions. Descriptions published in immutable
Node information use the existing node-info dictionary; descriptions in native
Props retain their catalog column. Both reach the same strict client resolver.
Malformed Props remain unusable, preventing an information fallback from hiding
them.

## Local startup

Build from the GUI repository root. The native dependencies use the sibling
PipeWireAO build tree, as in the GUI's [build guidance](../README.md#build-and-test):

```sh
PIPEWIREAO_BUILD="$(realpath ../PipeWireAO/build)"
export PKG_CONFIG_PATH="$PIPEWIREAO_BUILD/meson-uninstalled${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LD_LIBRARY_PATH="$PIPEWIREAO_BUILD/src/pipewire${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export PIPEWIREAO_SPA_PLUGIN_DIR="$PIPEWIREAO_BUILD/spa/plugins"
export PIPEWIREAO_CONFIG_DIR="$PIPEWIREAO_BUILD/src/daemon"
export PIPEWIREAO_MODULE_DIR="$PIPEWIREAO_BUILD/src/modules"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --bin pipewireao-bridge
cargo build --manifest-path modules/bridge/Cargo.toml
# Use a private directory; preserve the SDK's native modules in the search path.
BRIDGE_MODULE_DIR="$PWD/target/bridge-modules"
mkdir -p "$BRIDGE_MODULE_DIR"
install -m755 "${CARGO_TARGET_DIR:-target}/debug/libpipewire_module_protocol_web.so" \
  "$BRIDGE_MODULE_DIR/libpipewire-module-protocol-web.so"
export PIPEWIREAO_MODULE_DIR="$BRIDGE_MODULE_DIR:$PIPEWIREAO_MODULE_DIR"
```

Both build commands are required: the module is a separate Cargo package.
The executable uses PipeWire's module search path and fails clearly if the module
is unavailable; it does not fall back to an embedded server. SIGINT and SIGTERM
unload the module and join its workers before the local context exits.

Create a 64-character hexadecimal token in an owner-only file, then start the
service. The script uses exclusive creation so it will not overwrite an
existing token file:

```sh
python3 - <<'PY'
import os
import secrets

path = os.path.expanduser("~/.config/pipewireao/bridge.token")
os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
with os.fdopen(fd, "w") as token_file:
    token_file.write(secrets.token_hex(32) + "\n")
PY
"$CARGO_TARGET_DIR/debug/pipewireao-bridge" --token-file "$HOME/.config/pipewireao/bridge.token"
```

To expose RTC controls, add `--allow-rtc-controls`. Use `--view-config FILE`
with a declared session to attach to the configured RTC. The browser can
also select a discovered session. Each RTC write requires verified attachment
and explicit operator opt-in.

The default listen address is `127.0.0.1:8080`; the remote defaults to
`pipewire-ao-0`. Use `--listen` to select another loopback address and
`--remote` to select another PipeWire remote. To reach the host from another
machine, make an SSH local forward, for example:

```sh
ssh -N -T -o ExitOnForwardFailure=yes -L 127.0.0.1:8080:127.0.0.1:8080 operator@pipewire-host
```

For direct access on a trusted home network, explicitly opt in to plain HTTP:

```sh
"$CARGO_TARGET_DIR/debug/pipewireao-bridge" --token-file "$HOME/.config/pipewireao/bridge.token" \
  --listen 192.0.2.10:8080 --allow-insecure-network --assets browser/dist
```

Open `http://192.0.2.10:8080` from the other machine. Replace the address with
the server's actual network address. The prototype has no TLS: direct HTTP
exposes the token and sample data to that network. Without
`--allow-insecure-network`, non-loopback listen addresses are refused.
For token-free access on that trusted network, replace `--token-file FILE` with
`--no-auth`. Leave the token field empty in the connection dialog. Token
authentication is the default, and the two options
are mutually exclusive. Host, Origin, protocol and read-only checks still apply.
SSH forwarding supplies encrypted access using the default loopback listener.
Browser connections must send the exact `Host` and `Origin` expected for the service. The default origin
is the listener URL. When a forwarded browser uses a different URL, pass its
origin explicitly, for example `--origin http://127.0.0.1:8080`. A command-line
client may omit `Origin`. With token authentication it needs both WebSocket
subprotocols:
`pipewireao-bridge.v5` and `token.<64-hex-token>`; `--no-auth` requires only
`pipewireao-bridge.v5`. The token file must be a
regular file with no group or other permission bits. Do not stop or replace
existing PipeWireAO or RTC services to run this separate observer.

Build and launch the optional browser GUI using [its guide](../browser/README.md).
Assets are bounded to 64 MiB per regular file and paths are canonicalized within
the supplied directory. View YAML and each colormap catalog are limited to
1 MiB and captured at startup. They require an exact bearer under configured
authentication, use Host/Origin checks and return no-store responses. Tokens are
entered in the browser and are not placed in URLs or persisted.

## Wire profile

The implementation source of truth is [`src/bridge_protocol.rs`](../crates/client/src/bridge_protocol.rs),
with endpoint behavior in [`crates/bridge/src/server.rs`](../crates/bridge/src/server.rs)
and SPA POD projection in [`crates/bridge/src/wire.rs`](../crates/bridge/src/wire.rs).
Messages carry one 32-byte little-endian envelope followed by one SPA POD
payload. The header layout is:

| Offset | Width | Meaning |
| --- | ---: | --- |
| 0 | 4 | ASCII magic `PWAO` |
| 4 | 2 | Version (`5`); older versions are rejected |
| 6 | 2 | Kind: Hello 1, Registry 2, Parameters 3, Subscribe 4, Unsubscribe 5, Ack 6, Sample 7, Error 8, Engineering 9, UpdateRate 10, History 11, Profile 12 |
| 8 | 8 | Request ID |
| 16 | 4 | POD payload byte length |
| 20 | 4 | Reserved flags, must be zero |
| 24 | 8 | Native connection generation |

The envelope and sample payloads use SPA POD. The optional selection and exact-port
proof are bounded JSON Strings inside the Subscribe POD. SPA POD type IDs accepted by the structural
validator are None 1, Bool 2, Id 3, Int 4, Long 5, Float 6, Double 7, String
8, Bytes 9, Rectangle 10, Fraction 11, Array 13, Struct 14, Object 15,
Sequence 16, and Choice 19, subject to their declared POD shape and bounds.
Pointer, file-descriptor, unknown, and other process-local types are rejected.
String bodies must be UTF-8 and end in NUL. Earlier NUL bytes are admitted
for native fixed-capacity `SPA_POD_Stringn` values; raw parameter snapshots
retain their exact body bytes. This UTF-8 restriction is stricter than the native
SPA getter. Sequence is structurally portable, but the pinned native request decoder rejects
it as unsupported; this does not expand the admitted request shapes.
Long values are carried as the same 64 bits in a signed SPA Long field; a
consumer interpreting the field as an unsigned counter must reinterpret those
bits, not numerically convert the signed value.

Envelope version 5 and the v5 observation subprotocols carry selector demand and typed timing
facts alongside the current Sample identity/classification contract. Prior-version frames and subprotocols are rejected;
there is no compatibility decoder. The separate RTC control protocol is unchanged.

`Profile` is optional on the current generation of a full `/events` socket.
A Struct containing one Int selects the socket's subscription. Zero releases
it. All modes include latency. 1 requests only latency, 2 adds graph
cycles, 3 adds both cycles and detailed traces, and 4 adds detailed
frame and stage traces without requesting graph cycles.
The original Bool request remains valid (false releases, true requests all).
The response includes `mode` (`Latency`, `Cycles`, `Trace` or `Frames` respectively).
Clients ignore queued messages for a different mode or generation.
While subscribed, the bridge sends unsolicited Profile messages (request ID
zero) carrying SPA Bytes with a UTF-8 JSON [Profile](../crates/client/src/profiling.rs).
A snapshot is capped at 256 KiB and 128 rows. Times are integer nanoseconds.
Each row can carry a registry `node_id` and `elapsed_bins` with up to 266
unsigned counts. Nonempty bins sum to the elapsed sample count. Cycle and
trace series contain at most 4,096 samples. The cumulative WFS histogram
covers the full acquisition generation. Its optional `frame.windows` array
holds the 10 s and 60 s windows in that order. Each contains `duration_ns`,
`late`, `missing`, `elapsed` and `bins`. Durations can be shorter at startup.
Counts and maxima are nested within the longer window and generation.
The producer calculates percentiles directly from the HDR distributions.
The `elapsed_bins` and `windows[].bins` index is the floor of eight times log₂(max(1, elapsed ns)).
Trailing empty bins can be omitted. The client derives display names locally.
For Overview, a cumulative row can also carry `frame.intervals` in increasing
time order. Each entry has monotonic `start` and `end` in ns, `timed`, `late`,
`missing`, `overflow` and sorted `buckets` pairs of lowest equivalent ns
and count. An empty list means zero timed observations. A null list marks
unavailable detail. Up to eight consecutive intervals can repeat between
snapshots. Display bin width is local and independent of the subscription.

Detailed WFS summaries can include `frame.last_late`. This holds the
sequence and host monotonic timestamps in nanoseconds (`acquired`,
`published`, `received`) of the most recent observed receipt exceeding one
period in the same generation. It is optional. Latency-only subscriptions
carry no trace record. Heatmap columns are computed locally from successive
cumulative display bins. The producer remains the source for HDR percentiles.
A Stage row can include `nodes`, an ordered list of up to 64 logical
instances. Each entry contains the exact configured `name` and an
`algorithm` label (empty if unavailable). These names describe one
dispatch and have no separate timestamps.
A completed Stage row can include a `gpu` object. Its `ns` is the elapsed
CUDA replay duration for the selected host invocation. Its `elapsed` and
`elapsed_bins` use the same rules as the host distribution. Absence means
the invocation had no valid event pair. Never interpret it as zero time.
An optional `gpu.algorithms` array describes measured children of this
replay. Each entry selects the zero-based half-open range `[first, limit)`
of the Stage row's `nodes`. Ranges are ordered and disjoint. The `start` and
`end` offsets in nanoseconds satisfy `0 ≤ start ≤ end ≤ gpu.ns` and may
overlap across branches. The child's `elapsed` and `elapsed_bins` describe
its own duration distribution. An absent array means no measured children.

A nonempty notice reports a collector problem. This stream has no sample
credit or control authority. The last subscription releases the collector.
See [Live timing](live-timing.md) for measurement semantics.

`Hello` is a Struct in this order: protocol name string, read-only Bool,
maximum sample bytes Int, chunk bytes Int, acquisition-identity-supported Bool (true).
`Registry` contains revision Long, connection-status string, optional
diagnostic string, then Structs of nodes, ports, and links. A node contains Id,
optional object-serial Long, name, media class, state, queue ID, PropInfo
revision, and Props revision. Port and link fields follow the owned snapshot
projection in `wire::registry`. Node rows append device API, media name and
node-info properties as a Struct of key/value Struct rows. Ports now emit stable
`Input`/`Output` strings; the browser also admits the original
`Direction::Input`/`Direction::Output` form. Registry admission counts node-info
properties toward the shared 32,768 POD record limit. It also accounts for
string bytes and SPA POD record overhead under the 1 MiB reply limit.
Requests have a 16 KiB byte limit. POD nesting is limited to 16 levels.

### Metadata on sample connections

`/events` carries the complete Registry metadata. `/samples` emits the same
six-field Registry and current 13-field node, five-field port, and six-field link
rows, with an empty node-info dictionary and absent channel description. This
applies to unsolicited updates and explicit Registry replies. Source identity,
object serial, client ID, device API, queue ID, media class, parameter revisions,
and complete port/link topology remain exact. Channel descriptions and repeated
instrument definitions are therefore serialized once per events update rather
than once again on every sample connection. The sample projection does not parse
native Props to discover channel descriptions.

The browser verifies each sample socket's source from that socket's fresh
Registry and generation. Its scientific metadata comes from `/events`; compact
sample metadata does not replace that cache. Serial replacement, source removal,
and generation changes retain their existing invalidation behavior. A reconnect
requires a new Hello and fresh Registry; identities cannot be reused across
connection generations. Sample formats, Subscribe, samples, acknowledgements,
and native observation ownership are unchanged.

Binary message versions and row shapes are unchanged. Clients that need cold
metadata must read `/events` or use the existing read-only Parameters request,
which remains supported on both endpoints and returns the native POD bytes.
Earlier Registry row layouts remain accepted by the portable client. Object,
transmitted-string, POD record, nesting, request, and reply limits remain bounded
by the existing profile.

The deterministic native-to-portable regression fixture repeats a 33,000-byte
instrument-definition property on four nodes, with source channel descriptions
and port/link identities present. The same snapshot encodes to 133,584 bytes
and 88 POD records on `/events`, versus 1,200 bytes and 76 records on `/samples`
(a 99.1% payload reduction per sample Registry). These are synthetic wire-size
measurements, not latency or hardware qualification. Tests also verify exact
retained fields, omitted metadata, native parameter forwarding, fresh-socket
verification, source removal, serial replacement, and reconnect invalidation.

`Parameters` requests carry source node Id, object-serial Long, and parameter
Id; only SPA `PropInfo` and `Props` snapshots are returned. `Subscribe` carries
the same source identity, observation-kind Id (`0` video, `1` ndarray), and
period Int. The extended protocol appends its optional exact-port proof
(String or None). A producer-port proof includes the upstream Link ID and
object serial as the two-element `link` array. A direct queue-output proof
omits that field. A producer-port proof issued without a Link identity is
stale and requires a current browser bundle to resolve it. Either version may
then append a bounded JSON String containing
`NdArraySelection` (`optical_classification`, `trigger_state`); omitted or null
fields mean no filter. Omission of the selection requests raw observations.
Only Fringed/Unfringed optical and Low/High electrical filters are admitted;
unknown fields and classified video requests are rejected. Subscriptions sharing
an exact source and route share one native reader, whose demand is the union of
active selectors. Each subscriber receives its latest matching sample. Closing
the last subscriber for a selection retires that retained class.

The browser requests replay only when a time or X–Y chart is observing
the source. Live displays, indicators and spectra alone request the latest
sample. Charts sharing a raw source share one subscription. When the first
chart joins a live display or the last chart leaves, the browser verifies
a new sample socket with the updated replay setting. Background and hidden
recording count as chart demand. This does not change bridge retention.

A raw ndarray subscriber without an exact port proof may append Int 2
to request acquisition-aware history or Bool true to request legacy
history. The browser tries these in order, then latest-only delivery
with no extension. Each fallback requires a correlated legacy
`Invalid ndarray selection` response before admission. All attempts
share the original verification deadline.

Zero or more `History` envelopes precede their associated `Sample` and share
its frame ID and credit. Each contains a SPA Bytes POD with at most 512 KiB
of a concatenated prefix. Reassemble before parsing records. Each record
contains a little-endian UInt64 sequence, little-endian Int64 timestamp in
nanoseconds and a one-byte discontinuity flag (0 or 1). For Int 2 with
an identified live sample, a little-endian UInt64 acquisition sequence
follows. All identified records share the live sample's acquisition domain
and generation. All other cases omit this field. The last field is one raw
array matching the following sample's format. Header sequences and timestamps
increase strictly up to the live sample. Prefixes exclude the previous
delivery and the live sample itself. Reject mismatched IDs, invalid order,
incomplete records and over-budget payloads. Only the live sample enters
the current-frame store. Legacy records have no acquisition identity.
No historical record inherits classification or participates in live
acquisition groups.

`Ack` uses the sample frame ID as its envelope request ID.
Observation protocol 5 uses a fixed fourteen-field `Sample` POD Struct: node Id,
object-serial Long, sample-revision Long, kind Id, shape Struct, element-type Id,
layout Id, schema String, optional Header Struct, identity-present Bool, optional
identity Struct, optional optical Id, optional electrical Id, and record-list
Struct. Missing semantic facts use None placeholders. Identity contains domain
Bytes16 and full-width generation/sequence Long bit patterns; no integer passes
through JavaScript floating point. Header contains sequence, flags, offset, optional
PTS, discontinuity and corrupted state. PTS has presentation-timeline meaning. Its source cold properties
`pipewireao.header.pts.clock` and `pipewireao.header.pts.absolute-conversion`
label the Header inspection; missing declarations display `unavailable`.

Transport-owned Busy, SyncTimeline and feature entries are excluded from fact snapshots.
Each record-list entry contains type Id, display name String, validity Bool or
None for opaque types, decoded name/value String pairs, and the complete source
payload Bytes, and an optional typed timing Struct. Exposure timing carries
clock, signed start and unsigned duration; reference timing carries clock,
unsigned timestamp and optional duration. Exact nanoseconds are canonical decimal
Strings, with native 4.0 validity/sentinel rules checked before use. No typed
facts are reconstructed from labels or opaque bytes. The sixth field changes the
strict observation layout: both observation subprotocols and the envelope use
version 5; older layouts are rejected without fallback. RTC control is unchanged.
The timing field is None or a four-field Struct: kind Id (0 Exposure, 1
Reference), clock Id (0 unavailable, 1 MONOTONIC, 2 REALTIME, 3 TAI, 4 MODEL),
start/reference String or None, and duration String or None. Unavailable clock
is admitted only for exposure duration without a start. Reference duration None
preserves the native unspecified-duration sentinel; zero remains explicit.
Bounds are 64 entries, 4096 aligned native payload bytes and finite
inspection-field lengths. Metadata ABI 4 supplies compact reference timestamps;
clock labels do not assert synchronization or known uncertainty. Source record bytes
are retained without reinterpretation or replacement by receipt time. The browser
treats payloads as opaque inspection bytes and never rematerializes them as
native buffers or treats native layouts as a portable fact codec. Native and
browser panels consume the same owned inspection list. Retired protocol 2 is
rejected; RTC control protocol 1 is unchanged.

Each sample is split into up to 32 KiB data chunks. Every chunk repeats the
same metadata POD and carries byte offset, total sample length, metadata bytes,
and chunk bytes in that order. A connection can have one unacknowledged sample;
the client acknowledges its frame ID before another is sent. Chunk transfer
and acknowledgement share a two-second deadline from transfer admission. The
bridge drops a socket whose sample write stalls at that deadline, then retires
its native subscription. Matching native sample invalidations emit `Error` and
close even while credit is occupied.
Source/generation replacement also terminates the WebSocket. Clients discard
cached data on either transition. Ordinary
request errors are sent as `Error` messages with the rejected request ID.

## Calculation ownership

Scientific products belong to their scientific producer: the simulator, RTC
processing graph, or a separately bounded analysis branch. Pupil masks,
calibration, units, validity rules, piston removal and temporal windows remain
part of that product's definition. A metric intended for comparison across
clients or recording should be published once with its source association and
consumed by each GUI. Display sampling can skip frames, so GUI plot history
cannot stand in for a producer's statistic over all required frames.

The bridge shares observation and transports owned snapshots. It does not
reinterpret scientific metrics. Expensive shared diagnostics can be published
by an optional analysis branch without placing work on the required control
path; this is an ownership direction, not a new implemented bridge capability.

The GUI owns presentation and exploratory inspection: colormaps, contrast,
zoom/pan, hover details, bounded plot history, and statistics of the displayed
image or selected region. These local statistics describe their actual region
and samples.

### Registry messages

Read-only sockets on the same remote reuse the encoded registry payload for a
snapshot. Each socket still writes its own generation and request ID. The
events projection includes node metadata. The sample projection carries the
identities and topology needed to verify source subscriptions.

Each socket sends a complete message for its projection when the observed
registry changes. Payload reuse saves encoding work and preserves the wire
format. It leaves the number of messages and their size unchanged.
