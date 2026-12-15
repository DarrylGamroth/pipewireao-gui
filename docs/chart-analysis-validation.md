# Chart analysis validation

The implementation started from clean `main` at `926f1ae` on branch
`codex/analysis-workstation` in
`~/.codex/worktrees/analysis-workstation/pipewireao-gui-public`.

## Design and limits

- The GUI, its WebAssembly build and the TUI share the history, gap
  detection, channel selection, processing, statistics and saved recipe.
  Each output snapshots its recipe and follows the same live binding.
  Operators can change it independently. There is no general patch editor.
- Moving operations use the portable `filtergraph-algorithms` 0.3.4
  implementation at `f5a7f6d`. Moving RMS uses the population second moment
  μ² + (n − 1) s² / n, where s² is the sample variance. The RMS output is
  its square root. A gap starts a fresh window.
- A bounded [recorder](BRIDGE_IMPLEMENTATION.md#chart-history) can observe
  configured chart sources before the first browser joins. Native clients
  cache observations in process. History is best effort. Neither observed
  cadence nor the number of retained frames guarantees a complete time span.
  Use the RTC analysis products for full-rate acquisition.
- No live controls, credentials, sample data or PipeWire object IDs are
  saved in an analysis recipe. See the [operator guide](gui-guide.md#connect-an-analysis-panel).

## Classic CPU check

Classic and its original browser on 8081 stayed in place. A separate
read-only bridge on loopback port 18091 used Classic's operator views and
`--retain-chart-history`. Only the temporary bridge was stopped after testing.

1. In a separate TUI session open **Wavefront RMS**, then **Add → Analysis ·
   Wavefront RMS**. Both measured channels appeared with 417 samples.
   Choosing **Residual RMS** produced changing values for both channels.
2. In Chromium with the optimized review build, connect after the recorder
   has accumulated ten seconds, then repeat the same steps. On one run the
   first chart showed 9.998 of 10 seconds. The table showed 4,948 samples
   across a ten-second interval with 49 gaps. The browser received 138
   history messages. Changing the two processing stages updated the table.
   The measurement columns remained legible at a 1,720 × 1,100 viewport.
3. The final build also displayed the frame count and observed span on
   separate rows and received 166 history messages on the repeat run.
   Some full-layout trials with software rendering saw sample
   acknowledgement timeouts, including an optimized run during coverage.
   Repeating the same check after coverage produced no new timeout.
   The cause remains unresolved. These checks
   exercise the Classic CPU simulation. They do not qualify throughput,
   hardware timing or lossless acquisition. The desktop GUI was tested
   through its shared egui harness, without a live desktop window.

## Software checks

- Formatting, native workspace Clippy with warnings denied, browser and
  review WebAssembly checks, Clippy and dependency exclusions passed.
  The vendored Smithay dependency emitted its usual compiler warnings.
- `scripts/test-native-coverage.sh` passed with the isolated SDK and
  optimized review assets. This included the workspace tests, private
  registry and engineering fixtures, two module load/unload cycles,
  live RTC Status, browser stream switching and module teardown.
  LLVM reported 89,193 of 96,873 lines covered (92.07%) against the
  existing 90.01% gate. The one function profile mismatch reproduced
  with the bridge module test executable alone. The gate used all objects.
- Of the added Rust lines mapped by the native LCOV report, 936 of 1,012
  ran (92.49%). This intersects the added line numbers in the diff against
  the base with distinct LCOV lines, including tests. It excludes code
  compiled only for the browser.
- All seven browser library tests passed. Chromium's `chart-analysis`
  case downloaded CSV containing the replayed sample followed by the
  live sample. The `workspace` case restored both graph-only and configured
  connections. Neither case reported a page error.
