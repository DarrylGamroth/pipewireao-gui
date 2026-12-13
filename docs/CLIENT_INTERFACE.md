# Shared frontend/backend contract

Baseline `a29518e`, branch `codex/rtc-session-settings`, isolated worktree
`pipewireao-gui-session-settings`; initial tree clean. The committed flicker fix
is retained. Native keeps direct PipeWire access; browser keeps the bridge.

## Decision and completion criteria

The backend boundary consists of observation (`ClientAdapter`), RTC operations
(`RtcAdapter`), and owner-authored configuration snapshots. Both frontends must
consume the same owned domain types and adapter contract for shared operations.
Construction, credentials, native resources and wire envelopes stay in adapters.
Support is explicit and distinct from session verification, operator enablement,
and owner-advertised property writability. Capability reporting never grants
permission. Unsupported operations must fail before transport submission.

The original interface delivery completed the common adapters without expanding
the restricted browser profile. GUI-BROWSER-001 through 006 still define that
profile. The full module configuration exposes existing native GUI workflows
through retained host services.
It adds neither physical-device authority nor browser-provided native paths.
Native artifact leases remain backend-owned and cannot enter wire messages or
UI panels; the browser submits only a host-issued prepared artifact handle.

The diagram shows the logical boundary, regardless of process placement:

```mermaid
flowchart LR
    NativeUI["Native frontend"]
    BrowserUI["Browser frontend"]
    Contract["Owned snapshots, requests, events and capabilities"]
    Native["Direct native adapters"]
    Bridge["Browser bridge adapters"]
    Owner["PipeWire and RTC owners"]
    NativeUI --> Contract
    BrowserUI --> Contract
    Contract --> Native
    Contract --> Bridge
    Native --> Owner
    Bridge --> Owner
```

Native Video and NdArray observers require standard Header and negotiate optional
independent acquisition identity, exposure timing, absolute time, optical chopping
and electrical trigger records. The native validator checks every buffer before
use. Retired metadata IDs 11/12/13, duplicates, invalid layouts and malformed
understood payloads retire observation. Header publication sequence and PTS never
supply physical identity or an absolute event time. Panels retain bounded owned
fact-record snapshots, including opaque optional bytes and allocated-invalid state.
Mutable transport Busy, SyncTimeline and feature state stays with its native owner.
No native metadata pointer or buffer lease escapes the callback. A fixed 4096-byte
metadata copy runs in the callback; inspection formatting runs on the main loop.
Electrical snapshots retain missing versus explicit absent, low, high and mixed
classification. The low/high view selector is derived from that fact; physical
acquisition identity contains only domain, generation and sequence.

Observation events remain bounded, owned and non-gating. RTC operations retain
one in-flight request, verified selection, exact generations and correlations,
explicit enablement and unknown-outcome handling with no replay or rebinding.
The bridge keeps its own stricter admission policy independently of the UI.

## Identifier preflight

| Identifier | Meaning/layer | Authority | Scope |
| --- | --- | --- | --- |
| `ClientAdapter`, `AdapterRequest`, `AdapterEvent` | Observation adapter protocol | development-contract Client architecture | Existing shared client |
| `AdapterCapabilities` | Operations supported by the observation adapter, not authorization | This decision and Client architecture | Shared observation contract |
| `AdapterConfiguration` | Observer metadata interests and verified RTC projection | This decision and Client architecture | Shared observation contract |
| `RtcAdapter` | One attached RTC operation adapter | NATIVE_RTC_CLIENT and Client architecture | Shared trait; existing native concrete adapter retains its module-qualified name |
| `RtcAdapterRequest`, `RtcAdapterEvent` | Owned adapter actions/events, excluding wire envelopes | This decision; existing RtcRequest/RtcEvent and bridge operations | Shared RTC boundary |
| `RtcCapabilities` | Supported RTC operation classes, not authority or owner metadata | This decision and GUI-BROWSER-001 through 006 | Shared RTC boundary |
| `Artifact` | Associated backend resource retained with a native submission | Existing artifact ownership contract | Native retained lease or browser opaque prepared handle; native resources stay on the host |
| `submit_requests` | Shared client admission and outcome bookkeeping | Existing direct engineering admission and Client architecture | Moved from native host into shared client; capability checks do not replace owner validation |

Reuse canonical domain DTOs; do not introduce a universal backend wrapper or a
second command/result schema. Configuration catalog/history already use shared
owned DTOs; unsupported browser management is a declared capability, not an
empty catalog or fabricated success. Constructors and local file dialogs remain
host integration, not adapter operations.

## Delivery and verification

1. Complete observation configuration/support and use it in both hosts.
2. Complete RTC submission/events/support and consume it in both hosts, keeping
   bridge encoding/correlation and native leases behind the boundary.
3. Drive UI capability choices from the backend profiles. Reuse request outcome
   bookkeeping where semantics match, preserving host preflight and lease rules.
4. Verify both profiles with deterministic adapter tests, native and WASM builds,
   browser fixture checks, and applicable private CPU browser acceptance. Record
   unsupported capabilities and qualification limits; independently review the
   final integration. No hardware or latency qualification is implied.

Implementation is integrated in both hosts. Native metadata interests remain
eager; browser metadata interests remain bounded and lazy. Unsupported operations
are rejected before transport submission. Concrete constructors, credentials,
discovery mechanisms and owner-endpoint client connections remain host
integration. Management process lifetime belongs to the RTC owner, not either
frontend or the bridge.
Native staged resources use the associated `Artifact` type; full-profile browser
submissions use an opaque `PreparedToken` through the same `submit` method. The
native retained resource and its path stay on the host. Configuration catalog,
file inspection and simulator management reuse their shared owner-authored DTOs
through separate host services, with availability negotiated independently of RTC
operation support. Unknown outcomes are not replayed.

### Direct engineering write completion

The client keeps one outstanding write and the newest draft for each property.
After a successful write, the next draft needs a newer local Props observation
of that key on the same source and PropInfo revision. A sparse update for another
key cannot release the draft. A complete snapshot can also report that a value
is unavailable.

For native writes, a matching observation can settle a submitted property.
For bridge writes, the browser also waits for the correlated terminal receipt,
including for momentary properties. Either the readback or the receipt can
arrive first. The bridge releases the previous operation permit before reporting
successful completion. This sequencing requires no retry or wire format change.

On disconnect, the browser processes admitted frames in order up to the first
invalid frame. It discards samples and graphs from the retired connection,
suspends queued edits, then records verified outcomes. Only unresolved requests
receive a generic unknown result. The snapshot keeps bounded histories for
retired property and source command results. Reconnecting never replays a write.

### Owned independent metadata

Video and ndarray snapshots carry bounded owned independent metadata record
inspections from the shared native `MetadataRecords` contract. Missing slots,
unavailable record payloads and valid facts remain distinct; mutable transport
state is excluded. ExposureTiming carries only start/duration facts.
ReferenceTimestamp carries one clock, an unsigned nanosecond timestamp and an
optional reference duration; decoded nanoseconds are decimal strings, including
in JSON inspection, so values above 2⁵³ remain exact. AbsoluteTime and its event
array are retired. Header PTS retains presentation-timeline meaning and does not
replace ReferenceTimestamp. Native snapshots retain complete copied immutable fact
payloads. The shared native/browser Metadata view displays populated sequence,
timestamp, clock, exposure duration and applicable chopping/trigger facts once.
Different Header and source sequences are labeled separately. Collapsed Details
retains descriptors, raw bytes and acquisition provenance; empty and absent
optional facts add no normal rows. Invalid required records reject observation.
Browser observations receive decoded fields and complete opaque inspection
payloads through protocol 3; these bytes do not rematerialize native buffers or
define a portable native-layout codec.
See [the bridge contract](BRIDGE_IMPLEMENTATION.md#wire-profile) for transport
bounds and [native admission](NATIVE_RTC_CLIENT.md) for shared record validation.

### Read-only browser observation recovery

An invalidated sample socket and its native subscription stay retired, including
failure before the first frame. The browser drops that socket and its assembler,
clears owned samples and coherent histories, and marks the observation stale.
While the logical observation remains desired, it can make a new read-only
attempt for the same exact source identity and port route. Each attempt uses a
new socket, native lease and assembler, with fresh Hello and Registry validation
before Subscribe and unchanged frame validation before publication.

Each attempt has one five-second deadline starting when the browser opens the
socket. The browser processes queued replies before checking the deadline.
If the Registry still lacks the source or the matching Subscribe acknowledgement
is missing, the browser retires the socket and retries the same route. After
acknowledgement, an idle source stays attached even before its first frame.
Each live display rate change also has five seconds to receive its reply. A
missing reply retires only the affected sample socket. Its next subscription
requests the new display period without reconnecting the primary session.

Waiting attempts reserve the existing sixteen-source and 256-observation budgets.
The adapter starts at most one due attempt per poll. Failed attempts back off from
500 ms to a five-second cap; a completely validated owned frame resets the delay.
A source that is present but temporarily unprepared remains eligible to wait.
Source or route replacement, generation loss, Stop and disconnect cancel delayed
work. The adapter does not search for a replacement source during recovery.
Primary bridge and RTC attachment remain manual; RTC, engineering and source
control submissions retain their existing opt-in and unknown-outcome rules.


## Package and shared workflow ownership

The shared library lives in [`crates/client`](../crates/client/) and both hosts
import it as `pipewireao_gui`. The [workspace module](../crates/client/src/workspace/)
owns panel routing, docking, saved layouts, and panel update phases. Each host
owns persistence I/O, connection handling, and the order in which it dispatches
panel intents.

Native implementation ownership is `pipewireao-gui-native` in
`crates/native`, consumed through normal dependencies by desktop and bridge.
The desktop retains the `pipewireao-gui` binary name; the standalone
`pipewireao-bridge` binary is owned by the bridge package. The dependency gate also excludes desktop dependencies from native,
bridge and module normal graphs. Test-only fixture support is an explicit feature;
it grants no native session or control authority.

Both hosts use `RtcRefresh::after_update` to schedule reads after newly accepted
scalar/parameter updates. It checks current generation/session and suppresses
unchanged, rejected or unknown outcomes. These are observations of owner state;
they never replay a mutation or establish adoption. Existing `RtcRefresh` cadence
and `UpdateBatch` completion rules remain shared. Discovery, enablement, fresh
native verification and artifact preparation remain host responsibilities.

Browser session and management clients share bounded socket ownership and
correlation through `browser_transport`, while their codecs retain protocol
validation. A 15-second Ready deadline and a 150-second request deadline retire
silent transports; the latter exceeds the existing 120-second cold simulator
Describe budget. A submitted request that expires has an unknown outcome and is
never automatically replayed. Browser service scheduling uses monotonic host time
independent of egui input frames. Graph-only workspace storage is separate from
configured-view storage; neither saves authentication or mutation authority.
