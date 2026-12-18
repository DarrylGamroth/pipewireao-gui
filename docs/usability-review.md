# GUI and TUI operator usability review

Reviewed local main at `160fe36` with the GPI2 CUDA simulator on 7 December 2026 (Pacific time). This is an expert walkthrough with real inputs, source inspection and a browser fixture. Task timings and error rates from operators remain unmeasured.

## How the workstation feels

Keep the searchable Workspace, central display and panel-specific Settings. An operator can find the Pyramid detector by name in either interface, then use a pixel hover in egui or select a pupil in the terminal. The mirror map and adjacent scale make sign and relative size easy to see. Named layouts let an operator return to a familiar arrangement. The largest difficulties came when the interfaces obscured *which* panel or state was active, or taught a gesture that did something else.

The arrangement follows the desktop convention of navigation on the left and a subordinate inspector on the right. Terminal Tab and Shift+Tab for pane focus, arrows for selection, Enter for activation and slash for search form a recognizable keyboard workflow. These conventions also give a way to judge exceptions. A selected tree item needs visible focus, Escape should back out one level, and help should work when a user gets stuck. [GNOME utility panes](https://developer.gnome.org/hig/patterns/containers/utility-panes.html) · [W3C tree interaction](https://www.w3.org/WAI/ARIA/apg/patterns/treeview/) · [W3C modal interaction](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/)

## Findings and acceptance checks

This table records the original findings against `160fe36`. Implementation and verification are recorded below. P1 blocks a class of users from operating the application. P2 impedes a normal task or obscures live state. Observations were reproduced in software. Operator task timings remain unmeasured.

| Priority and ID | Where the operator gets stuck | Change and how to verify it |
| --- | --- | --- |
| P1 · UX-01 | **Browser accessibility.** Chromium’s accessibility tree for the connected workstation exposed a canvas, an unnamed text box and generic containers. It had no named Connect button, Workspace tree, panel tabs or Help controls. The visible vector buttons already carry egui widget labels. | Expose the operator controls, names, states and focus to browser assistive technology. Start with Connect → Session → Workspace → Help. Verify that path with the browser accessibility tree and a screen reader. An egui widget test alone misses this boundary. [Browser shell](../browser/index.html) · [Named egui buttons](../crates/client/src/panel_actions.rs) · [W3C name, role and value](https://www.w3.org/WAI/WCAG22/Understanding/name-role-value.html) |
| P2 · UX-02 | **Scientific units change across clients.** The live GPI2 woofer’s egui card showed values such as `7.925e-7` under `m OPD`. The TUI shows the woofer in µm OPD. The egui tip/tilt chart also used seven-place metre ticks. Comparing the two clients requires a mental conversion. | Share one display-unit conversion across the mirror, chart, hover, scale and range editors. A native value of 0.0000008 m OPD should read 0.8 µm OPD in both. Verify the squared conversion and unit if RMS² is displayed. Round-trip edits in the owner’s native unit. [egui mirror](../crates/client/src/view_panel/deformable_mirror/surface_panel.rs) · [egui chart](../crates/client/src/view_panel/time_series/plot.rs) · [Terminal conversion](../crates/tui/src/view.rs) |
| P2 · UX-03 | **A compact TUI can obscure the controlled loop and session.** At 40×14 the attached Session box had zero visible entries and the loop row read `CorrectClosed`. At 120×32, opening Settings beside multiple tiles produced `CorrectioClosed`. | Reserve a visible row for the selected session and a separator before the loop state. At smaller tile widths, put actions on a second row. Test narrow *tiles* inside ordinary terminals as well as 40×14 windows. [Session layout](../crates/tui/src/view.rs) |
| P2 · UX-04 | **An active GUI chart can lose its title.** After selecting the tip/tilt chart and shrinking the browser from 1440×900 to 900×650, its tile showed an inactive PipeWire graph tab and the plot. Reselecting the chart from Workspace at 800×650 still left its title offscreen. Settings identified the chart in a different part of the window. | Scroll the active tab into view on selection and resize, or retain its title beside the overflow menu. Verify that selecting Help and Settings has a visible, unambiguous target with both shelves open and closed. [Tile selection and tab bar](../crates/client/src/workspace/tiles.rs) |
| P2 · UX-05 | **Help can send operators to the wrong place.** Pyramid detector Help promises an Image menu on right-click. On a live pixel, this opened full panel Settings. Transaction and Event log Help both refer to the Settings shelf, which says “This panel has no settings.” Transaction guidance for staging a scalar or an artifact already exists in the code. | Route help from the same panel, capability and input state as the action. Verify the instructions by performing each gesture, including the compact overflow route. Wire the existing Transaction instructions into its Help. [Image gestures](../crates/client/src/array_display.rs) · [Help routing](../crates/client/src/workspace/panel_routing.rs) · [Existing Transaction instructions](../crates/client/src/view_panel/rtc_graph_controls.rs) |
| P2 · UX-06 | **F1 and Escape are least dependable inside Arrange.** TUI F1 opened contextual shortcuts and preserved an active search, but Workspace → Arrange → F1 did nothing. At 54×16 the inline instructions clipped. In the browser, Escape with no panel picked left Arrange open. Escape did dismiss the Connection dialog. | Open help for the current mode with F1. Offer the same route in a visible GUI Help menu, including when the browser reserves F1. Use Escape to cancel a pick first and close the dialog when no pick remains. Verify the draft, prior focus and typed text survive a round trip through Help. [TUI dispatch](../crates/tui/src/app.rs) · [GUI Arrange](../crates/client/src/workspace/arrange_ui.rs) · [GNOME keyboard conventions](https://developer.gnome.org/hig/reference/keyboard.html) |
| P2 · UX-07 | **Some meaningful text looks disabled.** In a default dark-theme capture, the brightest glyph pixels in the Actuators label and Session’s Connected status were RGB 95 on RGB 27, about 2.7∶1. The adjoining RMS value reached about 5.1∶1. | Give live field names and connection status a stronger text colour. Check actual theme colours and sample normal, selected and disabled states in both themes. The screenshot ratios describe the rendered example. WCAG’s normal-sized text benchmark is 4.5∶1. [Readout labels](../crates/client/src/view_panel/layout.rs) · [Contrast guidance](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html) |
| P2 · UX-08 | **A lost browser connection looks like several system failures.** During this review the browser reported “bridge WebSocket closed” and logged RTC and PipeWire disconnects. The simulator and bridge services continued running. The bridge journal recorded delivery and acknowledgement timeouts around the disconnect. Reconnect returned live pupil values. A separate 30-second check stayed connected and observed 86 distinct detector sequences. The trigger for the intermittent loss remains unknown. | Give the operator one headline, for example “Lost connection to the bridge”, with Reconnect. Keep individual channel transitions, a supplied close reason and timestamps in Details or Event log. Say the RTC state is unknown when it can no longer be observed. Exercise this with a dropped browser connection while the RTC continues to run. [Browser close handling](../crates/client/src/browser_adapter/socket.rs) · [Connection dialog](../browser/src/session_ui.rs) |

## Redundancy and first use

- **Give a fresh GUI one obvious next step.** Both fresh GUI profiles opened on an empty PipeWire graph. The tab, graph content and Settings title all repeated “PipeWire graph”, while the body said to select a running session. The TUI opened on Session. Put a direct **Connect…** action in the empty state or select Session for a new profile. Preserve the operator’s saved layout and PipeWire-only inspection workflow. [Default panels](../crates/client/src/workspace/mod.rs) · [Graph empty state](../crates/client/src/graph_panel.rs)
- **Recover tab width before shrinking titles.** The active tab’s × and the adjacent eye both hide the same panel. Keep × on tabs and the eye in Workspace, where it also reveals hidden panels. Move the duplicate toolbar action into overflow. In the TUI, remove the second Arrange hint from the adjacent Workspace search line. Keep keyboard equivalents accessible through F1. [GUI hide action](../crates/client/src/workspace/tiles.rs) · [TUI Workspace](../crates/tui/src/workspace.rs)
- **Show less by default in the mirror summary.** Make RMS² an opt-in measurement. Give RMS, minimum and maximum enough room to retain their units and sign. Collapse an empty Settings shelf for Event log and Transaction, remembering the operator’s preference for the next panel with settings. Distinguish the global Settings menu from the panel inspector, for example with **Preferences** for appearance, rate and tooltips. [Mirror measurements](../crates/client/src/view_panel/deformable_mirror.rs) · [Panel capabilities](../crates/client/src/workspace/panel_routing.rs) · [Global menu](../crates/client/src/workstation_menu.rs)
- **Keep the distinctions that affect a decision.** RTC acquisition, correction-loop state and PipeWire connectivity can change independently. Observed and Proposed values belong side by side. An acknowledgement and an observed result answer different questions. Keep timestamps and request identities available in history. Reduce repeated headings and empty instructions before removing these distinctions. [Session and loop presentation](../crates/client/src/view_panel/rtc.rs)

## Help coverage in the original walkthrough

| Feature | Result |
| --- | --- |
| egui panel `?`, compact `… → Help`, native maximized and detached Help | Opened with pointer input. The compact submenu displayed the active chart’s help even when its tab title was offscreen. Native Session help also opened docked, maximized and detached. |
| Session, Transaction, Event log, Graph, file inspection | Opened in egui. Session explains that detaching leaves the RTC running, but also lists lifecycle commands when unavailable. Graph describes nodes and links without explaining selection or inspection. Event log omits its visible Export command. Transaction omits the staging sequence. File inspection explains axis and slice numbering. |
| Images, mirrors, charts | Live detector hover returned pixel coordinates and intensity. Mirror Help included role, health and clipping keys. X–Y Help displayed the time-series recipe. Source confirms X–Y hover needs a nearby point and a fixed range disables pan and zoom. Time-series, X–Y and fixed-range help need distinct instructions. [Chart Help](../crates/client/src/view_panel/help.rs) · [Plot interaction](../crates/client/src/view_panel/time_series/plot.rs) |
| Tooltips and source descriptions | The browser’s panel Help icon showed a hover label. In an isolated browser fixture the advertised property description appeared with source-control help enabled and stayed hidden with it disabled. Keep essential operating instructions available without a pointer. [GNOME tooltip guidance](https://developer.gnome.org/hig/patterns/feedback/tooltips.html) |
| Terminal shortcuts, recovery and export | On Session, F1 showed the available commands and blocked underlying shortcuts. Workspace search, focus traversal, request history and export-path cancellation worked. Settings search claims Enter will “Apply” a value when it accepts a filter. Source inspection also found text-erasure hints on choice controls. At 54 columns Help hid its own Home/End hint although both keys worked. [Shortcut rendering](../crates/tui/src/view.rs) · [Editor dispatch](../crates/tui/src/settings.rs) |
| General help and written reference | Both native executables printed usage with `--help`. The GUI menus provide File, Settings and Connection with no global Help entry. The guide promises terminal F1 everywhere, describes terminal mirror readouts in native units, and calls the transaction tab “RTC controls” in one place. Update the guide alongside the behavior and add directions to the GUI’s panel Help. [Operator guide](gui-guide.md) · [GUI menu](../crates/client/src/workstation_menu.rs) |

## Review priorities

1. **Make guidance trustworthy.** Fix the false gesture and destination hints, Arrange F1/Escape and Settings search copy. Test each instruction against an actual keystroke or pointer action.
2. **Keep state and values legible.** Address compact Session rows, active tab visibility, status contrast and the shared OPD display unit. Improve the disconnected empty state and preserve the bridge failure detail on reconnect.
3. **Address browser accessibility as a distinct engineering task.** It is the largest access barrier. Start a representative Connect → Session → Help prototype and validate it with assistive technology before rolling the approach out to every scientific panel.

A short follow-up with operators would test how much these changes help. Ask a first-time user to connect, identify the loop state, find peak mirror demand and save a two-panel layout. Ask a returning user to restore that layout and diagnose a disconnected browser. Record the first wrong turn, where help was needed, and whether each person could identify which operations would change the RTC.

## Original verification scope

Used real pointer and keyboard input in Chromium at 1440×900, 900×650 and 800×650 and in the native desktop on an isolated 800×600 display. Exercised the GPI2 TUI at 120×32, 54×16 and 40×14 with isolated client state. A separate loopback browser fixture passed both tooltip-preference checks and keyboard placement, named save, reload and restore. The native desktop walkthrough used a disconnected profile. Live measurements came from the browser and TUI. The review issued no RTC or engineering writes. The original walkthrough did not exercise a screen reader or physical hardware.


## Implementation and verification

| Finding | Disposition and evidence |
| --- | --- |
| UX-01 · browser accessibility | The browser exposes egui's controls through the platform accessibility tree. Keyboard and Linux AT-SPI checks exercise Connection, RTC session selection, Workspace, the selected dock tab and Panel help. Orca announced the connection dialog, Connect button, selected session and Panel help. Browser regression tests cover focus, modal isolation, text editing and stale keyboard input. |
| UX-02 · scientific units | Mirror readouts, colour bars, plot axes and range editors share the metric conversion. A display range of 0.8 µm OPD corresponds to 0.0000008 m OPD. Tests cover both signs, mixed-prefix axes, RMS², fixed limits and converting edits back to native units. Live GPI2 TUI checks covered both mirrors and the tip/tilt plot. A separate browser bridge showed the woofer and tweeter in µm OPD with both CUDA and CPU simulation. |
| UX-03 · compact Session | The TUI reserves space for the selected session and loop state. Tests cover tile widths as well as narrow terminals. A 40×14 GPI2 terminal showed the verified session and correction-loop state together. |
| UX-04 · active tab | Revealing a panel or resizing the tab strip scrolls its active title into view. A rendered GUI regression checks the title through selection and resizing. The close button remains on the tab. The duplicate hide command moved to the overflow menu. |
| UX-05 · contextual help | Help follows the selected panel and its available interactions. The chart describes its current axes and range mode, the image points to Settings, and the transaction describes staging and submission. Event log help includes export. |
| UX-06 · keyboard help and recovery | The GUI has a Help menu. Arrange supports F1 and Escape in both clients. Tests exercise opening help, dismissing it and returning to the draft. The Chromium Arrange test picks and places panels using both a pointer and a keyboard, then saves and restores the named layout. The TUI distinguishes searching, choosing and editing in its key hints. |
| UX-07 · readout contrast | Live field names and connection status use normal theme text. A render test checks the colours and minimum 4.5∶1 contrast in the default light and dark themes. RMS² is optional in the mirror summary. |
| UX-08 · browser connection loss | The browser identifies the lost bridge connection, marks RTC state unknown and offers Reconnect. The browser fixture exercises dropped connections, explicit reattachment and requests with unresolved outcomes. |

A new general workspace starts on Session when no authored display has initial focus. Saved layouts retain their selected panel. Transaction and Event log reclaim the empty Settings shelf and preserve the operator's preference for the next panel. The GUI labels application-wide settings **Preferences**. Human task timings and screen-reader coverage of every instrument-specific control remain open evaluation questions.

The initial native coverage run reached **90.62% line coverage** (78,632 of 86,770 lines) with the workspace tests, private-core lifecycle checks and browser streams. Native and WASM Clippy passed. The Chromium checks covered screen-reader semantics, pointer and keyboard layout placement, named save/restore, reconnect and transaction receipts. The live CPU browser and TUI observed a 242×240 detector, four pupil fluxes, 97 woofer commands, 2,304 tweeter commands and two tip/tilt coefficients.

### Follow-up regression checks

Chromium exercised the browser client against an isolated bridge fixture. Clicking the canvas committed an edited display period. Escape followed by Tab restored the accepted value. Tab and Shift+Tab kept focus inside the Connection dialog. Clearing a retained token removed the authorization header from the next connection.

The reconnect fixture exercised both a short interruption and a bridge restart that retired the selected attachment. After the restart the picker waited for a fresh selection. In the previous build a late configuration reply opened a new observer after Cancel. The same test now verifies that both temporary attachments are released and the current RTC stays attached. Separate transaction tests checked acknowledged, rejected and unknown outcomes across a disconnect.

Accepting the displayed mirror limit preserved the original native value in both editors. The GUI test used 0.01049 µm OPD and the TUI test used 1.234567 µm OPD. Plot tests checked custom and automatic X–Y ranges, hidden series, published units and the viewport after changing units on equal-scale axes.

The follow-up native coverage run passed at **90.63%** (78,700 of 86,837 lines). It exercised all 105 changed native lines counted by LCOV. Native and WASM Clippy passed. Browser checks used synthetic RTC endpoints and a private PipeWire core for the live module tests.

### X–Y chart range after changing source

In the regression fixture, turning off Autoscale after a source switch applied
the original source’s X and Y limits of ±1,000 and ±2,000. The same operation
now gives ±0.012 and ±0.017 from the visible samples of the selected source.
Older samples outside the time window do not affect the result.

Save-and-restore tests cover a range locked before the first sample, limits
entered by hand, and older layouts that inherited configured limits. Channel
tests verify that limits follow named signals when their published order
changes and that selecting a different axis pair clears the previous limits.

On the usability review branch at `69ef165` with the working changes, all
63 shared chart tests and 11 TUI measurement tests passed. The native
workspace coverage run passed at **90.66%** (78,762 of 86,875 lines),
including 66 of the 69 instrumented lines changed by this chart fix.
Workspace Clippy, the shared WASM check and the browser release build passed.

### GPI2 observing follow-up

Chromium exercised the Arrange picker at 3840 × 2160 with eleven panels. A drag
swapped the first and last slots. Cancel at 470 × 720 preserved the saved layout.
Applying the four-column template produced three rows of docked panels. The
keyboard walkthrough also opened Panel help through the browser accessibility tree.

Detector and chart tests checked that each pupil keeps its colour when the
operator changes the channel order. With seven-digit flux readings, the detector
reserved enough height for all four percentage rows at widths of 118, 248 and
480 points, including with fonts enlarged by 40%. Mirror feedback
tests distinguished an idle count of zero from missing feedback, and counted
clipped actuators independently of fading map markers. The optional tip/tilt
history uses the same two published OPD coefficients as the X–Y plot.

The native suite, including the private PipeWire fixtures, passed with **90.76%
line coverage** (79,381 of 87,464 lines). LCOV recorded hits on 510 of the 526
changed executable lines. Native and WASM Clippy passed, as did the browser
release build. The Chromium runs used isolated fixture data.

### RTC session, simulator progress and TUI pages

The `codex/session-parity` worktree started clean at `9c9d093` after the
display changes merged into main. The separate satellite-spot edits in
the main checkout stayed outside this test.

The [operator guide](gui-guide.md#terminal-client) describes Connection,
Request history and page selection. On Classic CPU, F4 opened session
selection. With Session and Simulator visible, F5 split the display into
two pages. Moving back to Session released the simulator observation.
The terminal showed 7.6 frames/s with the RMS chart closed and a configured
model rate of 500 Hz.

In Chromium, two readings twelve seconds apart showed 6.7 and 5.2 frames/s
while the last acknowledged sequence stayed at 179666. This exercised the
live frame estimate past the ten-second expiry of a single reply. The
browser used a temporary observation-only bridge on loopback. RTC control
remained disconnected. The existing service on port 8081 stayed up.
These readings verify presentation under load and do not measure qualified
real-time performance.

The native coverage script with private PipeWire fixtures passed at **92.16%**
(90,451 of 98,141 executable lines). LCOV recorded hits on 370 of 388 changed
lines (95.36%). Native and WASM Clippy, browser dependency checks, the release
browser review build and the Chromium keyboard and accessibility checks
passed. The docking test now compares the unordered set of hidden tile IDs
independently of serialization order and still checks ordered children and
geometry.
