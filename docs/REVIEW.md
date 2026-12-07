# PipeWireAO workstation code review

Reviewed 2026-12-07 at `6eab76cb7a10d3156e4540c91e31a84d9a75a84d`. This includes the three TUI artifact-picker and background-read commits after local `main` at `fb92642`. Uncommitted fixture dependency updates in the development checkout were outside this baseline.

All 13 findings have been addressed. See the [resolutions](#resolution-of-the-findings) and [verification results](#verification-of-the-fixes).

## Assessment at the reviewed commit

Fix terminal transaction completion and recovery input first. One can stop ordinary transactions for the rest of a session. The other can turn a held key into a request to release a protected reference. Next, bind browser scalar readback to the exact graph instance. All three can be fixed at existing boundaries.

The workspace separates shared state and scientific presentation, native I/O, bridge policy, and host rendering. The desktop and browser already use the same egui panels. The TUI also reuses the RTC model, correction-loop semantics, chart history and mirror data. The most valuable additional sharing is a request-completion lookup for all frontends and an exact graph-readback check for all browser write paths. I would retain separate terminal input handling, browser file ownership, native file dialogs, and bridge permission checks. Each has a different lifetime or authority.

## Findings

All findings below are open at the reviewed commit. P1 marks a defect to address before the next release, P2 a functional or data-integrity defect with a narrower trigger, and P3 a narrower interoperability issue. Each entry identifies the evidence and a regression check. Source-traced outcomes describe reachable behavior, without claiming that an operational session encountered it.

### REV-01 · P1 · The TUI loses transaction receipts when history fills

After eight retained mutations or failures, the shared RTC model keeps a new successful read in `last` and preserves the significant outcomes in its eight-entry history. The TUI searches only that history. Two isolated tests reproduced the consequences. A valid preflight read stopped a transaction before submission. A valid readback after an accepted write displayed “Readback unavailable.” In a disposable copy, looking up the full request in `last` first and then history made both tests and all 51 existing TUI tests pass. Keep the history retention policy and test both paths through TUI polling. [TUI completion](../crates/tui/src/app.rs) · [Shared outcome retention](../crates/client/src/rtc/model.rs)

### REV-02 · P1 · A held Reconcile key can release the recovery hold

The TUI maps both **Reconcile** and **Release hold** to `v` and resolves each key event against the action currently offered. It accepts repeat events. If fresh owner observations qualify the protected reference while the key is held, the next repeat can request release. Release permits manual edits while correction remains open. The egui control already guards against one gesture activating a successor action. Give the two intents distinct shortcuts. In a synthetic recovery sequence, repeat the original key across qualification and require a new release gesture before sending the mutation. Verified by tracing input, dispatch and the recovery state machine. [TUI shortcuts](../crates/tui/src/app.rs) · [Terminal input](../crates/tui/src/main.rs) · [Recovery semantics](../crates/client/src/rtc/correction_loops/recovery.rs)

### REV-03 · P2 · Scalar write admission can reuse readback from a replaced graph

The bridge validates a scalar against the current node's property description and cached owner values indexed by graph name. When a graph is replaced under the same name, the bridge invalidates its graph-identity proof. Correction-loop operations consult that proof, but scalar admission reads the unfiltered cache. With compatible scalar metadata, the old read can qualify a request against the replacement. Require a matching graph serial and connection generation for the owner read, including when replacement happens while the read is outstanding. Test both cases and require a fresh read on the replacement before dispatch. Verified by tracing bridge admission, pending reads and model updates. [Bridge RTC admission](../crates/bridge/src/rtc.rs) · [Owner property cache](../crates/client/src/rtc/model.rs)

### REV-04 · P2 · Reconnect disappears when only native RTC control disconnects

The desktop decides whether to show **Reconnect** using the PipeWire observation connection. A lost RTC request connection can clear the RTC state while leaving the observer and previous RTC session intact. Users then have to rediscover or reselect the session although telemetry may still be visible. Base the action on which connection was lost and which target can be reattached. Test RTC loss with a healthy observer, and preserve PipeWire-only reconnect. Verified by tracing the two independent connection states. [Connection dialog](../src/main/connection.rs) · [RTC event processing](../src/main/rtc_session.rs)

### REV-05 · P2 · A definitively rejected observation can wait indefinitely for its first frame

Once the bridge finds the requested node it clears its source-discovery deadline. If native setup subsequently rejects the advertised metadata before creating a stream, it writes a graph diagnostic. The sample subscriber waits for a frame or a source-specific invalidation, and receives neither from that path. Propagate definite setup failure to that subscriber. Preserve waiting for a valid source that is idle or still negotiating. Test a rejected metadata profile before the first frame alongside a healthy idle source and verify that the rejected subscription releases its resources. Verified by tracing the native and bridge loops. [Native observation setup](../crates/native/src/pipewire_worker/sample_observation.rs) · [Bridge subscriber](../crates/bridge/src/observation.rs)

### REV-06 · P2 · Port observation survives replacement of the selected upstream link

The shared resolver finds the producer-to-queue link and retains its endpoints. Its proof omits the link's own ID and serial. If removal and recreation arrive in a single graph snapshot with the same endpoints, the old proof compares equal and can keep the old subscription or sample eligible. Include the link identity in producer-port proofs. Test changing only the link serial and cover direct queue-output selection separately. Verified against the resolver, equality check and registry contract. [Port observation](../crates/client/src/client/port_observation.rs) · [Registry contract](BRIDGE_IMPLEMENTATION.md)

### REV-07 · P2 · One oversized HDU makes a usable browser FITS extension inaccessible

A valid file with a 33,554,433-sample U8 primary and a one-pixel extension was cataloged with both HDUs. The current reader rejected the primary at its 256 MiB decoded limit and successfully read the extension as 42. The browser automatically tries the first image and, on a dataset-read error, closes the uploaded file and clears its catalog. Reopening selects the same primary again. Keep the upload and HDU selection usable after an individual read rejection. Release partial decoded data separately and close the file when its handle or connection is actually lost. Add a browser test that selects the small extension after the primary fails. Reader behavior reproduced, browser cleanup verified from source. [Browser file handling](../browser/src/file_io.rs) · [Bridge decoded storage](../crates/bridge/src/files.rs)

### REV-08 · P2 · An unsupported sibling HDU hides a supported image

In a second valid file, the shared reader read the primary pixel as 17 by index, yet catalog discovery failed because an adjacent image had rank nine. Both file inspection and artifact selection need the catalog. Distinguish a well-formed, unsupported HDU from a malformed file or I/O error. Enumerate supported images with their physical HDU indices, retain direct-read validation and provide a useful error when none qualify. Use the mixed-rank file and a malformed-file control as regression cases. Reproduced through the production reader. [FITS catalog enumeration](../crates/native/src/artifact_reader.rs)

### REV-09 · P2 · Exported FITS axis provenance has the wrong rank

The shared inspection exporter always emits three entries for `axis_order`. Exports through the actual UI and encoder gave `[1,2,3]` for rank one, two and four. The rank-four case also recorded two slice coordinates. A permuted rank-three case correctly recorded `[3,2,1]`. Build the mapping for every physical axis present in the source. Check the axis list, selected coordinates and pixels for all four cases. One existing browser expectation explicitly encodes the extra axis for a 2-D image. [Inspection export](../crates/client/src/fits_inspection/array.rs) · [Browser expectation](../tools/browser-review/large_inspection_review.py)

### REV-10 · P2 · Inspection exports lose original header cards

The selected HDU owns an ordered, bounded list of header cards. The exporter reconstructs a shorter dataset record from individual fields and drops that list. An encoded fixture lost both its `OBJECT` and `CRVAL1` cards. Retain the source cards in the provenance table as documented. A card describing the source coordinate system belongs with the source metadata when the exported plane has been sliced or permuted. Round-trip the original ordered cards, including a repeated keyword, through the export. [Dataset serialization](../crates/client/src/fits_inspection/array.rs) · [Export contract](FITS_EXPORT.md)

### REV-11 · P3 · Named-plane exports omit a known unit from the FITS image

The ndarray panel knows the selected plane's units. Its export passes the plane index and source shape and layout, while the FITS writer looks for a top-level `units` field to generate `BUNIT`. The full descriptions can still appear in provenance, but a standard FITS reader cannot recover the displayed plane's unit from its image header. Freeze the selected unit with the selected plane and check two planes with different units and a third with unknown units. Verified from the panel, plane exporter and card writer. [Plane export](../crates/client/src/array_display/frame.rs) · [Unit card writer](../crates/client/src/fits_export.rs)

### REV-12 · P3 · The browser wire fields can contradict a video's acquisition record

Native video capture validates optional acquisition and classification records. The bridge retains metadata records but unconditionally emits absent typed acquisition, optical and electrical fields for video. A consumer of the typed fields can therefore see “identity absent” for a frame with a valid acquisition record. Carry the validated video facts through the owned sample and test a decoded bridge frame with present and absent metadata. Verified against the video branch and published sample contract. [Sample encoding](../crates/bridge/src/service.rs) · [Native capture](../crates/native/src/pipewire_worker/sample_observation/stream.rs) · [Wire contract](BRIDGE_IMPLEMENTATION.md)

### REV-13 · P2 · Native write opt-in tests do not exercise command dispatch

The session tests set `allow_updates` themselves and verify it resets on session change. No production decision reads that flag. The tests can therefore stay green if a freshly attached native client immediately admits a write. The documented native interface calls for explicit enablement. Decide whether that means session-level enablement or the individual operator command. Exercise that decision at the real dispatch boundary, including after reconnect, and remove the unused state if a command gesture is the intended policy. The inert test is confirmed by source. The intended native interaction needs an explicit decision. The browser enforces its own permission on the bridge. [Session tests](../crates/client/src/view_panel/rtc/tests.rs) · [Desktop panel](../crates/client/src/view_panel/rtc.rs) · [Native contract](NATIVE_RTC_CLIENT.md)

## Resolution of the findings

| Finding | Change | Regression check |
| --- | --- | --- |
| REV-01 | The TUI and mirror controls look up the exact request in both the latest outcome and retained history. | Fill the history with significant outcomes, then complete preflight, write and readback. |
| REV-02 | The Session panel uses `v` to reconcile. An unmodified `u` selects the qualified hold and `Enter` releases it. | Hold Reconcile across qualification, send repeated `u` presses as a legacy terminal would, and try Ctrl+U. Verify that releasing requires a separate Enter and still-current owner evidence. |
| REV-03 | Browser scalar admission requires an owner Properties reply for the current graph generation, object ID and serial. | Replace the graph before and after a Properties reply, then verify that only a fresh read permits a write. |
| REV-04 | The desktop reconnects the failed channel. A healthy observer stays attached across successful control reverification of the same RTC instance. | Exercise both one-sided disconnects. Change the incarnation, endpoint or remote and check that the observer detaches. A late Stop reply from the old generation has no effect. |
| REV-05 | A definite observation setup failure retires the sample subscription with its diagnostic. An idle or negotiating source can still publish its first frame. | Compare rejected and pending metadata and check subscription cleanup. |
| REV-06 | Subscriptions to a producer port retain the upstream PipeWire link ID and serial alongside the queue endpoints. | Replace the link while keeping both endpoints and check that the old subscription is invalid. |
| REV-07 | Browser HDU read failures release the decoded dataset and retain the catalog while the uploaded file exists. | Reject a large HDU, interrupt a different HDU, export a usable extension from the same upload, then lose the file handle. |
| REV-08 | Native FITS catalogs skip individually unsupported images, retain physical HDU indices and report malformed extensions. | Open a supported extension next to an unsupported image, then check a malformed extension and the existing size limits. |
| REV-09, REV-10 | Inspection export records an axis number for each physical dimension and keeps the selected HDU's ordered source cards in provenance. | Read back pixels, axis order, slice coordinates and repeated source cards at ranks one through four. |
| REV-11 | A named-plane export freezes the selected plane's units with its pixels. | Read the primary header and pixel from two planes with different units and a third with no unit. |
| REV-12 | Video frames carry validated acquisition, optical and electrical classification through native capture, bridge encoding and browser projection. | Decode bridge frames with present and absent metadata. |
| REV-13 | A deliberate control action or transaction Submit authorizes that operation on the verified attachment. Loss of verification retires deferred gestures. | Render the native Session panel, click Stop, reconnect to another synthetic session and inspect requests at the adapter boundary. |

## Verification of the fixes

- The default locked native workspace suite passed 1,661 tests. The local CI-equivalent run also exercised private PipeWire and RTC fixtures, module load and unload, and browser streaming and switching. It covered 75,533 of 83,316 native lines (90.66%) against the 90.01% gate. The two opt-in FITS size tests passed separately.
- Chromium passed management receipts, RTC deadlines, disconnect during a batch, reconnect, artifact selection and inspection HDU recovery. The new inspection case rejects a truncated worker input, retries export of the same HDU, and reads the pixel, unit, axis order and ordered source cards from the downloaded FITS. The case runs in the browser CI job.
- Native and WASM Clippy, project formatting, browser dependency boundaries and both worker request-fidelity tests passed. Native Clippy emitted the five previously recorded warnings in the vendored Wayland dependency.
- The pre-merge TUI regression reproduced an unintended Release hold request from Ctrl+U. All 56 TUI tests passed after the input change, including legacy repeated presses, owner replacement, reconnect and mouse activation.
- Tests used synthetic sessions. A browser resolving producer-port subscriptions needs the updated bundle to supply the upstream link identity. Update the browser and bridge together when deploying these changes.

### Large inspection export

In one release-build Chromium run, exporting a 4096 × 3072 decoded F64 plane (96 MiB) took 45 ms from pointer release to worker creation, 92 ms to the worker's first request for pixels and 395 ms to the download. The longest animation-frame interval during export was 62 ms. The static canvas painted three times, with a longest in-export gap of 343 ms. The harness checked every output pixel and the provenance table. These timings describe this run on a shared host. Named ndarray planes and the 128 MiB limit were outside the timing run.

## Other areas reviewed at the original commit

| Area | Scope and conclusion |
| --- | --- |
| Shared UI and scientific panels | Reviewed data binding and visibility, WFS and mirror presentation, telemetry history, file inspection, and FITS source-to-export paths. Keep physical identities, units, slice coordinates and formatting separate. The provenance issues above affect both egui hosts. |
| Desktop, browser and terminal | Followed session selection, request history, transaction staging, completion, reconnect and error display across hosts. Reuse the shared model for completion and connection decisions. Keep host-specific input and layout code local. |
| PipeWire and bridge | Reviewed the native observation worker, sample ownership, WebSocket routing, module lifetime and read/write admission. Preserve the single loadable module. Share the exact-identity checks within it. |
| Build, delivery and support tools | Reviewed workspace boundaries, lockfiles, vendored Wayland patch and attribution, launch scripts, CI, dependency update configuration and fixture entry points. The native coverage gate is 90.01%. Browser WASM and JavaScript are outside that number. The worker download/failure harness exists, but the Chromium CI scenario list does not run it. A small generated FITS download is a useful CI addition when fixing export. |

The three shipped clients are Rust applications. Development still uses Julia for graph fixtures and public RTC integration coverage. A device-specific eGrabber fixture also remains under `scripts/`. This distinction matters when deciding which tools a GUI contributor must install. [Fixture project](../scripts/Project.toml) · [CI jobs](../.github/workflows/ci.yml)

The original review raised a performance question for large file-inspection and named-plane exports. The browser streams bytes to a worker, but the UI click handler first materializes the entire selected plane. A 4096 × 4096 inspection plane allocates 128 MiB there. Measure the time from click to first worker request and the longest paint gap before changing ownership or threading. This review established the allocation and call path, not a latency measurement. [Click handler](../crates/client/src/array_display.rs) · [Inspection plane conversion](../crates/client/src/fits_inspection/array.rs)

## Validation at the reviewed commit

The review used synthetic data and private test runtimes. The report is the only tracked change. The focused receipt experiment and FITS probes ran outside the reviewed source tree.

| Check | Result |
| --- | --- |
| Locked native workspace, SDK 4.0.5 | 1,649 passed, zero failed, 25 opt-in cases skipped by the default command. |
| Formatting, native Clippy, browser dependency boundaries | Passed. Clippy reported five existing style warnings in the vendored Wayland dependency. |
| Private registry and module | All four opt-in registry/observation tests passed. The loadable bridge completed two load/unload cycles. The private SDK reported its optional D-Bus support library was unavailable. |
| Large FITS files | Both opt-in size-limit tests passed, including a 256 MiB decoded cube, a 128 MiB exported plane and rejection above the export limit. |
| Browser | Production WASM check and instrumented application build passed. Both export-request fidelity tests passed. Chromium artifact-HDU selection and connection/recovery scenarios passed with zero page errors. The Chromium interaction-harness self-check also passed. |
| Fixture scripts | All 133 Julia assertions passed across layout export, discovery and graph fixtures. These tests use definitions and synthetic inputs. |
| Targeted defect checks | REV-01 reproduced twice on the reviewed code and passed twice with the isolated lookup change. Production reader, UI and encoder probes reproduced REV-08 through REV-10 and the reader-side condition for REV-07. |

The review did not issue commands to an operational RTC or qualify hardware, real-time performance, or every deployment configuration. Line coverage was not remeasured for this report. The workspace test count and the CI coverage threshold measure different things.

## TUI keyboard navigation review

Reviewed the terminal input paths at `2900438` against the actions offered
by the Workspace, panel toolbars, and Settings.

| Finding | Confirmed behavior | Resolution and regression check |
| --- | --- | --- |
| TUI-KEY-01 | Tab switched between page types. It could skip visible pinned panels, and Shift+Tab had no reverse action. | Tab follows the painted tiles and Settings in both directions. The workspace focus test visits pinned and unpinned panels and checks that reversing keeps the original tile reachable. |
| TUI-KEY-02 | Available RTC lifecycle commands had keyboard handlers but were missing from the visible shortcut hints. | F1 lists the current commands even when the footer is truncated. The RTC fixture checks Start, Stop, Reset, and Refresh through the keyboard and verifies that modified keys and keys pressed in Help do not send them. |
| TUI-KEY-03 | Searches, proposed values, and file paths each implemented their own append-only editing. | A shared editor moves the cursor and edits text in place. Tests cover UTF-8 boundaries, correcting a Workspace search, inline transaction editing, FITS selection and import, and Event log export. |
| TUI-KEY-04 | List navigation and choice editing varied by panel. | Home and End move to list boundaries. Arrows navigate tree rows and select adjacent choices. The existing fixtures cover WFS readouts, DM shape controls, chart Settings, request history, and log scrolling. |
| TUI-KEY-05 | When the grid shrank, it could hide a visible pinned panel while keeping an unpinned panel. | The resize test checks that the pinned panel stays visible, Tab and Shift+Tab still reach both displayed panels, and expanding restores the full grid. |

RTC mutations, release confirmation, scalar submissions, DM shape commands,
and artifact registration were exercised against simulated owners. The live
terminal check used Classic for attachment, panel navigation, Settings,
request history and log export.
