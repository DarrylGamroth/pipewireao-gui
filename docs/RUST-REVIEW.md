# Rust workspace review

12 December 2026 · [main at fa6b0ef](https://github.com/DarrylGamroth/pipewireao-gui/tree/fa6b0efdb3982b46477f5c3c88d5543961155036) · GUI, browser, TUI, shared client, native services, bridge and module

## Priorities

Start with the order in which the browser processes direct engineering replies, property snapshots and disconnects. A successful first edit can cause the second edit to be rejected. A disconnect can erase a result the browser already received. Both problems lie outside the RTC transaction path covered in the [previous package review](GUI-TUI-REVIEW.md).

The Rust findings below are open. P1 affects operator commands or their reported outcome. P2 affects data retention, availability or consistent interpretation. P3 covers test reliability and maintenance. The [Arrange browser test](#arrange-browser-test) has a separate local fix.

## Correctness and interfaces

### RUST-01 · P1 · A second engineering edit can be submitted against stale Props

**High confidence.** Reproduced in the shared reducer. The browser and bridge ordering is established from source.

The [editor](../crates/client/src/property_editor.rs#L448) accepts a second edit while the first write is pending. The [bridge](../crates/bridge/src/engineering.rs#L308) produces `ObservedAfterSubmission` only after the native Props revision advances. Its [observation service](../crates/bridge/src/service/observation.rs#L77) sends that receipt before the Registry update. The browser still has to fetch the new Props. The [browser host](../browser/src/main.rs#L525) dispatches follow-ups after each event.

The [reducer](../crates/client/src/client/model.rs#L870) immediately takes the queued draft and [builds the request](../crates/client/src/client/model.rs#L1004) using the previous revision. The [browser cache](../crates/client/src/browser_adapter/socket.rs#L1540) or the [native guard](../crates/native/src/native_adapter.rs#L671) will reject that stale revision.

**Evidence.** A temporary Rust executable linked the unchanged client and used the [existing two-edit fixture](../crates/client/src/client/tests.rs#L71). I delivered the receipt before the second graph snapshot. The model emitted the 3000 edit with base revision 1. After injecting the expected stale submission failure and delivering revision 2, the model had no draft, no in-flight write and no follow-up. The last result was rejected. The existing test delivers the graph first.

**Repair and test.** Separate completion of the first write from readiness of the next draft. Keep the draft until a newer matching Props observation is available with unchanged source, schema and authority. Test both delivery orders, an unrelated sparse update, replacement and disconnect. Require exactly one second submission at revision 2 in the valid cases. Preserve the revision guards and never replay an uncertain write.

### RUST-02 · P1 · Socket teardown can erase received engineering results

**High confidence from source.** The [events inbox](../crates/client/src/browser_adapter/socket.rs#L35) clears queued frames on [close or error](../crates/client/src/browser_adapter/socket.rs#L119). If a terminal property receipt arrives immediately before close, the next poll sees only the failure. A second path loses a [decoded stage](../crates/client/src/browser_adapter/socket.rs#L489) when a later frame fails and [attachment retirement](../crates/client/src/browser_adapter/socket.rs#L584) clears every pending event.

The [model](../crates/client/src/client/model.rs#L1137) then records an in-flight property as indeterminate. This can change a known rejection or observation into an unknown outcome. The bridge also [sends a specific indeterminate reason](../crates/bridge/src/service/observation.rs#L77) before [closing the connection](../crates/bridge/src/async_service.rs#L210).

**Repair and test.** Follow the bounded receipt ordering in [browser RTC](../crates/client/src/browser_rtc.rs#L178). Drain and correlate the valid prefix, preserve terminal results in history, retire transport state and suppress follow-up writes during retirement. Test receipt then close in one poll, receipt then malformed envelope, wrong correlation, and close without a receipt. Only unresolved requests should acquire a generic unknown result. Assert no new write leaves the browser.

### RUST-03 · P2 · Sample verification can wait forever for the first Registry

**High confidence from source.** Both [timer scheduling](../crates/client/src/browser_adapter/socket.rs#L307) and [expiry](../crates/client/src/browser_adapter/socket.rs#L1272) require an existing Registry. A sample WebSocket that opens and stays silent, or only sends Hello, never reaches the five-second check. It occupies one of [16 source slots](../crates/client/src/browser_adapter/admission.rs#L6) while the primary events connection remains healthy.

**Repair and test.** Start the deadline when opening the sample stream. Use the same phase and deadline for wake-up and expiry. A small state enum could distinguish awaiting Registry, awaiting Subscribe acknowledgement and active. The current code [marks the stream subscribed when sending](../crates/client/src/browser_adapter/socket.rs#L1312) and clears its outstanding ID on reply. Exercise silence, Hello only, an unusable Registry, missing acknowledgement and a verified idle source with a controlled clock. Also bound the [pending rate change](../crates/client/src/browser_adapter/socket.rs#L1380), since one unanswered update blocks every subsequent rate change. Preserve bounded recovery for the exact route. An idle verified source should remain attached.

### RUST-04 · P2 · The native and portable scalar decoders disagree

**High confidence.** Reproduced with the same bytes on both paths.

The [native decoder](../crates/native/src/native_property.rs#L381) copies a floating choice into [constraints](../crates/native/src/native_property.rs#L452). The [portable decoder](../crates/client/src/bridge_properties.rs#L428) rejects any non-finite member. An offline Rust probe serialized a writable SPA Double Range for `gain` with a default of 0.25 and minimum of 0.

| Maximum | Native projection | Browser projection |
| --- | --- | --- |
| 1 | Writable, maximum 1 | Writable, maximum 1 |
| NaN | Writable, maximum NaN | Rejected |
| Positive infinity | Writable, maximum infinity | Rejected |

This demonstrates a metadata mismatch. The probe performed no device write.

**Repair and test.** Keep byte decoding and native serialization in their adapters. Share validation of the decoded choice and the projection of common name, label, visibility and role metadata. Preserve [unavailable read-only measurements](../crates/native/src/native_property.rs#L631). Feed one serialized corpus to both projections, varying storage, writable flag, range, step and non-finite members. Use the owner contract to settle any intentionally unbounded ranges.

### RUST-05 · P2 · Failed TUI layout creation deletes an existing file

**High confidence.** Reproduced with the [layout writer](../crates/tui/src/arrange.rs#L183) extracted unchanged into a temporary Rust program using a JSON value as the payload. With both the catalog and its PID-derived temporary path populated, `create_new` returned `AlreadyExists`. Cleanup removed the pre-existing temporary file. The original catalog survived.

**Repair and test.** Acquire ownership before installing cleanup. Use a unique same-directory temporary file with RAII cleanup, or open with `create_new` before entering the block that removes failed writes. Preserve sync and atomic rename. Add the collision to the [existing failure tests](../crates/tui/src/arrange.rs#L856) and verify both original byte sequences, draft retention and a successful retry.

### RUST-06 · P2 · Desktop layout acknowledgement only verifies the process cache

**High confidence from source.** [Desktop persistence](../src/main/navigation.rs#L30) reads the catalog, writes it back and acknowledges it immediately when the returned string matches. [Flush follows later](../src/main.rs#L743). The pinned eframe 0.38.0 native implementation loads `app.ron` at construction, reads and updates a private map, then flushes a clone on a worker thread. See `eframe-0.38.0/src/native/file_storage.rs` lines 116–126 and 150–192.

Two desktop instances opened on the same catalog can each save a different name. The second instance still sees its original map and its full-file flush can erase the first name. A disk write failure also occurs after the [dirty names are cleared](../crates/client/src/workspace/arrange_ui.rs#L76). The [merge test](../crates/client/src/workspace/arrange_ui.rs#L667) supplies an already fresh second catalog, and the [desktop test](../src/main/workspace_tests.rs#L161) uses one in-memory store.

**Repair and test.** Give named desktop layouts a fallible persistence boundary that serializes read, merge and replacement across writers. Migrate existing names without disturbing manual dock geometry. Acknowledge only a successful replacement. Test independent handles opened before either save, a stale subsequent autosave and an injected write failure followed by retry. The TUI already rereads the file on save, though simultaneous read-modify-write operations would also need serialization.

## Rust design, reuse and tests

### RUST-07 · P3 · Exact-port validation copies the entire graph during polling

**High confidence in the copies.** Timing impact is unmeasured. The [port check](../crates/client/src/browser_adapter/socket.rs#L1125) clones the node, port and link vectors into a synthetic `ClientSnapshot` for every active exact-port stream on each [adapter poll](../crates/client/src/browser_adapter/socket.rs#L1416). The same construction occurs at [selected admission](../crates/client/src/browser_adapter/socket.rs#L1450), [port admission](../crates/client/src/browser_adapter/socket.rs#L1502) and [recovery](../crates/client/src/browser_adapter/recovery.rs#L60).

[Route resolution](../crates/client/src/client/port_observation.rs#L23) only needs the generation, connection status and borrowed slices. Use a small borrowed graph view constructed from either snapshot type. Keep the owned route proof and all uniqueness and serial checks. Run the [replacement and ambiguity tests](../crates/client/src/client/port_observation/tests.rs#L90) against both inputs. Compare allocations for 1 and 16 exact-port streams on an unchanged graph before estimating a speedup.

### RUST-08 · P3 · An SHWFS identity test depends on real rendering time

**High confidence in the dependency.** This is a separate risk from the observed Arrange failure. No SHWFS failure was observed in this review.

The [composite test](../crates/client/src/view_panel/tests.rs#L71) builds detector data, tests retained measurements, checks summary placement, restores preferences and exercises missing and malformed groups. Its [two consecutive draws](../crates/client/src/view_panel/tests.rs#L258) require the earlier frame to remain available. [Receipt](../crates/client/src/view_panel/wfs_overlay/native.rs#L124) and [render](../crates/client/src/view_panel/ndarray.rs#L514) sample real time. The [retention limit](../crates/client/src/view_panel/wfs_overlay/native.rs#L17) is twice the [33 ms default period](../crates/client/src/client.rs#L14). An interruption longer than 66 ms can make a correct renderer expire the tuple.

**Repair and test.** Keep one end-to-end rendering check with a complete, current group. Split geometry, source restoration and invalidation into independent tests using a shared fixture. Exercise retention and expiry using the [existing explicit clock](../crates/client/src/view_panel/wfs_overlay/native.rs#L1309), including the boundary and one nanosecond later. Do not relax production freshness.

### RUST-09 · P3 · Test setup and production limits have multiple owners

**High confidence.** Two small consolidations would remove concrete maintenance traps.

- [Client](../crates/client/src/test_ui.rs) and [native](../crates/native/src/test_ui.rs) define byte-identical `HeadlessContext` helpers. Each discards egui texture deltas after test frames. Keep that test-specific behavior in one source shared under `cfg(test)`. Check one geometry test in each crate and keep rendering tests on their real painter.
- The operator-view policy of 64 views, 96 identifier bytes and 160 title bytes appears in [desktop](../src/view_config.rs#L179), [browser](../browser/src/main.rs#L1740), [TUI](../crates/tui/src/main.rs#L29), [empty bridge configuration](../crates/bridge/src/configuration.rs#L34), [configuration load](../crates/bridge/src/configuration.rs#L69), [sessions](../crates/bridge/src/sessions.rs#L458) and [RTC](../crates/bridge/src/rtc.rs#L866). One shared associated constant on [ConfigLimits](../crates/client/src/operator_view/model.rs#L18) would keep the same document admissible at every handoff. Keep explicit custom limits for tests. Verify the boundary and one byte or view beyond it on all paths.

### What to keep

- [RtcAdapter](../crates/client/src/rtc/adapter.rs#L104) gives each backend its own artifact type. This keeps native leases and browser handles separate. [ClientAdapter](../crates/client/src/client/adapter.rs#L229) defaults unsupported configuration to an error. Preserve these boundaries and add conformance tests for event sequences.
- [Panel and PanelPresentation](../crates/client/src/panel.rs#L10) already separate borrowed inputs, typed actions and persisted presentation. The [ScalarFrame](../crates/client/src/array_display/frame.rs#L6) and [ShapeBasis](../crates/client/src/dm_control/basis.rs#L6) implementations serve different data sources through small interfaces. Keep rendering toolkit-specific. Share the state transitions and validated domain values.
- [Module teardown](../modules/bridge/src/module.rs#L23) joins the worker before destroying the loop event it can signal. Preserve that order and the adjacent safety rationale.
- Keep the [TUI transaction scenario](../crates/tui/src/app/tests.rs#L1980) that checks no replay across a real fixture socket. Its three boolean cases would be easier to diagnose as named tests backed by one catalog fixture. Bound [accept](../crates/tui/src/app/tests.rs#L2094) as well as reads so a missing expected request cannot strand the [join](../crates/tui/src/app/tests.rs#L2197).

## Scope and evidence

The read-only Rust review used the main checkout at `fa6b0efdb3982b46477f5c3c88d5543961155036`. The only prior local diff was the Julia fixture manifest. The browser fix changes Python only. The audit covered all 372 tracked, non-vendored Rust files mechanically, followed by manual tracing of high-risk paths and a separate adapter review. The hotspot scanner skipped no files and reported no truncated or disabled checks. Size and duplication signals were prompts for inspection.

| Area | Rust files | Test functions found |
| --- | ---: | ---: |
| Shared client | 202 | 1,139 |
| Native | 59 | 268 |
| Bridge and module | 34 | 132 |
| TUI | 27 | 98 |
| Desktop sources and integration tests | 29 | 147 |
| Browser | 17 | 6 |
| Rust tools | 4 | 1 |
| Total | 372 | 1,791 |

The source inventory includes gated tests and excludes external Python workflows. No two test bodies matched after removing whitespace and full-line comments. Masking number and string literals found two groups. The [colorbar tests](../crates/client/src/array_display/tests.rs#L1386) distinguish brightness, contrast and full-range movement. The [command-line tests](../src/view_config.rs#L385) check distinct non-UTF-8 arguments. Keep both groups. This scan does not prove semantic uniqueness. The highest-value missing tests vary the order of events against the same contract.

Three isolated, offline Rust probes exercised the unchanged client reducer, native and portable scalar parsers, and the extracted TUI write helper. Temporary build outputs were removed. The [existing CI run](https://github.com/DarrylGamroth/pipewireao-gui/actions/runs/48957852294) and [native coverage record](GUI-TUI-REVIEW.md#follow-up-validation) establish a 90.82% native line coverage baseline. No full suite, hardware, live RTC or latency qualification was performed for this review.

## Arrange browser test

**Fixed locally in `f8b69c4` on `codex/gui-arrange-timeout`.** The [failing CI job](https://github.com/DarrylGamroth/pipewireao-gui/actions/runs/48957852294/job/150579951310) timed out looking for `1. Fixture pixels`. Loading Alignment preserves slot order, and the prior saved layout already matched the storage check. The test could continue while the old dialog was closing. In one trace the Observing press landed at 5,533 ms, the old dialog disappeared at 5,541 ms and release occurred at 5,544 ms.

The updated test verifies the template transition, loaded name and dialog closure. Further constrained runs exposed resize and drag timing dependencies. It now checks the canvas size and the dragged title at the destination before releasing. The original assertions remain. No production behavior, global timeout or CI retry policy changed.

The replays used the failed job’s release review assets, Playwright 1.64.0 and Chromium 156.0.8078.4 on loopback. On a two-core affinity mask, six original runs timed out at Observing or its first slot. All six revised runs reached the expected slot. Two complete uninstrumented runs of `tools/browser-review/browser_state_review.py --case arrange-layout` also passed with no page errors. Those are local results. The fix has yet to run on GitHub.
