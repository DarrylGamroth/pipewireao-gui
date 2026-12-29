# Native RTC session attachment

The desktop and bridge use the same native session client. The
[RTC repository](https://github.com/DarrylGamroth/pipewireao-rtc) owns the
session discovery, request, completion and readback contracts.

## Managed telemetry observation

If the registry exposes `link-factory`, the native worker creates its usual
sample Link. On a restricted RTC core it requests observation of a native
queue output through its own input Stream. The Stream name starts with
`pipewireao.observe.v1.`. Its `pipewireao.observe.v1` property contains the
selected Node ID, Node serial, Port ID and Port serial as colon-separated
decimal integers. MediaSession validates the queue and owns the Link.
Closing the Stream ends the request. A read-only Port can negotiate Header
without enumerating optional metadata. Views requiring classification or
acquisition records still need a source that supplies them.

The worker waits up to six seconds for initial negotiation, pins the Link
ID and serial and requests samples only while active. A paused Link keeps
its identity. A lost or replaced route invalidates the observation.
No RTC write opt-in is needed for sample observation.

The RTC [managed Link test](https://github.com/DarrylGamroth/pipewireao-rtc/issues/107)
uses the ignored `managed_queue_reader` native test. Build it with
`cargo test --locked -p pipewireao-gui-native --lib --no-run` and pass the
reported executable as `RTC_TEST_GUI_READER` to the RTC fixture. On SDK
5.0.1 the native adapter received a complete 8,192-element Float32 frame
on the independent, RTC-owned and direct paths. The RTC-owned daemon used
the socket-access correction for internal queues. This test exercises
the native adapter and client model without a display.

## Listing, selection and controls

A discovery entry describes a candidate. Before submitting a write, the GUI
verifies the exact session on its native endpoint. Choosing a lifecycle or loop
action, applying a mirror edit, or submitting a staged transaction authorizes
that operation in the desktop and terminal clients. Attaching, editing a draft,
and background polling do not authorize writes. A deferred action expires on
loss of verification. Connection generations prevent cached node IDs and replies
from being rebound to a replacement session. Timeout and disconnect preserve
unknown mutation outcomes. Completion and readback are correlated to the
original request and session.

Optional management operations use the RTC-owned local endpoint. They do not
grant authority to edit the PipeWire graph.

## Instrument definitions

A verified RTC can publish an instrument definition. Configured panels select
components from that definition by key. Mirror shape controls use the
published actuator positions, command units, limits and basis definitions.
Image overlays use advertised sensor and region definitions. Display settings
belong to the panel and are stored independently of owner metadata.

## Scientific artifact loading

An artifact must match the declared target schema, dimensions, layout and
units before the adapter can stage it for the owner. Browser handles refer to
opaque prepared artifacts. Native files and their lifetimes stay on the host.
The RTC decides whether an admitted update applies.

See the [client interface](CLIENT_INTERFACE.md) for event and request
ownership and the [bridge guide](BRIDGE_IMPLEMENTATION.md) for transport
limits.

## Session compatibility checks

The native tests use 50 [RTC session cases](https://github.com/DarrylGamroth/pipewireao-rtc/tree/d26b01515e0da06747a38d98550cbbdbebac8d94/test/data/native-session-v1).
With SDK 5.0.1 configured and Cargo dependencies cached, run them offline.
They require no live owner or hardware.

```sh
cargo test --locked --offline -p pipewireao-gui-native --lib native_rtc::session::
```

For the two-way check, install Julia 1.13 with General and
[PackageRegistry](https://github.com/DarrylGamroth/PackageRegistry).
Run [scripts/check-native-session.sh](../scripts/check-native-session.sh).
It fetches the pinned RTC commit, compares both files and sends a 272-byte
Rust Status request to the Julia decoder. Version 1, operation 3, endpoint
instance 24, controller 42, serial 18446744073709551615, instance 13,
token 11 and a one-second budget must match the RTC request exactly.

To refresh, review the RTC generator, index and expected actions together.
Update the commit in the script and copy `index.tsv` and `records.bin`
from that commit's `test/data/native-session-v1` into
[tests/data/native-session-v1](../tests/data/native-session-v1).
Check the index with `sha256sum` and update `INDEX_SHA256` in the
[fixture reader](../crates/native/src/native_rtc/session/tests/fixtures.rs).
Review changes in supported operations separately. Run both checks.
An unknown fixture format or wire version must fail.

### Results on 29 December 2026

The reader at `72391de` passed all cases against RTC `d26b0151` with Rust
1.101.0, Julia 1.13.5 and SDK 5.0.1. Tests detected altered bytes and a
changed verdict. The previous reader rejected `foreign-17`. Valid foreign
receipts for 17–19 now leave the client healthy, both idle and awaiting
Status. These operations remain unavailable for submission. Ordinary
operation 13 is distinct from [guarded Close](https://github.com/DarrylGamroth/pipewireao-gui/issues/11).

Work started from `f9e76fb` on `codex/gui-session13` in the clean
`gui-port14` worktree. The workspace passed 1,997 tests with 29 ignored.
Local coverage checks exercised all 35 changed production lines and
90.82% of workspace lines.

### Live multi-controller selection on SDK 5.0.1

[GUI #12](https://github.com/DarrylGamroth/pipewireao-gui/issues/12)
uses the [RTC reader expectations](https://github.com/DarrylGamroth/pipewireao-rtc/blob/d26b01515e0da06747a38d98550cbbdbebac8d94/test/data/native-session-v1/README.md#format-and-expectations).
The owner broadcasts completions to all subscribers. Readers validate known
optional operations even when they cannot send them. An accepted foreign
completion advances the observed token and cannot resolve a pending request.
A matching reply must have the same endpoint incarnation, controller identity,
token and operation. Malformed records and conflicting terminals still fail.
An unknown mutation outcome never authorizes replay.

Run `scripts/check-native-session.sh` with the SDK selected by pkg-config.
The [Julia fixture](../scripts/check-controllers.jl) starts from the same
graph-free session as the read-only adapter check. A Julia controller sends
two updates per case on a private core. The [Rust test](../crates/native/src/native_rtc/session/tests/transport.rs)
checks the first completion on an idle client and again on a newly attached
client. The fixture advertises the second accepted token and waits for the
new client's Status request before admitting it. It republishes the retained
completion, finishes the second update, then handles Status. A test-only
callback trace verifies both foreign deliveries while Status is pending.
Only the fresh Status matches. A second Status succeeds on the same connection.

On 29 December 2026, the observer at `430a2af` passed both operation 14 cases
and failed on the first operation 17 completion with `unknown runner operation`.
It decoded the foreign operation using the GUI command set before correlation.
The existing observer change in `2f5e190` covers 17–19. Starting from clean
`24cfd31` on `codex/gui-controller12` in `gui-controller12`, all eight
cases passed with Rust 1.101.0, Julia 1.13.5, RTC 0.10.11 at `d26b0151`,
PipeWireAO.jl 0.10.1 and PipeWireAO_jll 5.0.1+0.

| Foreign operation | Success | Negative completion (−EIO) |
| --- | --- | --- |
| 14, file parameter | Pass | Pass |
| 17, inline NDArray | Pass | Pass |
| 18, SRTC array | Pass | Pass |
| 19, SRTC property | Pass | Pass |

The Configuring session generated the negative completions through normal
dispatch. Successful graph results used RTC fixture payloads with the real
admitted identities and tokens. This verifies native delivery and selection.
No graph adoption, hardware behavior or timing was measured.

The standalone read-only adapter check, 339 interoperability assertions and
106 guarded Close assertions passed. The workspace passed 1,998 tests with
31 ignored by default, plus five subprocess checks. Formatting, Clippy and
the shared WASM check passed. Workspace, private registry, engineering and
multi-controller tests covered 93,847 of 102,698 lines (91.38%), including
all executable changes in the native callback.

## First Close after recovery release

[GUI #11](https://github.com/DarrylGamroth/pipewireao-gui/issues/11) adds
support for the guarded form of operation 13 defined by
[RTC-DEV-032](https://github.com/DarrylGamroth/pipewireao-rtc/blob/d26b01515e0da06747a38d98550cbbdbebac8d94/docs/operations.md#rtc-dev-032--protective-correction-recovery).
Release leaves the loop open. Selecting Close captures the owner instance,
recovery request token, scientific recovery generation, adopted release
generation and all controller generations in graph order. The desktop, TUI
and full bridge recheck that selection at dispatch. Changed or incomplete
evidence blocks Close. Select it again only after checking fresh readback.

A guarded request carries this proof in the third operation field. The
owner compares it under serialized admission and writes only the requested
closed property. After one controller closes, a separate Close for its peer
must include the first controller's newly adopted generation. Open and
unguarded Close use the existing two-field operation. No failed or uncertain
Close is retried.

Full-profile bridge loop intent tag 5 carries the proof. The matching
PropertiesSet command includes the same proof after the values. Generic
browser writes and the restricted profile cannot submit this operation.
Deploy the browser bundle with the matching bridge and reload older tabs.
An older full-profile decoder may disconnect on an unfamiliar loop choice.

### Verification on SDK 5.0.1

Started from clean GUI `861d85d` on `codex/gui-close11` in `gui-close11`,
isolated from local profiling edits. The original native decoder rejected
the 456-byte Julia `guarded-close` case with a payload arity error. The
pinned RTC `d26b0151` index describes the earlier GUI's support as
`unavailable`. The Rust selector now requires this specific case to match
the typed request and bytes. All other case verdicts and both files stay
unchanged.

Run `cargo test --locked --workspace guarded_close` and
`scripts/check-native-session.sh` with the SDK and registries above.
The [admission test](../scripts/check-recovery-close.jl) sends the adapter's
actual Rust encodings through Julia ingress and RTC's property admission
code using its scripted graph transport. It checks the content and count
of writes separately from successful decoding. These tests exercise
software behavior on synthetic graphs. They do not qualify physical mirror
motion or a live multi-controller recovery.

The 29 December 2026 run with Rust 1.101.0, Julia 1.13.5, PipeWireAO.jl
0.10.1 and PipeWireAO_jll 5.0.1+0 passed 106 admission assertions. Each
row below used a fresh graph snapshot.

| Rust request and observed state | Property writes per case |
| --- | ---: |
| Matching first Close, ordinary Open, ordinary Close | 1 |
| First coupled controller, then its peer with updated generations | 1 |
| Missing guard or a guard that no longer applies | 0 |
| Stale owner, token, recovery generation or release generation | 0 |
| Missing or reordered peer, stale or pending adoption on either controller | 0 |
| Stale first controller before the second Close, or selected branch unready | 0 |

The staged peer test also reproduced an inconsistent readiness label when
the first controller changed again. The same check now blocks dispatch and
withdraws the ready indication. The shared session suite passed 339
assertions including Rust Status. The Rust workspace passed 1,998 tests
with 30 ignored by default, plus five subprocess checks. Formatting,
Clippy and the shared WASM check passed.

The native coverage harness reached 92.45% of workspace lines
(94,947 of 102,696) and exercised 261 of 267 changed production lines.
After supplying the missing Chromium NSS and NSPR libraries in a temporary
directory, the live module stage passed with two browser clients, including
stream observation, session switching, read-only RTC Status and unload.
The separate live Status fixture uses RTC 0.10.5. The guarded admission
test uses RTC 0.10.11 at the pinned revision above. The private core logged
D-Bus, buffer negotiation and port suspension warnings during the lifecycle
tests. The sample and teardown assertions passed.
