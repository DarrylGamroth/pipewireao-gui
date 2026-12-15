# Linked display views and Shack–Hartmann selection

## Scope

The `codex/wfs-panels` worktree at
`~/.codex/worktrees/wfs-panels/pipewireao-gui-public` started clean at
`8d26caa71328e00a9add457a0021eb24041a70ec`. The original GUI checkout
was clean. This change uses the instrument's existing detector, slopes,
flux and validity bindings. It requires no RTC or operator-view schema change.

## REVOLT Classic fixture checks

The installed Classic definition (SHA-256 `af28baf603007e1898746182b8b0a72f00d4e8ce76b2929fea78ede8a1dd3037`)
and operator views (SHA-256 `77f8d9706bdee4f0964c663a65ce4f1d033e764f3f6ece8af8381d3eeaa2f1ee`)
describe a 352 × 352 detector with 188 subapertures of 22 × 22 pixels.
Both checks used generated, sequence-matched frames with known slopes
and a distinct flux for each subaperture. The installed launcher pins
Julia 1.13.4, which was absent. These are client tests with Classic
geometry and bindings. They do not validate live simulator or hardware data.

- The TUI check loaded the complete installed operator views and resolved
  the instrument. Three 90 × 53 panels shared four source requests. Down
  in Slopes selected 2 / 188. All three readouts showed origin `(154, 0)`,
  slopes `0.25000` and `-0.50000`, flux `2001.000` and validity `Yes`.
  All 188 arrows rendered. Clicking Detector selected 1 / 188 in Flux.
- A release review build in headless Chromium used the Classic SHWFS
  view with resolved geometry and the browser fixture's isolated transport.
  The fixture supplied the four sources and the declared summary. Clicks
  in Detector, Flux and Slopes moved the selection from 1 to 4. Returning
  to Detector retained 4 / 188, `(198, 0)` and `2003.000`.
- Workspace regression tests cover synchronized selection, missing groups,
  invalid samples, panel visibility, releasing detector pixels while the
  maps remain open and compact terminal rendering.

## Live Classic CPU check

Tested `82a7755` in a separate Classic installation with Julia 1.13.5,
PipeWireAORTC 0.7.42 and the 4.0.12 native SDK. The original installation
was unchanged. Both input hashes above matched. The simulator reported
`backend=cpu` and a 352 × 352 frame. Its configuration specified a 500 Hz
simulation rate paced at 10 Hz. The RTC reported Running with 20 owned
links and zero discarded buffers at the status check.

- In a 315 × 65 terminal, opened Detector, Flux and Slopes together. Used
  Down and Right to advance from subaperture 1 through 4 across panels,
  then Table, Home and Map to return to 1. Compared the index, origin,
  X and Y slopes, flux and validity in all three panels at each step.
  The readouts agreed as the measurements changed.
- In Chromium, clicked the next subaperture in each panel in turn.
  The three selection outlines moved together and the same six fields
  agreed on successive live samples. At 4 / 188 all three showed
  `(198, 0)`. In a second layout with Detector hidden, both maps still
  updated and shared selection. Only flux, slopes and validity streamed.
- The production browser passed the outline and detector update check
  at 1550 × 800. With headless software rendering at 2400 × 1120, a
  full-window capture coincided with sample acknowledgement timeouts
  and a temporary loss of detector pixels. Repeating the three clicks
  at that size without capture kept all five active streams advancing.
  These checks establish simulator behaviour only.

## Configurable views

The follow-up on the same branch replaces the separate sensor panel IDs
with numbered instances of the configured view. The original ID stays
valid. The clients keep selection and observation identity with the source
and store display choices with the instance. The same mechanism supports
mirror products and charts, plus images and video in the GUI. Shape control
continues to have a single editor.

Repeated the Classic CPU checks against the same session and bindings.

- In Chromium, used **Add view** twice and clicked subapertures across
  Detector, Flux and Slopes. The six readout fields agreed and changed
  with the live samples. Changed Slopes to a second Detector. Disconnect
  and Connect restored all three views and resumed the five streams.
- Adding a second focal-plane image or RMS chart left one source stream
  active in each test. Two Demanded maps used the same three mirror streams.
- The release build on loopback passed the 1550 × 800 check through
  subaperture 4. During a concurrent build a capture again coincided with
  a timeout. A separate run with 1.45 s between clicks passed. These
  checks cover selection and recovery. Rendering latency remains unmeasured.
- In the TUI, created views from Settings and with `+`. Verified the same
  three live sensor readouts and Table selection. Added two Demanded maps
  and two RMS plots. With the originals hidden, both maps followed actuator
  3 of 277 and both histories advanced. Restarting restored the seven views,
  independent display settings and fresh histories. The final RTC status
  was Running with 20 owned links and zero discarded buffers.

The focused run passed 188 tests with
`cargo test --locked -p pipewireao-gui -p pipewireao-tui -p pipewireao-gui-desktop -- wfs shack_hartmann workspace chart_copies duplicate_mirror ordinary_camera add_view`.
The new chart test checks per-view background collection and releasing
the last reference. The keyboard test changes the display in both directions
and restores it from the saved settings.

## Verification

Formatting passed with `cargo fmt --all -- --check` and
`cargo fmt-project -- --check`. `cargo clippy --workspace --all-targets
--locked -- -D warnings` and `cargo check-wasm --locked` passed. The
vendored Smithay client toolkit emitted five warnings.

`scripts/test-native-coverage.sh` passed the workspace, private registry,
engineering, module lifecycle, RTC and browser stream checks. Native line
coverage was 83,391 / 90,884 (91.76%, gate 90.01%). The report covered
1,453 / 1,595 instrumented added or changed Rust lines (91.10%) against
`8d26caa`. Region coverage was 90.12% and function coverage was 90.52%.
LLVM reported one profile hash mismatch. On the earlier run,
`llvm-cov report --dump` identified `pipewire__module_init` in the unchanged
bridge module. The private core logged busy ports at teardown. Both module
load/unload cycles and the final unload check passed.

## Image range and SHWFS flux follow-up, 2026-12-14

Reviewed clean branch `codex/ndarray-range-20261214` at `e4a71da` against
`main` at `e662550` in the `ndarray-range-20261214/pipewireao-gui-public`
worktree. Follow-up changes cover Workspace view management and Session
controls. A test RTC reproduced an unclickable loop button when another tile
had focus. The same test passed after separating mouse registration from
keyboard focus. The Classic CPU session also reported Fault with no owned
links. Failed graph reads obscured the fault in the TUI. Pausing automatic
graph reads during Fault preserved the owner's status in the live TUI.
The expiry log did not identify the originating command.

Formatting, native Clippy, WASM checks, browser accessibility checks and
`scripts/test-native-coverage.sh` passed. Native line coverage was
85,217 / 92,651 (91.98%) and 840 / 896 instrumented changed Rust lines
(93.75%) against `e662550`. LLVM reported one profile mismatch.
The vendored Smithay toolkit still emitted five warnings. Loop writes were
tested against a test owner. No real loop transition was needed.

## Workspace controls and saving, 2026-12-15

Started in the clean `pipewireao-gui-public` main checkout at `fb8837a`.
Native egui and terminal tests covered adding, hiding and deleting a copy,
keeping the configured panel, and saving display settings. Explicit Shift
events for Add and Save failed before the TUI keyboard change and passed
afterwards. Chromium verified accessibility, 4K Arrange, and both graph-only
and configured reconnects. Three additional fresh browser profiles confirmed
the storage error, retry, reload and removal of a hidden copy.

Formatting, Clippy, WASM checks and `scripts/test-native-coverage.sh` passed.
A reused target contained an older TUI test executable and counted more
instrumented lines than the source files contained. After rebuilding the
workspace packages, final native line coverage was 85,478 / 92,931 (91.98%)
and 408 / 427 instrumented changed Rust lines (95.55%). The existing Smithay
warnings, one LLVM profile mismatch and private PipeWire teardown warnings
remained. The isolated module and browser stream checks passed. These checks
did not operate the live Classic loop.

## SHWFS meter and hover checks, 2026-12-15

Tested the main checkout at `fb8837a5` with the existing Workspace and Save
edits preserved. The Flux hover test initially failed to find the pointed
subaperture. It now reports its measurements without moving the selection
or requiring detector pixels. Tests also covered relative flux, source loss,
meter timing and scale, and the slope equations. Chromium with fixture data
confirmed the vertical labels ⟨F⟩, x, y and ‖s‖, the equation at the pointer
and horizontal meters inside compact readouts. The RTC supplies the summary
values. Only the graphical level has attack and fade in the SHWFS display.

Formatting, Clippy, WASM and dependency checks passed. The workspace and
private PipeWire checks in `scripts/test-native-coverage.sh` passed with
core `6bb95ba` and FITS `e1bceb0`. Native line coverage was 86,017 / 93,474
(92.02%), including 697 / 712 (97.89%) instrumented Rust lines changed in
this pass. Smithay warnings, one LLVM profile mismatch and private PipeWire
teardown warnings remained. The checks used isolated fixtures and left
the live Classic session and browser unchanged.

## Adaptive RMS labels, 2026-12-15

Tested on `main` at `fb8837a5` with the preceding uncommitted changes.
The initial ‖s‖ label with an rms subscript exceeded its 34.5 point slot.
Five native desktop tests also reported a missing double bar in the
proportional font. The shared renderer now uses the bundled monospace
symbols with a smaller, lowered rms suffix. Tests check each label’s painted
bounds and baseline in both orientations. All 134 desktop tests passed.

Chromium with synthetic data at 2100 × 544, 2100 × 659 and 2100 × 800
showed upright labels, rotated labels and horizontal bars respectively.
Both vertical layouts retained the RMS equation on hover. The 3840 × 2160
check retained the numeric readouts. Formatting, Clippy, WASM and dependency
checks passed. The native coverage script passed with private PipeWire
lifecycle and stream checks, 86,085 / 93,545 instrumented lines (92.03%)
and 160 / 161 changed Rust lines (99.38%). The Smithay, LLVM profile and
private teardown warnings described above remained. No live deployment.

## Shared detector and DM meters, 2026-12-15

Tested the working tree on `main` at `fb8837a5` in `pipewireao-gui-public`,
preserving the existing Workspace, graphical readout and browser edits.
Both clients use the same signed interval, colours and display envelope.
Tests cover matching and losing the SHWFS summary, releasing its observation,
signed endpoints on the same side of zero, crossing zero, saturation, and
the terminal's narrow and wide placements.

With separate extrema bars the 1500 × 900 DM fixture moved the numeric
readouts below the map. Combining them restored the side layout. The
resize test checks the numeric Minimum label and the shared Range track
at 1500 × 900 and 1800 × 900. Chromium showed the paired horizontal and
vertical bars on the production browser at 2340 × 1220 and 3320 × 850.
The TUI showed a shared horizontal range at 73 columns and a vertical
one at 210. Live Classic CPU observations covered 188 subapertures and
277 actuators. Both 8081 endpoints retained observation-only access.
No control operations or hardware tests were performed on that session.

The shared palette test checks 17 positions on each side of zero against
RMS. Live RGB terminal output and Chromium confirmed the mirrored colours.
Formatting, workspace Clippy, WASM and browser checks passed. The native
coverage script passed its 90.01% line gate at 91.55%, including private
PipeWire lifecycle and stream checks. Its report also counted a separate
pre-change resize-test binary. Moving that unused binary out of the report
directory and repeating the report on the same profiles gave 86,503 /
93,986 lines (92.04%) and 505 / 530 changed lines (95.28%). The existing
Smithay warnings, one LLVM profile mismatch and private PipeWire teardown
warnings remained.

## Detector and mirror limits, 2026-12-15

Tested the working tree on `main` at `fb8837a5` in `pipewireao-gui-public`
with the existing Workspace and meter edits in place. The egui regression
initially rendered a single varying extrema line and used the map scale.
The TUI regression also exposed a missing limit for inline feedback.
All 19 focused tests passed after the fixes. Tests include a changed ADC
declaration on restore, zoomed full-frame saturation, warning clearance,
and fixed-width hover rows across sign and exponent changes.

On the Classic CPU simulator, both clients showed a saturation count with
the deliberately low 8-bit display preset. Both cleared it at the
configured 12-bit ADC range of 0–4095 ADU. In Chromium, the DM hover
held at ±0.8 µm OPD as the automatic map limit moved from 0.392 to
0.608 µm OPD. The simulator and both observation-only browser endpoints
retained their process IDs. These checks involved no RTC control writes
or hardware measurements.

`cargo fmt-project -- --check`, native workspace Clippy, WASM checks,
browser lint and dependency checks passed. `scripts/test-native-coverage.sh`
passed the native workspace and private PipeWire checks with 92.05% line
coverage (86,709 of 94,196), including 217 of 228 instrumented lines
changed in this pass (95.18%). The Smithay warnings, one LLVM profile
mismatch and private PipeWire port teardown warnings persisted.

## Source detector limits and compact mirror meters, 2026-12-15

Tested `codex/detector-range` in the GUI and AdaptiveOpticsSimPipeWireHIL
worktrees under `detector-range-20261215`. The GUI starts at `fb8837a5`
with the existing local Workspace, colour scale and meter edits copied
into the index (tree `93c9be33`). The producer starts at `de0fd4c`.

Used the installed Classic CPU definition with Julia 1.13.5, a private
PipeWireAO core, and a capacity-one ndarray queue. The standalone two-buffer
setup failed buffer allocation. Using the three frame buffers required by
Classic let the queue link negotiate. The producer advertised
`pipewireao.detector.max-adu = 4095` for a 352 × 352 image even when its
brightest pixel was 355 ADU. The queue used a separate node identity.
Neither client had a range in its view configuration.

* Chromium on loopback port 18086 offered only the 12-bit detector choice.
  Frame sequence advanced from 45 to 59 across selection.
* A temporary Ratatui test used the native adapter to observe the same
  queue. The rendered scale showed 4095 on frames 700, 701 and 702.
  The harness supplied fixture slopes, flux and validity to complete the
  SHWFS group. The detector pixels and limits came from the live producer.
* A 56 × 23 cell mirror test verified a horizontal RMS bar and a single
  signed track spanning both extrema rows, with all three values intact.

The private camera ran free-running with no RTC control writes. These
checks cover software display and digital code limits only. They do not
qualify full-well saturation, real-time performance or a closed loop.

All 222 Julia assertions passed across managed contracts, standalone
simulation, and optical declarations and preparation with Proper 0.4.6.
The optical test checked a separate 16-bit sensor and an undeclared
floating-point response. Rust formatting, workspace Clippy, WASM checks
and browser dependency checks passed. `scripts/test-native-coverage.sh`
passed the native suite and private browser checks with 86,819 of 94,409 lines covered (91.96%).
The current diff covered 128 of 134 instrumented lines (95.52%). The
existing Smithay warnings, one LLVM profile mismatch and private
PipeWire port teardown warnings recurred.

## Compact DM meter follow-up, 2026-12-15

On main at `662871d` with the local Workspace edits, the 56 × 23 regression
now checks one signed bar beside Minimum and the numeric Maximum below it.
The 110 × 28 test checks both ends of that bar. A 144 × 98 Classic CPU
session with a copy of the saved layout showed the Applied and Demanded
bars on two rows before the change and one row afterwards.

All 141 TUI tests passed. The native workspace tests, private registry,
engineering fixtures and module smoke test covered 84,957 of 94,307 lines
(90.09%), including all changed executable lines in `mirror_view.rs`.
Formatting, workspace Clippy and the shared WASM check passed.

## X–Y persistence and observed chart colours, 2026-12-15

On main at `662871d` with the existing local Workspace and meter edits,
tests covered irregular sample times, clipped history, shared segment
endpoints, hover indices, marker visibility and terminal colours. In a
144 × 98 Classic CPU session the terminal rendered 16 blue intensities
at 149 samples. Chromium on port 8081 showed the fading trail and red
latest point. Both clients showed uncorrected RMS in red and corrected
RMS in blue.

Native workspace tests, private registry, engineering fixtures and module
smoke checks covered 85,033 of 94,390 lines (90.09%). LLVM reported one
profile mismatch as in prior runs. Formatting, workspace Clippy and the
shared WASM check passed.

### Longer X–Y persistence

On the same local main checkout, the updated fade retains at least 30%
strength and limits the brightness of overlapping old strokes. The GUI
regression checks mid-window opacity and contrast. The TUI checks the
mid-window blue intensity. Live Classic CPU checks showed 16 shades at
162 samples in the TUI. The 35 s browser captures before and after the
change showed more of the slope distribution with the new fade. A second
capture after another 46 s still distinguished the latest motion.

The workspace rerun, private registry, engineering fixtures and module
smoke tests covered 85,039 of 94,394 lines (90.09%). LLVM again reported
one profile mismatch. Formatting, Clippy and the shared WASM check passed.

## Independent runtime charts and persistence, 2026-12-15

The clean `codex/runtime-charts` worktree at
`~/.codex/worktrees/runtime-charts/pipewireao-gui-public` started from
`03f364afc62645aa94d4786726ec3a032867ee9f`. The clients use the same
source selection, bounded history, presentation validation and fade
calculation. The default remains 30%. The tests exercise both endpoints,
invalid percentages, alternate sources, stale and ambiguous choices,
layout restore, removal and observation release.

With Classic running on CPU, a private TUI state directory and a separate
read-only loopback bridge on port 18851 kept these checks independent of
the existing browser on 8081. Both clients created time-series and X–Y
plots from `wfs-summary`. The TUI restored an X–Y chart saved at 78%,
plotted Mean valid flux and removed the time series. Chromium restored an
X–Y chart saved at 80% and collected fresh frames. The final browser
build showed one Charts group and saved `mean_x_slope` and `mean_y_slope`
with both axes in detector pixels. The test bridge logged intermittent
sample acknowledgement timeouts under headless rendering. These checks
verify user interaction and data flow, with no claim of continuous
delivery or hardware performance.

Formatting, workspace Clippy, browser dependency checks, the shared WASM
check and the release browser build passed. The native suite included
1,210 shared client tests, 135 desktop tests and 144 TUI tests. The private
bridge stalled-readback test missed the expected busy response once and
passed on both subsequent runs. After clearing earlier build artifacts
and profiles, the workspace tests, private registry, engineering fixtures
and module smoke tests covered 85,446 of 94,829 lines (90.11%). The diff
covered 455 of 483 instrumented lines (94.20%). LLVM reported one function
with mismatched profile data. The separate Julia live coverage fixture
was outside this run.

## Workspace visibility checkboxes, 2026-12-15

The same `codex/runtime-charts` worktree and base revision above included
the uncommitted chart changes. Native tests checked the visibility action,
independent selection and removal, and alignment across nested groups at
200 and 360 points. Chromium on a separate loopback fixture verified
pointer and Space toggles, accessible checked states, saving a hidden copy,
reloading and removing it. The Arrange and accessibility reviews passed.

Formatting, Clippy, the shared WASM check, browser review build, native
workspace tests, private registry and engineering fixtures and two module
load/unload cycles passed. Native coverage was 85,442 of 94,828 lines
(90.10%) and 465 of 493 changed lines (94.32%) across the combined work.
All 23 changed lines measured in `workspace_navigation.rs` ran. LLVM
again reported one function with mismatched profile data.

## Runtime chart merge review, 2026-12-15

Review of the changes above found that the TUI reserved only chart IDs
when assigning a new chart ID. A regression with a configured detector
named `runtime-chart-1` reproduced that collision. The TUI now checks
all configured view IDs on creation and restore. The same test passed
with the new chart assigned `runtime-chart-2` and the conflicting saved
chart skipped on reload.

Formatting, workspace Clippy, the shared WASM check and workspace tests
passed including 1,210 shared client, 135 desktop and 145 TUI tests.
The private registry, both engineering fixtures and two private module
load/unload cycles passed. Native line coverage was 85,453 of 94,836
(90.11%) and 471 of 499 changed lines (94.39%). LLVM reported the same
single mismatched function warning as the prior run.

## Operator workflows, 2026-12-15

The clean GUI checkout at `250549e3696e7e17cb89fc66c46b74ffed1304a2`
was the base for `codex/operator-workflows` in
`~/.codex/worktrees/operator-workflows/pipewireao-gui-public`.
The [operator guide](gui-guide.md) describes the five changes.

- Chart names are local to a saved view. Tests exercised F3, invalid names,
  resetting one copy and restoring by ID. Mirror titles use the instrument
  layout for generic names. Camera labels keep their configured role.
  Only the observed device can supply a hardware serial.
- SHWFS fixtures checked the second interleaved X/Y pair, the selected
  flux sample and separate summary fields. A schema change invalidated
  the preset data. Mirror fixtures checked the command index and rejected
  a comparison when one of its sources disappeared.
- Replayed headers did not refresh the five-second idle interval. Tests
  checked recovery, connection changes and distinct paused history.
- Terminal image tests used signed floating-point values spanning less
  than one unit and checked zoom, restore and observation release.
- Analysis tests checked the trailing window, population statistics,
  nearest source timestamp, linked time and X–Y plots, CSV quoting and
  refusal to overwrite an existing terminal export.

Formatting, workspace Clippy, the shared and browser WASM checks, browser
Clippy and dependency checks passed. Native workspace tests included
1,218 client, 135 desktop and 150 terminal tests. Private registry and
engineering fixtures and two module load/unload cycles passed. The
`cargo llvm-cov` workspace report measured 86,462 of 95,928 lines
(90.13%). The intersection of LCOV lines with added and modified Rust
lines, including both new modules, was 1,032 of 1,118 (92.31%).

A release review build in headless Chromium passed `chart-analysis`,
`spectrum` and the accessibility review using mocked endpoints. The chart
case verified a single subscription across rename and download, an exact
123456789 ns timestamp and a −0.25 pixel value. The first headless egui
run flagged the cursor input's missing accessible name. It passed with
the label added. Classic was shut down at the operator's request. These
checks cover software fixtures only. Live Classic and hardware validation
remain outstanding.

## Operator workflow merge review, 2026-12-15

The review found that standalone GUI flux and slope maps bypassed the
detector header. Both clients now use the displayed product's binding
to evaluate progress. The focused test
`shwfs_maps_expire_and_recover_with_the_detector_hidden` passed with
the detector absent and complete three-product groups.

The workspace tests passed, including 1,219 shared client, 135 desktop
and 150 TUI tests. The private registry, two engineering tests and two
module load/unload cycles passed. Native coverage measured 86,479 of
95,945 lines (90.13%) and 1,049 of 1,135 changed lines (92.42%).
Formatting, native and WASM Clippy, shared and browser WASM builds and
the dependency checks passed.

## Workspace pages and Add, 2026-12-15

The clean starting point was `main` at `b0ee538`. The implementation worktree
was `~/.codex/worktrees/workspace-pages/pipewireao-gui-public` on
`codex/workspace-pages`. The [operator guide](gui-guide.md) describes the
shared Add menu and automatic TUI paging. Pages follow terminal capacity.
Only the complete layout is saved. Old priority lists are accepted on load.

With a private copy of the Classic TUI layout, moving from the applied mirror
to a page starting with Shape control opened Settings and changed the page
count from three to five. The regression test
`paging_past_shape_control_does_not_open_settings_or_change_capacity` failed
before the fix and passed after it. On the CPU simulator, nine panels at
120×32 moved through pages 1, 2, 3, 1. At 78×23, reverse paging moved through
1, 9, 8. At 260×70 all nine fit, and the RMS chart continued receiving data.
The SHWFS Add menu offered another view, subaperture charts and summary
presets. The running launcher and port 8081 installation were unchanged.

- Formatting, native all-target Clippy, shared WASM and both browser WASM
  Clippy checks passed. The vendored Smithay client toolkit emitted its
  existing parentheses and lifetime warnings.
- The instrumented browser passed Chromium Arrange, chart analysis and
  accessibility checks against a separate loopback fixture.
- Native workspace tests under `cargo llvm-cov` passed, including 1,219
  shared client, 135 desktop and 151 TUI tests, followed by the private
  registry, engineering fixtures and two module smoke cycles. One earlier
  connection test failure did not repeat in isolation or in the full runs.
- Coverage was 86,456 of 95,916 lines (90.14%) and 246 of 260 changed
  executable Rust lines (94.62%). LLVM flagged a hash mismatch for
  `pipewire__module_init` in the module test executable. Separate reports
  confirmed the smoke-tested shared object covered all six entry-point
  lines. An auxiliary LLVM diagnostic dump aborted after printing the
  symbol. The normal reports completed and the line totals were repeatable.

These checks cover software and simulated data. No hardware was tested.
