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

## Optical publication and browser follow-up, 2026-12-15

Started clean at `cf7d569` on `codex/optical-history` in
`~/.codex/worktrees/optical-history/pipewireao-gui-public`. The preceding
GUI and TUI review covered the 15 paths changed from `aefc2c1` on main.
Classic stayed on CPU with both existing port 8081 listeners. The two temporary
loopback bridges had RTC and engineering controls disabled. These are
live simulator observations. No acquisition, control, service configuration,
saved workspace or deployed asset was changed.

### Optical publications

Classic used Julia 1.13.5, AdaptiveOpticsSimPipeWireHIL 0.5.13,
PipeWireAORTC 0.7.42 and PipeWireAO.jl 0.9.8. The pacing rate was 10 Hz
on the host and the model rate was 500 Hz. A 10 s model window therefore
takes about 500 s of uninterrupted host pacing to fill.

Decode each bridge's first history prefix as described in
[the bridge protocol](BRIDGE_IMPLEMENTATION.md). LAN and loopback both
lacked the same 17 RMS sequences over 153168–161134. The union of DM
command and Shack–Hartmann summary histories covered every sequence.
Their source timestamps agreed wherever both were present.

For three further windows, take `pwao-dump -r "$remote"` snapshots around
the capture and difference the queue statistics. Read the optical worker's
`/proc/<pid>/task/<tid>/schedstat` on a separate CPU about every 5 ms,
timestamped with the host monotonic clock. After each window, retrieve
history, match by sequence and use DM command PTS as the reference. All
present RMS timestamps matched. For sequence i, difference cumulative
runnable wait at the last readings at or before PTS(i−1) and PTS(i).
Exclude the first interval in each capture from timing comparisons.

| Host duration | Reference sequences | Detector and slopes, each | RMS, residual and focal, each | Missing RMS | Median worker wait before present / missing |
| --- | --- | ---: | ---: | ---: | ---: |
| 120 s | 162355–163532 | 1178 | 1178 | 0 | 3.4 ms / — |
| 85 s | 165196–166045 | 850 | 847 | 3 | 6.4 ms / 59.7 ms |
| 94 s | 166429–167329 | 901 | 875 | 26 | 7.7 ms / 59.3 ms |

The two publication columns are counter deltas. Snapshot times bracket
the timed samples and counter values are not sequence IDs. Each RMS
publication was delivered, with zero new RMS replacements or dropped
arrivals. Each publication deficit matched the missing RMS count. A
larger downstream queue cannot recover samples absent at publication.

All 29 missing sequences followed more than 50 ms of runnable wait,
compared with 46 of 2897 present sequences with complete intervals.
This is a descriptive comparison chosen after looking at the traces.
The worker, image callbacks and telemetry loop shared CPU 3, the SMT
sibling of the simulator's CPU 2. These observations support scheduling
contention as a contributor. They do not identify the competing task or
prove which admission decision was taken.

In the installed HIL extension, `lockstep.jl` passes host exchange completion
time to `OpticalObservation.sample!` separately from source PTS.
`optical_observation.jl` checks a 50 ms minimum interval and attempts to
reserve a single slot for all three products. The worker holds that slot
through direct imaging, wavefront computation and RMS staging.
`src/image_source.jl` also has one replaceable pending image per output.
Runnable wait and the minimum admission interval measure different things.

At the next instrumented simulator run, count throttled attempts, busy
rejections, completions and per-output staging losses separately. Record
the matching sequence and completion time. The live session does not expose
these counters. Reading the phase trace would require a lifecycle change, so it was left untouched.

### Browser acknowledgement timeouts

Use a fresh Playwright 1.64.0 Chromium headless profile, SwiftShader,
1680 × 960, CPUs 8–15, nice 10. Connect, select Wavefront RMS, open
Add → X–Y, filter by `wavefront-rms-queue`, return with Back and open the
linked analysis. Time WebSocket History, Sample, Ack and Error envelopes
by socket and frame ID. Compare long tasks and Canvas 2D `fillText` and
`getImageData` calls with the action times. No protocol messages were changed.

The bridge reserves a two-second credit before preparing history in
`crates/bridge/src/backend/observation.rs`. The browser queues WebSocket
events, then assembles and acknowledges samples during UI polling in
`crates/client/src/browser_adapter/socket.rs`. A main-thread stall
therefore delays acknowledgements across independent subscriptions.

Two CPU profiles attributed 1.86 s and 2.83 s to `getImageData` while
opening the source list. A temporary loopback bridge with no retained
prefix also reproduced four timeouts during a 2.545 s task. The first
15 × 11 pixel read was for U+2190 in the Back button in
`src/main/navigation.rs`. The default eframe 0.38.0 web glyph fallback
draws unsupported text on a detached canvas and reads its pixels.

In four new profiles against the original loopback service, vary only the
detached 2D canvas context option using a page initialization script.
The experiment was confined to these pages.

| Run | Canvas option | First arrow read | Longest task from X–Y to filter | Sample timeouts |
| --- | --- | ---: | ---: | ---: |
| 1 | Default | 2848.8 ms | 2956 ms | 4 |
| 2 | `willReadFrequently: true` | 0.4 ms | 127 ms | 0 |
| 3 | `willReadFrequently: true` | 0.9 ms | 386 ms | 0 |
| 4 | Default | 2164.2 ms | 2305 ms | 4 |

This reproduces a rendering cause in software Chromium. The smallest
follow-up is to use plain Back or a drawn icon and repeat the check on
software and GPU browsers. The test override is not a production change.

A separate LAN connection timed out twice **before** opening Add. The
first eight subscriptions received 28.6 MB of history envelopes combined.
DM command and WFS slopes took 1749 and 1786 ms from first browser message
to sending Ack, including only 37 and 32 ms after the last chunk. Both
errors arrived shortly afterward. Two later LAN connections with 35.0 MB
each succeeded, taking up to 1430 and 1492 ms from Subscribe to Ack.
Client timings exclude server internals and cannot establish when the
bridge received those acknowledgements. The earlier WebSocket 1006
closure remains unattributed.

Raw ndarray subscriptions without a port request history even for
render-only consumers. Measure credit reservation, first and last write
and Ack receipt on the same server clock before changing the deadline.
Test limiting replay to consumers that need it, including a chart joining
an existing stream. Preserve generation checks and explicit gaps.

### Classic acknowledgement follow-up, 2026-12-18

Reviewed `codex/disconnected-workspace` from `c092b4c` and fast-forwarded
`main` to `fa0b22b`. An isolated release build from that commit excluded
the main checkout's pre-existing satellite-spot work. The production
browser bundle was unchanged. Classic ran on CPU throughout.

The LAN service logged 36 sample acknowledgement timeouts between
23:56:09 and 00:02:37 Pacific (Dec 17–18), distinct from ten delivery
or transfer timeouts. Two later read-only Playwright connections from
the server to the LAN address on port 8081 produced four additional
acknowledgement timeouts. Four fresh Chromium connections without network
tracing succeeded. These trials sample different timings and do not
measure the failure rate on an operator's workstation.

#### Replay at connection

Run a separate loopback bridge with retained chart history, controls
disabled and the same browser bundle. Allow 5,000 frames to accumulate.
Connect fresh headless Chromium 159.0.8154.6 profiles (SwiftShader,
1680 × 960, nice 10) and leave the default panels open for seven seconds.
In a temporary build, log socket and sample IDs in
`crates/bridge/src/async_service.rs`. Time batch availability, completion
of history and sample writes, and receipt of Ack against the sample
deadline minus two seconds on the same monotonic clock. Write completion
is local to the server. Separately time Subscribe to Ack send in the page.

With both history charts closed, the browser requested 5,665,440 bytes
of DM command history and 7,645,600 bytes of WFS slopes history. The
raw array subscription in `crates/client/src/browser_adapter/socket.rs`
requests history even for live displays. The bridge starts the two-second
timer before preparing and writing those messages. A retry replays them.

First WFS slopes delivery, milliseconds, in trial order. The first three
timings use the server clock. The last uses the browser clock.

| Driver | Batch ready | Sample written | Ack received | Subscribe to Ack send |
| --- | ---: | ---: | ---: | ---: |
| Chromium debugging pipe | 11.6 | 129.3 | 698.1 | 723 |
| Playwright | 6.9 | 1136.8 | Timeout | 2025 |
| Debugging pipe with Network enabled | 7.9 | 47.3 | 1221.8 | 1229 |
| Playwright | 11.5 | 72.1 | Timeout | 2098 |

In both failures the browser sent Ack within 23 ms of the final chunk,
reported WebSocket 1006 and retried. The bridge received the retry Acks
in 281 and 345 ms. One write sequence consumed over half the
budget while the other finished in 72 ms. The data do not isolate the
remaining delay between transport, browser dispatch and instrumentation.
The longest browser tasks were 160 and 143 ms in those runs.

#### UI polling during live delivery

With Wavefront RMS open, select Add → X–Y. Three fresh Playwright runs
timed the 15 × 11 pixel canvas read for the Back arrow at 1.47, 2.60
and 3.01 seconds, with zero, four and four acknowledgement timeouts.
The bridge completed the affected sample writes in under 1 ms. Two
test-only runs using the detached canvas option above had no timeouts
and longest tasks of 168 and 142 ms. Separately delaying only animation
frame callbacks for 500 ms and 2350 ms while WebSocket events continued
produced zero and four timeouts respectively.

First test plain Back or a drawn icon. Request replay only for consumers
that need it, checking charts added to an existing live stream, hidden
history, reconnects, generation boundaries and gaps. Repeat on a remote
GPU browser without tracing. These results explain two reproducible
failure modes. They do not attribute every earlier disconnect or justify
changing the timeout. The timing probes ran only in the test build and pages.

#### Chart replay and picker follow-up (2026-12-18)

Started from `e3c0a0e` on `codex/chart-replay` in the clean
`~/.codex/worktrees/chart-replay/pipewireao-gui-public` checkout.
The separate satellite-spot edits in the main checkout were excluded.

Keep the two-second Ack deadline. The picker now draws the arrow, and
the browser requests replay for the union of time and X–Y chart readers
on a raw stream. Live displays alone need only the current sample.
Keep collecting for open charts by default, including on other pages.
Honor saved background preferences and the separate recording option
for unchecked charts.

Two late-join cases required retiring sparse display state. In the first
DM test, the browser received the replay but showed only 0.054 s. The
panel had kept a revision across invalidation. The regression test
returned sequence 5 alone before the fix and 2, 4, 5 after it. In the WFS
case the detector had already closed. Its last raw sequence remained in
the source cache and suppressed older records in the new subscription.
Resetting that cache on every release also removed a sample the native TUI
expects when reopening a chart. Keep native retention and retire the stale
watermark when the browser sends its first acquisition-aware Subscribe.

On CPU Classic at port 8081, two fresh Chromium sessions with the
release preview requested under 0.5 MB of history apiece at startup.
Opening Add → X–Y showed Back without the arrow glyph readback. Adding
WFS slope history and DM command history in separate sessions showed
9.998 s and 10.000 s respectively, both with zero gaps. Both continued
to acknowledge samples across a simulated page visibility change and
showed 9.998 s with zero gaps on return. Unchecking each chart released
its replay subscription. This check simulates a visibility event in
headless Chromium on the server. It does not test OS suspension or a
remote GPU workstation.

The native coverage run passed at 92.19% lines (68 of 71 instrumented
changed lines). The browser socket path is WASM-only. Two timeouts
appeared during the isolated two-browser coverage fixture and five
together during an intermediate preview test at 01:35 Pacific while
other builds were running. Another occurred at 01:39:30 during the
final preview's shared-source test. The test stopped with 5.77 MB
received and no Ack yet on that stream. Repeating after compilation
and waiting for Ack showed 9.998 s with zero gaps. Adding or removing
a second chart on a shared feed left the socket count unchanged at
nine. Both picker runs had no arrow glyph readback. These checks do
not establish the cause of the remaining timeouts.

The final native workspace run passed 1,947 tests with 26 ignored.
The browser deadline and selection fixtures, WASM checks, formatting,
dependency checks and Clippy passed. The five existing warnings in
vendored smithay-client-toolkit remain.

## Optical queue and client polling, 2026-12-15

Both worktrees are on `codex/optical-history` under
`~/.codex/worktrees/optical-history/`. The GUI checkout
`pipewireao-gui-public` started this change at `cf7d569` with only the
investigation above pending. The new `AdaptiveOpticsSimPipeWireHIL`
checkout started clean at `7520574`. The running Classic CPU session
and both port 8081 services used their original installations throughout.

### Where samples wait

The previous CPU source held the sole snapshot through imaging. Its test
expected the next eligible attempt to fail while the worker was busy.
The updated simulator publishes the matched OPD planes to a private
PipeWireAO copy queue and releases the CPU transfers at publication.
One worker-owned pair plus four waiting pairs covers a short interruption
without making the simulation wait. The worker sends RMS first, waits for
the previous linked scalar handoff, and skips obsolete previews. Reset
destroys the private graph. The public queues, RTC and frame control
are unchanged. Classic's public output queues still retain one sample
each. A slow public consumer can lose measurements there.

The native reader previously discarded earlier buffers of the same
class, admitted one raw sample between owner polls, and replaced earlier
measurements before a UI poll. Small raw-only chart formats can now take
up to eight ordered samples per callback from prepared storage. The
session owner copies superseded measurements into a bounded history
prefix and releases the native buffers. The prefix uses the existing
chart replay format and is drained once per poll. Acquisition, source,
format and ordering boundaries discard incompatible pending data.
Live controls, classified selectors and coherent groups only use live
frames. Images retain latest-frame behavior. No bridge wire change or
acknowledgement deadline change was made.

### Checks and limits

- Julia 1.13.5 with three default threads, PipeWireAO.jl 0.9.10,
  PipeWireAO_jll 4.0.13, PipeWireAORTC 0.9.0 and AdaptiveOpticsSim 0.4.4.
  HIL requires Julia 1.13. The private-core optical fixture passed 101
  assertions. Holding sample 2 allowed samples 3–6 to queue. Holding
  sample 7 through sample 13 produced 7 and 10–13, with matching RMS and
  original PTS. Reset with outstanding work and a pupil-only source were
  exercised. The applied-command, image and phase timing tests passed
  another 216 assertions.
- Repeated the optical test on a private CPU graph with Classic's
  480 × 480 pupil, 1.22 m aperture, 16 × 16 lenslets, 22 × 22 pixels per
  subaperture, 0.697 arcsec per pixel, 800 nm source and 2× padding.
  Rescaled the two test ramps to 0.01 and 0.02 nm per sample. All 101
  assertions passed. This uses synthetic OPD inputs.
- Neither test measures the long-run gap rate on deployed Classic.
  Its HIL 0.5.13 predates this change. The 50 ms admission limit, busy
  transfer, queue overflow and downstream loss remain possible. The
  deferred transfer path used CPU arrays. GPU behavior is unverified.
  A future deployment comparison should repeat the sequence and PTS
  capture above and check public queue replacements during catch-up.
- A private FITS source and native queue exercised a switch from a
  16 × 12 image to a 9 × 2 measurement array. Pausing UI polls for
  200 ms allowed one live event to seed the chart with earlier samples.
  Unit tests also checked reset boundaries, one-time consumption,
  limited retention, discontinuity markers and isolation of filtered
  selections in both lookup orders.
- Native workspace tests, formatting, Clippy with warnings denied and
  both WebAssembly checks passed. The release browser review build
  passed the private two-client Chromium scenario, including live
  streams, RTC status, session switching and module unload.
- `scripts/test-native-coverage.sh` passed the local 90.01% gate on a
  fresh profile run with 89,574 of 97,271 lines covered (92.09%).
  Changed instrumented lines were 177 of 178 (99.44%). The uncovered
  line was the acquisition-presence mismatch in `capture.rs`.
  LLVM warned about a profile hash mismatch for `pipewire__module_init`.
  Reporting on the test executable alone reproduced the warning.
  Reporting on the loaded shared module alone succeeded without it.
  LCOV recorded three calls and all six entry-point lines covered.
  The optional LLVM diagnostic dump crashed after identifying the
  symbol. Normal reports completed. Vendored toolkit lint warnings and
  private PipeWire D-Bus and buffer negotiation messages also appeared.

## Source history and acquisition gaps (2026-12-17)

The optical-history worktrees on `codex/optical-history` started at
`pipewireao-gui-public` cf7d569 with 13 previously modified paths from
the queue investigation and `AdaptiveOpticsSimPipeWireHIL` 7520574 with
the uncommitted optical queue changes above. This pass changed only
the GUI repository. The RTC command path and HIL code were unchanged.

- Software tests exercised independent readers, clock and acquisition
  boundaries, moving operation warm-up, gap counts, TUI display, CSV
  output and legacy replay. The ten-second window retained 5,001 samples
  at a 2 ms model period and 101 samples at 100 ms PTS intervals,
  including both endpoints. Count and byte limits still apply.
- Project and browser formatting, native workspace Clippy with warnings
  denied, both WebAssembly checks and the release browser review build
  passed. The private two-client Chromium scenario passed with live
  streams, RTC status, switching and module unload. The test used an
  isolated Playwright 1.64.0 installation.
- `scripts/test-native-coverage.sh` passed the local gate with
  89,884 of 97,597 lines covered (92.10%). LCOV covered 546 of 560
  changed instrumented Rust lines (97.50%) relative to cf7d569,
  including the earlier queue changes. LLVM again reported one profile
  mismatch as in the previous run.
- Retention is shared within a client process or a configured bridge.
  A new native process has no earlier samples until a source is observed.
  The checks did not exercise physical devices, measure long-run loss
  rates or determine the origin of observed gaps. Classic and the
  deployed browser bridge remained stopped.

## Classic CPU release check (2026-12-17)

Both optical-history branches fast-forwarded into local main. The release
clients and bridge used the clean GUI tree at `0d87a3b`, excluding unrelated
satellite spot edits in the main checkout. HIL `e96f69e` ran as a local
`0.6.1+1` package with Git tree `097829e049f0831af91041999f1ade78ea1dcbdd`.
The shared site used Julia 1.13.5, PipeWireAORTC 0.9.1 and PipeWireAO_jll
4.0.13+0. Classic used the simulator profile from adaptive-optics-simulations
at `63de441` with existing project compatibility edits. The launcher reads
the session, view file, state directory and listeners from JSON. Both
port 8081 listeners served identical WebAssembly matching the release.

The first admission failed with the parameter publisher restricted to
CPU 3 while its data thread requested CPU 2. The site host YAML now allows
CPUs 2 and 3 for parameters with leader CPU 3. The WFS analysis unit was
started explicitly and reported four links. The TUI attached to the running
session and all four chart counts advanced without a displayed gap.

Classic ran at 10 wall-clock frames/s with a 2 ms model step. After the
bridge recorder had more than 5,100 WFS summaries, a fresh Chromium client
on the same host connected through the LAN listener and changed chart tabs.
Decode the history records and live samples on the sample WebSockets in
arrival order, then compare sequence, acquisition sequence, discontinuity
flags and PTS. The counts below include replay and ongoing updates.

| Chart source | Sequence range | Samples | Internal gaps |
| --- | --- | ---: | ---: |
| Wavefront RMS | 493–5737 | 5,245 | 0 |
| DM command | 429–5738 | 5,310 | 0 |
| WFS slopes | 430–5488 | 5,059 | 0 |
| WFS summary | 429–5487 | 5,059 | 0 |

Each stream covered a full ten seconds of model time. All acquisition
sequences matched and all 4,995 common sequences had identical PTS.
No acknowledgement timeout appeared in the browser captures or bridge
logs. The longest observed browser interval from the first message of a
delivery to sending its acknowledgement was 843 ms rounded up. This
excludes transit to the bridge.

Across two private PipeWire dumps spanning the test, RMS had 4,959
publications and deliveries. Command, slopes, flux and WFS summary each
had 4,958 publications. These five queues had zero replacements, dropped
arrivals or protocol errors. Image queues continued replacing older
previews when unobserved. This run checks bounded replay on a paced CPU
simulation. It does not establish lossless operation under overload,
hardware behavior or performance on a remote network.

## Readout typography and font selection (2026-12-17)

The clean `codex/gui-type` checkout at `d80c893` under
`~/.codex/worktrees/gui-type/pipewireao-gui-public` isolated this change
from the pending satellite spot edits on main.

- Native workspace tests verified the same monospace font and size across
  tooltip cells, stable positions through 9.999 and 10.000 seconds, compact
  slope units and complete source units in the CSV. A fractional row height
  initially moved the value by 0.03125 points relative to its label.
  Rounding up to a whole point passed the existing alignment check.
- Formatting, native and WebAssembly Clippy, the three WASM checks and the
  browser dependency check passed. The vendored Smithay toolkit emitted
  its existing warnings.
- The native coverage script passed its private registry, engineering,
  browser and module tests. Local cargo-llvm-cov 0.8.5 rejected the report
  command. Running the report steps against the same profiles with CI's
  0.9.1 passed the gate with 89,969 of 97,686 lines (92.10%) and 97 of 106
  changed instrumented lines (91.51%).
- Chromium saved both B612 choices and restored them on reload. A temporary
  read-only loopback bridge served the final review build with Classic CPU
  data. Subaperture 16 showed both slopes in px and flux in ADU. Wavefront
  RMS showed the fixed-width span and gap count. The deployed 8081 assets
  stayed unchanged. This check exercised presentation only.

### Font menu and pixel units follow-up

The same checkout contained the uncommitted readout and B612 work above.
The follow-up audited instrument view units and changed the display labels
for pixel measurements, including image sizes and compound units. The
configuration and CSV tests keep the original source strings.

A standalone combo box passed headless tests but dismissed Preferences in
Chromium. A submenu under a collapsible header then hid the second choice.
The final menu test opens Preferences for each selection, changes both
families and restores both defaults. Chromium restored both B612 choices
on reload. With the Classic CPU session, both slope axes and hover values
showed px and the flux hover showed ADU.

Formatting, native and WASM Clippy, the three WASM checks and the browser
dependency check passed. The private registry, engineering, browser and
module coverage suite passed with cargo-llvm-cov 0.9.1. Native line coverage
was 90,046 of 97,765 (92.10%). The diff against `d80c893` covered 204 of
219 instrumented lines (93.15%). These are software checks.

### Pixel unit audit

The follow-up to `5c73c27` covered simulator field help, node properties and
RTC artifact tooltips. Across 107 available GUI YAML files, the shared Rust
formatter mapped 39 pixel-unit fields to px or electrons/px at scale 1.
This was a configuration audit. Live browser checks used Classic on CPU.

The native suite passed with four test workers after one private fixture
failed its owner socket startup check on the first run. No endpoint policy
changed. Final coverage was 90,074 of 97,793 lines (92.11%) and 236 of
253 instrumented lines against `d80c893` (93.28%). Formatting, Clippy,
browser dependency and WASM checks passed.
