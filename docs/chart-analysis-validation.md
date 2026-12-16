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

## Merged Classic release check

The release check started from clean `main` at `cc98bc7` in the primary
checkout after the fast-forward from `926f1ae`. The production browser
requested replay on port 8081 but received only live frames. The native
reader and metadata registry use different connection generations. The
bridge projected the live sample onto the registry connection before
looking up the reader's history, so the source identity check rejected it.

The bridge now looks up the exact reader sample before changing its
connection identity for delivery. The regression test
`history_before_remapping_a_reader_to_the_registry_generation` received
zero bytes before the fix and one 21-byte record afterward. It also
checks the projected identity, live revision and replay watermark.

Classic kept its original CPU session throughout the rollout. In the
installed TUI the chart advanced from 27 to 47 samples. In a fresh
production Chromium session on the LAN, four streams received history
before their first live frame. Wavefront RMS opened with 202 samples.
On loopback it opened with 631. Two successive Residual RMS exports on
each host contained finite, nonnegative measurements and increasing
timestamps. Under build load the loopback browser reported four sample
acknowledgement timeouts and recovered. On a repeat LAN run after
coverage, Wavefront RMS opened with 3,475 samples across 7.004 seconds
and flagged 28 gaps. The two exports contained 3,586 and 3,627 samples.
Chromium received 84 history messages and reported no timeouts or page
errors. The cause of the intermittent timeouts remains unconfirmed.

Formatting, workspace Clippy with warnings denied and the shared
WebAssembly check passed. The native coverage script passed with
89,258 of 96,944 lines (92.07%). Of 98 added Rust lines in this fix
mapped by LCOV, 97 ran. The live release check also exercised the history
message path. LLVM repeated the single profile mismatch warning described
above. The private fixture tests used `TMPDIR=/tmp` to keep the owner
socket names within the Unix socket path limit.

## Workspace and observed history follow-up

This check began on clean `main` at `aefc2c1` in the existing
`pipewire/pipewireao-gui-public` checkout. The Classic CPU simulator and
both read-only bridges on port 8081 stayed running.

- The egui regression test changed the requested history window with the
  panel width held at 280 points. Inspect moved 14.7 points before the
  change. Its rectangle stayed fixed after the change.
- The rolling-window test distinguished a jump of three sequence numbers
  from a flagged break with consecutive numbers. The break leading into
  the first visible sample is excluded.
- In a private TUI, **+ → Time series** showed two `wavefront-rms` sources.
  Filtering by `wavefront-rms-queue` selected only the queue output. Esc
  returned to the chart types. The user's saved layouts were unchanged.

### Classic telemetry on 2026-12-15

For each bridge, decode retained Wavefront RMS history before the first
live sample and compare missing sequence numbers over the intersection of
the two windows. In the first comparison, 90 skips occurred in both
recordings and two additional skips occurred on the LAN bridge. In the
repeat, sequences 107488 through 112382 had the same 44 single-sample
skips in both recordings.

Two PipeWire registry snapshots within the repeat window showed the
following changes in queue counters.

| Queue | Publications | Deliveries | Replacements |
| --- | ---: | ---: | ---: |
| Detector | 2068 | 2068 | 0 |
| Slopes | 2068 | 2068 | 0 |
| Wavefront RMS | 2041 | 2041 | 0 |
| Residual wavefront | 2041 | 2041 | 0 |
| Focal image | 2041 | 1925 | 115 |

Both Wavefront RMS histories lacked the same 27 sequence numbers between
detector publication counts 110191 and 112259. The RMS queue reported no
new dropped arrivals. The publication deficit matches the number of missing
RMS samples. The measurements do not identify the cause of the skips
or establish missed RTC frames. An acknowledgement timeout in the LAN
bridge log coincided with a WebSocket closure and does not explain the
shared omissions. No queue policy, simulator settings or acquisition
controls changed.

### Software and live checks

- Formatting, native Clippy with warnings denied, the WebAssembly check,
  both optimized browser builds and the release TUI build passed. The
  browser review cases `chart-analysis` and `arrange-layout` passed.
  `scripts/test-native-coverage.sh` reported 89,418 of 97,120 lines
  covered (92.07%). Of 287 changed Rust lines mapped by LCOV, 268 ran.
  The existing Smithay warnings and one LLVM profile mismatch recurred.
- All eight production assets matched the served files over LAN and
  loopback. The simulator and both bridges kept their original process IDs.
  The TUI launcher used the release binary.
- Chromium with software rendering lost its events connection during
  coverage. On retry after coverage, selecting X–Y, filtering the source
  list, returning to Add and opening the linked analysis worked. Two CSV
  exports held 4,906 and 4,905 rows with increasing final timestamps.
  Four sample acknowledgement timeouts still occurred during this retry.
  The cause remains unresolved.
- In a separate steady run the bridge delivered 622 more sample messages
  between the first and last checks with no new timeouts. Inspect stayed
  at the same position in all 12 checks. The replayed window already
  contained 93 gaps. This check cannot establish lossless observation.
