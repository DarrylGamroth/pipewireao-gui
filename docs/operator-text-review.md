# Operator text review

Reviewed the desktop GUI, browser and TUI on 2026-12-17 from `main` at
`e741d87025071163c87ce34f75f47b2e981496da`. The clean review worktree
`display-labels/pipewireao-gui-public` on `codex/display-labels` isolates
the changes from pending satellite-spot work on `main`.

## Scope

I screened Rust string literals for inconsistent case and spelling, then
traced the paths that construct labels from properties, settings and RTC
state. I checked digest fields in 11 instrument GUI YAML files covering
Classic, Copper, CAL2, GPI2 and SPIDERS and 96 generated copies. This was
a source review with targeted rendering tests. It did not include a visual
walkthrough of each instrument or every possible publisher-supplied string.

## Findings

All four findings concern presentation. Each was confirmed in source and
addressed on the review branch. The [language guide](language.md) records
the conventions for future panels.

| ID | Finding | Resolution and evidence |
| --- | --- | --- |
| TXT-01 | Simulator configuration named the algorithm in the key, while calibration included it in the value. The GUI settings grid and simulator summary formatted rows separately. | Both paths use the [property formatter](../crates/client/src/property_display.rs). [Settings tests](../crates/client/src/view_panel/node_properties/tests.rs) compare complete values and check that the source stays unchanged. [Terminal tests](../crates/tui/src/settings.rs) check wrapping at 32 columns. |
| TXT-02 | The PipeWire inspector could display the same digest differently from the simulator. | [Graph properties](../crates/client/src/graph_panel.rs) retain exact keys and support searching for the displayed digest. |
| TXT-03 | The RTC status bar used uppercase state names, and session activity had separate wording for outcomes already in request history. | [Session activity](../crates/client/src/view_panel/rtc/observations.rs) uses sentence case and the [shared outcome labels](../crates/client/src/rtc/request_history.rs). Rejection, failure after acceptance and uncertainty remain distinct. |
| TXT-04 | Mirror axis labels, property states, read-only booleans and help headings mixed capitalization or terminology. | [Mirror readouts](../crates/tui/src/mirror_view.rs) preserve custom axes. [Property rows](../crates/client/src/property_editor.rs) use sentence case and Yes or No. The simulator shows CPU and CUDA in uppercase. |

Publisher-defined names such as `grid_gaussian`, raw PipeWire keys, schema
strings containing `;sha256=`, Git object IDs and editable protocol literals
retain their original spelling. A named calibration can be a valid identity
without being a digest.

## Session and simulator follow-up

The [terminal session panel](../crates/tui/src/view.rs) includes discovery.
Desktop and browser put discovery in **Connection…**. The GUI session panel
includes history and diagnostics, and the terminal has a separate history
view. RTC attachment and PipeWire observation are independent.

The [simulator summary](../crates/client/src/view_panel/node_properties/simulator.rs)
estimates progress from changes in sequence and local receipt time. It needs
two successful running replies with distinct tokens for the same source and
generation, 0.1 to 10 seconds apart. After ten seconds without a fresh reply
the estimate expires. An absent sample clears the previous observation.

The [browser adapter](../crates/client/src/browser_adapter/socket.rs)
can publish a registry revision before the corresponding Props reply.
During that interval the old Props no longer match the revision. An isolated
replay of the existing Rust estimator with three samples increasing by 20
frames every two seconds produced 10 frames/s. Inserting a missing sample
before each reply produced no estimate. This demonstrates a possible loss
of history. Confirming it for a live session requires a trace of registry
and Props revisions, acknowledgement tokens and receipt times.

The wording changes leave this behavior unchanged. A follow-up should reserve
both rows and distinguish a pending same-source read from source removal,
a new generation, a pause or a failed request. Test these cases with split
registry and Props delivery before changing the expiration rules.

## Verification

Formatting, workspace Clippy, WASM checks, browser Clippy and the browser
dependency check passed. The Chromium accessibility and keyboard review
passed with mocked endpoints. The native coverage script passed with
private PipeWire fixtures, including session switching and module unload.
Line coverage was **92.16%** overall and **91.08%** on changed instrumented
Rust lines (194 of 213 against `e741d87`). The baseline also emitted five
`smithay-client-toolkit` warnings. The private fixtures logged D-Bus and
buffer or port negotiation warnings. All lifecycle assertions passed.
These checks cover software behavior with test sources.

## Panel status follow-up, 2026-12-18

Reviewed the GUI, browser and TUI from `c092b4c` on
`codex/disconnected-workspace` in `disconnected-workspace/pipewireao-gui-public`.
The worktree already contained browser session, resource and accessibility
changes and TUI workspace, application and launcher changes.

The browser chart fixture retained two samples and the Observed measurements
heading after manual disconnect. Routing that event through the observation
reducer cleared the trace and produced one centered Disconnected message.
The native test also clears inactive chart copies. Missing sources no longer
produce duplicate Settings warnings. Stale data retains its warning colour.
See [panel states](language.md#panel-states-and-formatting).

Chromium passed the chart analysis, DM drag and deadline, accessibility and
keyboard checks. The simulated RTC received the first and final drag values
in order after acknowledgement and readback. The live browser connected to
Classic on CPU. Bridge timeouts seen during development remain unexplained.

Formatting, Clippy, WASM and browser dependency checks passed. The workspace
passed with three test threads after an initial failure in the missing
connection test. Native coverage including isolated registry and engineering
tests was 86,551 of 95,146 lines (90.97%) and 123 of 125 changed instrumented
lines (98.4%) in the edited client and TUI files. This run excluded the live
module fixture. Five existing smithay-client-toolkit warnings remain.
