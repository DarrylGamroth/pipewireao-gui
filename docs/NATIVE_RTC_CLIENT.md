# Native RTC session attachment

The desktop and bridge use the same native session client. The
[RTC repository](https://github.com/DarrylGamroth/pipewireao-rtc) owns the
session discovery, request, completion and readback contracts.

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
[Live multi-controller testing](https://github.com/DarrylGamroth/pipewireao-gui/issues/12)
remains separate.

Work started from `f9e76fb` on `codex/gui-session13` in the clean
`gui-port14` worktree. The workspace passed 1,997 tests with 29 ignored.
Local coverage checks exercised all 35 changed production lines and
90.82% of workspace lines.
