# Graph and shape settings checks, 18 December 2026

The `codex/graph-metadata` worktrees under `~/.codex/worktrees/graph-metadata/`
started clean. The GUI checkout `pipewireao-gui-public` used
`c5364cc8ad2b0041ae97e9f3aefd9812f5ee62af`. The RTC checkout `pipewireao-rtc`
used `22c2c62f8388b2cbf1e0dcc564f7ec918ac44227`. The two original checkouts
had 14 and 13 pre-existing status entries respectively.

## Graph expansion

The RTC publisher produced 3,742 bytes of JSON for Classic CPU WFS. Its
Julia controller has 11 stages, 10 links, 21 inputs and 9 outputs.
The private registry test `peer_settings_and_rtc_graph_follow_node_info`
used this document via `PIPEWIREAO_GUI_TEST_GRAPH_JSON`. It followed a
controller property update and resolved the graph on a second PipeWire
connection. Native egui input and TUI tests exercise expansion inside the
existing graph. A loopback Chromium fixture displayed the Classic stages,
the calibration to Shack-Hartmann link and the raw input, then collapsed
the node. Julia and FGN publication were tested with configuration fixtures.

## Settings across clients

The [editor tests](../crates/client/src/dm_control.rs) pass a submitted
description between two control models. They check mixed manual, modal and
Fourier contributions, the unselected actuator's signed zero, rejected
descriptions and absence of a return command. The Chromium `dm-deadline`
fixture finished a local drag, then delivered a second client's −10 nm OPD
offset before its description. The slider followed the peer and the outbound
command count stayed at two for the original drag. The test waits for final
readback because the previous command can already have an acknowledgement.
A change during an outstanding local edit still triggers conflict handling.

## Validation boundaries

The locked native workspace tests, registry and engineering fixtures passed.
The first live fixture run timed out waiting for the Julia observation nodes.
Rerunning the live portion of `scripts/test-native-coverage.sh` passed the
native lifecycle, RTC Status, two Chromium streams, session switching and
module unload without changing a timeout. Focused workspace tests ran again
after expanding the invalid settings cases. The final LLVM report covered
91,074 of 100,829 native lines (90.33%). Intersecting added Rust lines with
the LCOV line records, including tests, gave 748 of 823 (90.89%).
LLVM reported one function profile mismatch, also recorded in the
[chart analysis checks](chart-analysis-validation.md). WASM is outside
those totals. All three WASM checks and both browser Clippy checks passed.

The live Classic CPU session and the service on port 8081 kept their existing
processes. The peer edit was simulated in Chromium. The two-browser live
fixture tested independent connections and switching. No command was sent
to a live mirror and no hardware or timing qualification was performed.

## Inline controller flow, 18 December 2026

The clean GUI worktree `~/.codex/worktrees/inline-flow/pipewireao-gui-public`
on `codex/inline-flow` started at `c5721f59e700d2d5ed61013f4f855c098b107da2`.
The original checkout retained its 14 existing status entries.

The old text expansion failed the source-stage position check. The egui
input test now finds the source left of the sink, verifies the input and
output placement, and collapses via the header icon. Layout tests cover
branches, feedback, self-links, port filtering and reuse of measured layouts.
Both graph levels share ELK Layered, conservative spline routing, path
flattening and painting. The TUI continues to use the same validated
publication for its paged text view.

The native coverage script passed with three test threads after a bridge
test initially failed to rebind its local address. This includes the private
registry, engineering controls, RTC lifecycle, browser streams, switching
and module unload. LLVM reported 92,069 of 101,289 lines (90.90%).
The changed Rust lines in LCOV, including tests, covered 825 of 885
(93.22%). The workspace report warned of 64 function profile mismatches.
A separate llvm-cov report on the GUI test executable for the topology,
panel actions, panel routing and graph reader covered 3,427 of 3,606 lines
(95.04%) without a mismatch warning.

The CPU Classic launch configuration pairs `constraint-feedback` and
`controller-constraint-feedback` with `--feedback`. The dump matched 20 of
21 declared inputs and 8 of 9 outputs. Only the private pair was absent.
The resulting view has 39 connections across 11 stages, including 10
published internal links, one delayed return and 28 boundary connections.
Tests cover the full boundary check with port filtering enabled and keep
a real external feedback port distinct from the delayed return.

Chromium connected to Classic on port 8081 using a disposable profile with
image panels closed. The screenshot showed the z⁻¹ return inside the
controller with pixel calibration and Shack–Hartmann port names open.
Mouse expansion, independent keyboard collapse and the Help color key
passed. The LAN and loopback HTML and WASM matched release build
`6ed48dfd57790d1a`. Earlier headless attempts lost the bridge connection
and one click did not expand the second stage. The successful test
allowed the layout to settle before clicking the next stage. A separate
private bridge run with all panels in software-rendered Chromium logged
sample acknowledgement timeouts. The cause of the disconnects was not
established. The two-second timeout was unchanged.
The Classic controller stayed running on CPU with the correction loop
closed. No hardware or timing qualification was performed.

## RTC-declared feedback

The paired `codex/inline-flow` checkouts under `~/.codex/worktrees/inline-flow`
started this change at GUI `afbb379` and RTC `32f95faa`, both clean.
The existing RTC main checkout retained its 13 local changes.

The RTC session configuration tests passed on Julia 1.13.5 using the
installed dependency environment with the RTC package path redirected to
the checkout. The project requires Julia 1.13. The tests include 22 graph
publication assertions covering aliases, mixed Julia and FGN owners, digest,
private data exclusion and invalid bindings.

An offline call to `graph_publication` with Classic's installed CPU owner
arguments and graph file produced 3,696 bytes of version 2 JSON. The shared
Rust reader resolved 11 stages, 10 ordinary links, 20 external inputs,
8 external outputs and one z⁻¹ return from `vdm-feedback-to-controller`
to `closed-loop-correction`. This replaces the boundary inference above.
A standalone LLVM coverage run used the reader source with only its test
snapshot construction adapted for external access. It covered 312 of 325
lines including tests. This was focused coverage, not workspace coverage.

The GUI library passed 1,251 tests with two external fixture tests ignored.
The TUI passed 164 tests. The browser passed the locked wasm32 cargo check.
The flow test retained the delay under connected
port filtering with unrelated stage names. The installed session and browser
were left unchanged. Older readers reject version 2 and need updating with
the publisher to retain graph expansion.

## Inner stage Settings

The paired `codex/inline-flow` worktrees started clean at GUI `b34116b`
and RTC `81158b7f`. RTC `c7e77a07` passed 219 session configuration checks
on Julia 1.13.5, including 29 publication assertions for Julia and FGN.
The offline publisher used the installed Classic CPU graph and owner
arguments. All 11 stages had startup parameters. The parameter document
was 1,490 bytes alongside 3,696 bytes of topology. A read-only live dump
showed a closed correction loop while its configured initial value was
false. The inspector keeps startup values and observed values separate.

The GUI library passed 1,252 tests with two external fixture tests ignored.
The click test retains the selected PipeWire node across egui frames,
selects a stage without expanding it and checks disclosure and collapse.
The Settings test checks exact stage keys, startup values, readback updates,
a missing parameter digest and loss of session freshness. The browser
passed the locked wasm32 check. The running session and browser were
left unchanged. No interactive test of the new build on port 8081 was run.

The 57 instrumented graph tests passed. LLVM measured 94.30% line coverage
across the five graph reader, inspector and topology files.

## Shared stage settings and port labels

The stage precision branch started at f96d7c4 in the isolated
`/var/tmp/ao-precision-f96d7c4/pipewireao-gui-public` checkout. Main had 14
unrelated modified or untracked paths, including three TUI files.
The first change (fe1b434) reproduced widened Float text and verified that
switching sources preserves Float precision, real changes and Double values.
The subsequent change shares stage properties, startup differences,
configuration and diagnostics between the graphical and terminal clients.
The graphical test now checks that controller expansion reveals port names
and selecting a stage leaves them visible. This supersedes the earlier
per-stage expansion behavior.

The SDK-backed workspace coverage run passed 1,964 tests with 27 ignored.
Line coverage was 88.88% overall, 96.62% for filter_graph/settings.rs and
94.34% for graph_panel/topology/flow.rs. The initial bridge failures cleared
after setting the native SDK paths in the GUI guide. Formatting, workspace
Clippy, the shared WASM check and release builds of the browser and TUI
passed. These checks cover software behavior only.

## Stage controls and Classic stop investigation

The clean `codex/node-controls` worktree at
`/var/tmp/ao-node-controls-d57ba1c/pipewireao-gui-public` started at
`d57ba1c`. The main checkout had 14 unrelated status entries. A live
Classic CPU PropInfo read confirmed the key `closed-loop-correction:gain`.
The selection filter uses the exact stage component of each advertised
key and preserves the full key for writes. Selecting the parent restores
the complete set.

The 18 December user journal recorded the last Classic bridge sample
acknowledgement timeout before shutdown at 03:12:33 PST. At 11:13:25.753
the Events WebSocket hit its binary write deadline. At 11:13:47.861 the
RTC logged an expired mutation with unknown outcome and a source rejection
of −16 during cleanup. The simulator subsequently reported bootstrap
revocation. The TUI uses native RTC control. Browser sample credit is not
a prerequisite for Stop.

In deployed PipeWireAORTC (`waX94`), `media_session/machine.jl` bounds
Stop by the earlier of the caller deadline and five seconds. It holds
sources before graphs. Recovery requests another source hold.
`control/source_control.jl` rejects a new run-state request with EBUSY
when the mailbox is occupied. AdaptiveOpticsSimPipeWireHIL (`AIHYw`)
consumes requests between exchanges in `lockstep.jl`. The evidence
supports an outstanding source operation at recovery. The journal lacks
the token and timestamps to identify the delayed step or establish a
shared stall. For an isolated reproduction, record the effect ticket,
source token, mailbox receipt, frame boundary, apply and publication
times alongside the bridge route and sample deadline. No live Stop was
issued during this investigation.

Workspace coverage with the pinned 4.0.2 SDK reached 88.87% of lines.
All test suites passed with 27 ignored after rerunning with umask 077
and three test threads. The first run failed the temporary management
socket permission check. Formatting, Clippy, shared WASM and Trunk
release builds passed. Chromium on port 8081 with startup panels disabled
verified Controls switched from pixel-calibration to shack-hartmann
without showing the other stage. A larger headless run lost its graph
when the Events connection hit a binary delivery timeout while Classic
continued running. No sample acknowledgement timeout was logged then.
