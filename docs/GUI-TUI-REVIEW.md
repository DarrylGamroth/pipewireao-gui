# GUI and TUI package review

Reviewed on 2026-12-12 at `0441e57d2e9034cbdea3d69b3cbdaf4384531965`, the local GUI workspace’s main branch. This is a follow-up to the [earlier review](REVIEW.md). Its 13 resolutions remain a separate record.

## Resolution on the review branch

All six findings were reproduced and fixed in `codex/gui-tui-package-review`. The findings and line numbers below describe the original revision. The links in this table point to the regression checks in the working tree.

| ID | Resolution | Regression evidence |
| --- | --- | --- |
| WT-01 | The shared client now distinguishes owner refusal, failure after acceptance, failure before submission and unknown outcome. The unsent count includes a step that failed before submission. No automatic retry occurs. | [Ordered updates](../crates/client/src/rtc/updates.rs), [TUI writes](../crates/tui/src/app/tests.rs) and [browser session replacement](../tools/browser-review/batch_disconnect_case.py) check the outcome, partial progress and absence of replay. |
| WT-02 | TUI save reads the latest valid catalog, merges only the requested change and treats only a missing file as empty. Failed named saves retain the draft and name. | [Catalog tests](../crates/tui/src/arrange.rs) check byte preservation across Apply, visibility changes and named saves, plus a real path error, retry and additions by another instance. |
| WT-03 | The native worker resolves artifact ownership and releases admission before publishing a completion. Detached work retains admission while running. | [Native adapter tests](../crates/native/src/rtc_adapter/tests.rs) pause at release, check that no early event escaped, exercise a second submission after success and rule out replay after an unknown result. |
| WT-04 | Every browser tab list restores one keyboard entry point after a tab disappears. A surviving focus target takes precedence over the selected tab. | [Chromium accessibility test](../tools/browser-review/accessibility_review.py) hides the last and first tabs after arrow navigation and checks selection, one tab stop and entry from both directions. |
| WT-05 | The TUI records the tiles actually drawn even when Workspace is hidden. Hiding a chart selects the remaining tile. | [Workspace tests](../crates/tui/src/workspace/tests.rs) check rendered tiles, keyboard focus, chart state and layout contents at 50 and 170 columns. |
| WT-06 | Arrange uses a scrolling list when borders would obscure names. Navigation follows the list and the source stays visible when scrolled off screen. | [Preview tests](../crates/tui/src/workspace/tests.rs) visit every slot, check names and source markers, then verify the swap at 80 × 24 with six and eleven panels and at 54 × 17 and 120 × 24 with eleven. |

## Test review

A source scan identified 1,787 non-vendored Rust test functions in the original revision and 1,791 after the changes. Neither set contained duplicate bodies after whitespace and comment normalization. Of the nine tests flagged for lacking direct checks, seven delegate to shared round-trip assertions and two require specific panic messages. The two closest pairs in the original suite exercise distinct contracts, keyboard versus pointer placement and different non-UTF-8 command-line options. The browser and module review scripts repeat short fixture helpers. The scenarios make different assertions.

Two test claims needed stronger evidence. The [RTC identity check](../crates/native/src/rtc_adapter/live_tests.rs) now uses a successful Status response with only the identity missing, plus a valid control case. The [egui name test](../crates/client/src/workspace/arrange_ui.rs) now verifies the resulting text, including the space. Both checks passed. The manual review focused on the affected workflows and flagged cases. The scan cannot establish semantic uniqueness of every test.

## Follow-up validation

On Rust 1.100.0 with cargo-llvm-cov 0.9.1, `scripts/test-native-coverage.sh` passed with 79,689 of 87,748 native lines covered (90.82%, minimum 90.01%). The diff against the reviewed commit covered 216 of 222 changed native lines with LCOV counters (97.30%, including test code). The default run passed 1,747 tests including 98 TUI tests, with 25 gated tests skipped. The script ran eight gated cases separately on private fixtures, including registry, engineering and live RTC tests. All eight passed. Two Chromium clients verified streams, session switching and module unload. The coverage fixture used a development browser build with the optional WebAssembly name section stripped to fit the bridge’s 64 MiB asset limit.

Formatting, dependency checks, native workspace Clippy, all three WebAssembly checks and Clippy for both browser manifests passed. Two standalone browser library tests passed. The rebuilt development browser passed Chromium keyboard and accessibility checks and all six mocked scenarios for management receipts, RTC deadlines, disconnects during a batch, connection switching, FITS HDUs and Arrange. The keyboard test exercises removal of focused tabs. Disabling a tab in place was checked in source only.

The native build still reports five pre-existing warnings in vendored smithay-client-toolkit. The private PipeWire fixture logged port suspend warnings during teardown and passed its lifecycle checks. Seventeen gated tests were outside this run. These are local software results. They do not establish hardware correctness, timing qualification or remote CI status.

## Fixture review at merge

The fixture update pairs PipeWireAORTC 0.7.42 with its required SDK 4.0.12. The installer checksum matched the registered Linux x86-64 artifact. With the original lock and the updated project, a plain Julia instantiate still selected RTC 0.7.40 and SDK 4.0.11. The [live harness](../tools/module-review/live_coverage.py) now updates only the two pinned registry packages in a temporary project. The original manifest stays untouched.

The repeat coverage run started from the committed lock on Julia 1.13.5. It passed 1,747 default tests and eight gated tests, including RTC Status and native observation. Browser streams, session switching and unload passed. Line coverage was 79,690 of 87,748 (90.82%). The fixture requires Julia 1.13, excluding 1.10 LTS. AdaptiveOpticsSim and its PipeWire HIL package were absent from the resolved environment. The RTC AOS extension stayed unloaded, so this run gives no evidence about compatibility with the upcoming AOS changes.

The following findings and evidence describe the original review, before remediation.

## WT-01 · P1 · Ordered updates misreport failed operations as rejected

**Confirmed, high confidence.** [The shared batch reducer](../crates/client/src/rtc/updates.rs#L115) labels every rejected variant “Update N rejected.” The [native adapter](../crates/native/src/rtc_adapter.rs#L1103) distinguishes a failed completion from an owner refusal, and [the shared model](../crates/client/src/rtc/model.rs#L237) retains that distinction. [Request history](../crates/client/src/rtc/request_history.rs#L74) also distinguishes failures before submission. The batch message reaches [desktop](../src/main/rtc_updates.rs#L65), [browser](../browser/src/backend.rs#L681) and [TUI](../crates/tui/src/app/transaction.rs#L719).

In a scalar-plus-artifact batch, return the same error on the first request, once with `accepted=true` and once with `accepted=false`. Both produced “Update 1 rejected” with zero acknowledged and one unsent. Both correctly stopped before the artifact. The owner can have sent properties before synchronization or readback fails. An operator seeing “rejected” may resubmit a change that already took effect. No actual duplicate write was observed.

**Fix and regression check.** Use the same outcome classification as request history, retain the operation counts and show when fresh readback is needed. Test refusal, accepted failure, failure before send, unknown outcome and partial completion. Verify consistent language across all three clients and no automatic replay. Check the [TUI single-write message](../crates/tui/src/app.rs#L1369) against the same cases.

## WT-02 · P1 · Applying a TUI layout can overwrite an unreadable catalog

**Confirmed, high confidence.** [Decoding](../crates/client/src/workspace/arrange.rs#L148) rejects a future schema, and startup reports the problem. Both [automatic persistence](../crates/tui/src/arrange.rs#L112) and [named save](../crates/tui/src/arrange.rs#L239) then discard the read error and allow a replacement file.

Give the TUI a version 2 catalog with one named layout, Observer. Restore it, open Arrange and press Enter. The probe saw the unsupported-version message, then a version 1 file with the default Session layout and an empty named catalog. The original bytes were lost without an explicit reset.

**Fix and regression check.** Treat only a missing file as an empty catalog. Preserve the existing bytes and keep the draft available on all other read or decode errors. Share the merge decisions with [egui’s save path](../crates/client/src/workspace/arrange_ui.rs#L54). Cover Apply, visibility changes and Save named with newer versions, malformed data, oversized files, read errors and valid concurrent additions.

## WT-03 · P2 · The bridge can still be busy after publishing completion

**Confirmed ordering, high confidence.** The [native worker](../crates/native/src/rtc_adapter.rs#L588) keeps the shared admission permit in the queued request. It [publishes the event](../crates/native/src/rtc_adapter.rs#L663) before the permit [drops](../crates/native/src/rtc_adapter.rs#L115). Polling releases the adapter’s own slot. The [bridge](../crates/bridge/src/rtc.rs#L490) also requires the shared permit for a subsequent command.

A test-only barrier paused a fake worker immediately after a successful send. The consumer polled the reply, then tried to reserve the same shared slot with no competing client. It got “RTC operation is busy.” Letting the worker finish the iteration released the permit. This forced scheduling test demonstrates reachability. It does not measure frequency or explain earlier live logs.

**Fix and regression check.** Resolve native work and artifact retention, release admission, then expose completion. Retain admission for detached work while it is still running. Test both sides of that boundary with a barrier, including a successful first operation followed by a second operation and an interrupted request with an unresolved outcome.

## WT-04 · P2 · Hiding the tab with keyboard focus can remove the entire tab strip from Tab navigation

**Confirmed in Chromium, high confidence.** In the mocked browser, open PipeWire graph and then RTC session. With Session selected, move focus right to File inspection without activating it. Use Workspace to hide File inspection. Both remaining tabs had `tabindex=-1`, including the selected Session tab. Two runs reproduced this after 400 ms and 1.25 s. Hiding Graph after moving left instead restored the tab stop. The existing accessibility case exercises [arrow navigation](../tools/browser-review/accessibility_review.py#L169) and leaves the focused tab visible.

[Arrow handling](../browser/src/accessibility/dom.rs#L701) moves the single tab stop to the focused element. [Projection](../browser/src/accessibility/dom.rs#L172) removes vanished elements and reapplies attributes only to changed views. An unchanged surviving tab can keep the old [tab index](../browser/src/accessibility/dom.rs#L526) after the temporary focus marker disappears.

**Fix and regression check.** Reconcile each tab list after membership changes. Keep one enabled tab in the tab order, preferring a surviving focus target, then the selected tab. Test hiding the first and last tabs, disabling a focused tab, Tab and Shift+Tab entry, and arrow navigation without activation.

## WT-05 · P2 · Hiding a chart can bring Session back into a custom layout

**Confirmed, high confidence.** At 50 × 45 cells, focus Workspace with F2 and draw Session. Open Arrange with A, apply a draft containing an open chart and Graph, then press Enter on the chart to hide it. The test backend displayed Graph and Session. The draft had only Graph remaining.

[Rendering](../crates/tui/src/view.rs#L184) updates [the displayed panel list](../crates/tui/src/workspace.rs#L311) only when Workspace is drawn. In compact mode it disappears when focus returns to content. [The hide action](../crates/tui/src/workspace.rs#L735) selects the previously displayed Session and [the layout](../crates/tui/src/workspace.rs#L664) adds the focused panel to the grid.

**Fix and regression check.** Derive replacement focus from the current layout and rendered tiles independently of sidebar visibility. Verify the last valid panel, an empty layout, compact and wide terminals, resizing and hiding the sidebar.

## WT-06 · P2 · Five panel names disappear from an 80 × 24 Arrange preview

**Confirmed geometry, high confidence.** [Arrange](../crates/tui/src/arrange.rs#L379) leaves a 78 × 13 preview. [The grid](../crates/tui/src/arrange.rs#L483) permits one column at that width. With six panels and the two-column template, the measured heights were 2, 2, 3, 2, 2 and 2 rows. [Each slot](../crates/tui/src/arrange.rs#L402) puts its number in the border and the panel name inside. A two-row border leaves no interior. An operator must guess which panel they are moving.

**Fix and regression check.** Use an unbordered compact row or a scrolling preview when a slot would lose its title. Render six and eleven panels at 80 × 24 and a narrower size. Move through every slot and verify that the selected name, pick marker and placement target remain legible.

## Original scope and evidence

The review used a clean `codex/gui-tui-package-review` worktree at `~/.codex/worktrees/gui-tui-package-review/pipewireao-gui-public`. The original checkout had local changes to the module fixture project, manifest and installer. The local pins move PipeWireAORTC from 0.7.40 to 0.7.42 and PipeWireAO_jll from 4.0.11 to 4.0.12. Those files were reviewed separately and left unchanged. Test results below use the committed baseline.

The review followed selected workflows across every workspace package and the two separate browser manifests. It covered the shared client and RTC model, desktop host, TUI, browser, native adapter, bridge and module boundary. Areas examined included verification and mutation handling, artifacts, observation grouping and lifetimes, display units, panel state, accessibility, file inspection and layout storage. The review used source tracing, an independent check of RTC outcome handling, the repository suites, and focused counterexamples. It did not audit every vendored dependency.

| Check | Result |
| --- | --- |
| Rust 1.100.0 with the CI native SDK 4.0.2 | `cargo test --locked --workspace` passed 1,743 tests, excluding repeated subprocess runs. 25 gated tests were ignored. The standalone browser library passed 2 more. |
| Formatting and dependencies | `cargo fmt-project --check` and both standalone manifest formatting checks passed. The browser dependency check passed across six targets. |
| Native and WebAssembly builds | Workspace Clippy with all targets and warnings denied passed. `cargo check-wasm`, `cargo check-browser-live`, `cargo check-browser` and both standalone WebAssembly Clippy runs passed with locked dependencies. The vendored smithay-client-toolkit emitted five pre-existing parentheses and lifetime warnings. |
| Julia graph fixtures | All 154 checks in `scripts/runtests.jl` passed on Julia 1.13.5 with the committed project and manifest copied to a temporary environment. At the reviewed revision, the fixture project declared Julia 1.12 as its minimum. See the [current requirements](../scripts/README.md#julia-setup). |
| Chromium 159.0.8154.6 | The instrumented development browser passed [accessibility and keyboard navigation](../tools/browser-review/accessibility_review.py) and all six [mocked browser cases](../tools/browser-review/browser_state_review.py) used in CI. These covered management receipts, RTC deadlines, batch disconnects, connection switching, FITS HDU inspection and Arrange. A Playwright teardown warning after the first accessibility run did not recur on repeat. |
| Additional probes | Five targeted Rust checks in a disposable copy exposed WT-01 through WT-03, WT-05 and WT-06. A separate mocked Chromium test exposed WT-04. The probes did not change the tracked suite. |

The ignored tests include private daemon, simulated instrument and camera fixtures. Hardware, live observation with the new controller, timing, coverage and remote CI were outside the checks. No operator settings or live RTC state were changed by the GUI review.
