# Focal-plane Detector validation

The GUI checkout at `~/workspaces/codex/pipewire/pipewireao-gui` started
clean at `3427345` on `codex/focal-plane-layers`. The desktop and browser
share the renderer and read-only subscriptions. The [example configuration](../config/focal-plane.example.yaml)
uses synthetic source names. Measurements come from FilterGraphAlgorithms
version 1 products. No fitting runs in the client.

## Software checks on rtc

- Five Rust tests cover the SCC and aperture examples, malformed data,
  acquisition and connection changes, optional registration, marker
  geometry, persistent layer choices and subscription release.
- Chromium ran the production browser with review instrumentation on
  loopback. The `focal-plane` case showed four matched orders, displayed
  −1.571 rad and cleared the phase labels when only the orders advanced.
  The `sample-deadline` case passed in both bridge profiles.
- Native workspace tests, formatting, WASM checks, browser dependency
  checks and Clippy passed. The private core
  in `scripts/test-native-coverage.sh` passed native observation, RTC
  Status, browser switching and module unload. LLVM reported 94,013 of
  101,867 workspace lines (92.29%) and the LCOV intersection with the
  Rust diff covered 301 of 321 executable changed lines (93.77%).
  LLVM warned of one function with mismatched profile data. The private
  core logged busy ports during teardown and completed the unload check.

## Related science checks

The simulations merge `b3c430d` combined `df6460e` and `54159d7` on
`codex/spot-integration` in `~/workspaces/codex/worktrees/spot-integration`.
The separate simulation checkout at `83c846f` had staged and unstaged
changes and was left untouched. Julia 1.13.5 passed 35 satellite campaign,
4 focal standards and 98 satellite spot checks. The project requires
Julia 1.13 or later. The campaign saturation count covers the unfringed
exposure only. An archive comparison alone cannot establish order identity.

The browser used synthetic measurements. Live camera registration,
instrument calibration and real-time performance remain unverified.

## Simulated observer on rtc

The [observer fixture](../scripts/README.md#spiders-and-focal-plane-detector)
started from the clean GUI checkout at `23af28d` on
`codex/simulated-focal-observer`. It uses the simulations tools at
`54159d7`, included in `b3c430d`, with Julia 1.13.5. The fixture exercises
the Julia analysis graphs and simulated optics in a standalone process.
It publishes six copy queues on a private PipeWire core.

- The three-update `--check` run passed both SCC grids, all eight orders
  and fringes, six apertures and the registration fit. Its generated view
  configuration matched the continuous run byte for byte.
- Chromium connected to the production bridge and displayed 8/8 and 6/6
  valid spots. The instrumented browser on loopback also showed changing
  SCC phases and six signed flux labels. Unmatched exposures briefly
  suppressed labels while the streams advanced independently.
- F8 in the terminal showed valid apodizer and DM fits. Esc returned to
  the workspace. The standalone snapshot contains the SCC image only.
- The private daemon logged missing formats at startup and occasional
  duplicate dequeued buffers. Both views connected and the acquisition
  sequence continued advancing. The cause of these warnings is unresolved.

The diagnostic SCC window covers 384 × 384 pixels. This run did not
exercise the cropped 221 × 221 controller camera, a managed RTC, physical
hardware or real-time operation.

## Shared analysis panels on rtc

Work began from clean GUI main `9798fa6` in the existing
`~/workspaces/codex/pipewire/pipewireao-gui` checkout on
`codex/spot-panels`. The regression test initially found two panels
where two detectors and two tables were expected. It passed after the
client added independent analysis panels. The shared model now supplies
acquisition matching, detector marks, layer choices, table rows and units.

- Formatting, native workspace tests, Clippy, the shared WASM check and
  both browser builds passed. The native coverage run passed the private
  lifecycle and module unload checks. It covered 94,464 of 102,345 lines
  (92.30%) and 604 of 653 executable changed Rust lines (92.50%). LLVM
  reported one function with mismatched data. The fixture again logged
  busy ports at teardown. The vendored toolkit emitted five warnings.
- The Chromium fixture advanced only the order packet and verified the
  table dropped the unmatched phase. The production browser and terminal
  connected to the same running SPIDERS diagnostic observer. Both showed
  eight SCC measurements with phase and six unchopped measurements without
  phase. The terminal showed the standalone F8 panel beside the focal-plane
  table and returned to that table on Esc.
- The desktop shares the tested browser renderer. No interactive desktop
  session, hardware run or timing qualification was performed.
