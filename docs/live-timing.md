# Live timing

Open **Workspace → Profiling** on desktop, in the browser with a
full-profile bridge, or in the terminal (**F2**). Select a panel by
name. Use **Arrange layout** to place panels side by side and **Save
workspace** to keep the layout. All six panels start hidden. Opening
a panel or restoring a layout does not enable collection.

| Panel | Minimum collection | What to look for |
|---|---|---|
| **Latency heatmap** | Latency | Bursts, period crossings and missing commands |
| **Latency percentiles** | Latency | Changes in the WFS-to-command tail over 10 s and 60 s |
| **Distributions** | Latency | Log histograms in processing order, including controller histograms when enabled |
| **Node timing** | PipeWire cycles | Signal-to-start delays, processing time and xruns per node |
| **Waterfall** | Detailed tracing | Expand a WFS frame or controller invocation. Add cycles for a driver cycle |
| **CPU/GPU timeline** | Detailed tracing | Compare host calls and CUDA replays, then inspect device algorithm offsets |

Select a panel to configure it in **Settings → Display**. In the terminal,
press **s**, select a setting with the arrows and press **Enter**. **Esc**
returns to the panel. Adjust the heatmap in **Display**, **Heatmap traces** and **Percentile overlays**.
Distributions has its own statistics window. Use **Show WFS period** on the
percentile plot, **Previous async activations** on Node timing and Distributions, and **Trace
type** or **Source** on the timeline panels where applicable. These are
local display controls. **Save workspace** preserves panel placement, traces,
colors, windows and display choices. It leaves collection and spike capture
off on restart. Frozen frames and live data stay in memory only.
Live values occupy fixed columns that adapt when the panel is resized.

Choose **Settings → Workspace profiling → Collection** (**s** in the
terminal) from any profiling panel. All panels share one subscription per
client. **Latency only** (**L**) releases cycles and detailed tracing.
**Off** stops collection. The terminal shortcut **P** starts the required
mode or stops collection from an active panel. **Freeze** (**F**) pauses
just that panel. Hiding a panel leaves collection running.

The heatmap fills the available panel height. Hover over the history to
align all heatmaps at the same command receipt time. Each trace shows
the interval maximum (HDR upper bound), p99 when at least 100 samples
are available, and sample count. In the terminal, use the mouse or arrow
keys. A terminal column can combine several intervals. **Partial** means
the column includes a gap.

Peaks in the same interval can come from different frames. Click a populated
cell or press **Enter** with detailed tracing enabled to check a specific
frame in the waterfall. Drag to freeze a time range. The vertical color bar shows counts or percentages.

**Capture above** arms the heatmap during detailed tracing. Choose the WFS
period or a fixed threshold. The first new batch with a longer receipt
freezes the plot once the histogram catches up. Browse the matching frames
in descending latency order. **Resume** rearms capture. Choose **Off** to
stop it. The late rate counts received commands over period divided by
received commands. Missing commands have a separate count. The p99 margin
is the WFS period minus the selected window’s p99.

**Compare with median frame** replaces Start with Δ in the pinned waterfall.
The reference is another retained frame from the same WFS and generation
with the same measured stages. It has the lower median end-to-end latency
among those candidates. Positive Δ means the selected span took longer.
An unavailable reference or missing GPU measurement has no delta.

**Export** in heatmap Settings saves retained WFS intervals as an HdrHistogram
log or the selected frame as Chrome trace JSON. In the terminal enter a new
file path and press **Enter**. The log contains nanosecond HDR buckets,
tagged by WFS, with relative interval times and gaps left empty. Trace spans
are relative to acquisition. GPU durations and offsets are attributes of
the host stage because CUDA events have their own clock.

In **Latency percentiles → Settings → Display**, choose **Add trace** and
select a measurement. Repeat for each curve. The defaults compare WFS to
command over 10 s and 60 s. Both start with **Thin** lines.
Each line has its own trace, window, color and width. The legend matches
the line color and shows its window and sample count. **Off** hides a
curve. **Remove line** deletes it and leaves the other colors unchanged.
The terminal uses marker sizes for line widths.

**Detailed tracing** adds frame phases, scheduling delay and measured
controller stages. CUDA replay and algorithm traces appear when recorded.
These curves use retained timestamps for the selected trace. Sample counts
reflect tracing coverage and bounded retention. A fused stage supplies
one duration for the group.

The WFS-to-command curves merge the original HDR counts from observed
intervals ending in each window. They may cover less history than the
producer's rolling statistics just after connecting or after a gap.
Check the sample counts and gap indicators. Each step from p90 to p99
to p99.9 magnifies the remaining tail tenfold. Curves stop at the last
plotted percentile with at least one expected frame in the tail, up to
p99.99. The red line marks the WFS period. Heatmap bin width has no
effect on these curves. Sources with only logarithmic bins cannot
supply a percentile curve.

Node timing measures PipeWire activation, including time waiting to start.
Determining whether a thread was runnable or blocked requires OS scheduler
data. CUDA offsets use the start of each replay as their origin. The CPU/GPU
panel indicates when the current call has no device events.

## Open a profiling panel

**PipeWire graph** stays on wiring and properties during collection. Choose
**Workspace → Profiling → Waterfall** and set **Collection** to **Detailed tracing** to follow
live frames. In the terminal the following keys reveal a profiling panel
and start the required collection from Graph or another profiling panel.
Use **g** for the graph and **s** for panel settings.

| View | TUI | What to look for |
|---|---|---|
| **Latency heatmap** | **O** | WFS acquisition to command receipt, period crossings, missing commands and recent bursts |
| **Node timing** | **C** | Time waiting for each PipeWire node to start, processing time and xruns |
| **Distributions** | **H** | Long tails in processing order |
| **Waterfall** | **T** | One WFS frame, controller invocation or PipeWire cycle |
| **Percentiles** | **Y** | WFS latency tails over 10 s and 60 s |
| **CPU/GPU timeline** | **U** | Host calls with CUDA replay measurements |

**Waterfall** and **CPU/GPU timeline** use prepared frame and stage
spans. **Detailed tracing** includes the controller's own signal and wake-up
times without enabling graph-wide cycle hooks. **Node timing** uses
PipeWire cycles.
Choose **Tracing + cycles** in Settings or press **T** and **C** on the
terminal to collect both. To keep only frame tracing, select
**Detailed tracing** or press **L** then **T**. Use **Latency only** or
press **L** to release both. Changing modes resets the detail view.
Acquisition statistics continue across switches.

A second viewer can request a
different mode. The core activates the union of their requests and filters
delivery for each viewer. A legacy profiler client without a mode requests
the full stream, so it can keep cycle and trace collection active.

Outside profiling, lowercase **p** switches wiring and properties.
**Off**, a second
**P**, or disconnect releases this subscription. Other subscribers can
continue collecting. Changing panels leaves collection running.

For a known core, run either command on its host. Both can observe the
same socket concurrently. Each subscribes once on the initial connection.
Omit `--profile` to inspect the graph without starting the profiler.

```sh
pipewireao-gui --pipewire-remote SOCKET --profile
pipewireao-tui --pipewire-remote SOCKET --profile
```

In the terminal trace, use **↑** and **↓** to select a span.
**←** folds a branch or moves to its parent. **→** opens it or selects its
first child. **Enter** or a click on the triangle toggles the branch.
Use **PgUp** and **PgDn** for a page, **Home** and **End** for the first
and last rows, and **z** to maximize. Press **/** to search by span, group
or algorithm. **Enter** keeps the matches and **Esc** restores the tree.

The GUI and terminal share Waterfall labels, columns and bar colors.
Blue shows the whole frame or cycle, teal a frame phase, green the delay
before processing and pink the node's work. Purple shows host stages.
Orange shows CUDA measurements on a separate scale. Compare bar lengths
within the same measured group. To check the WFS generation, hover over
the header value or select the frame row in the terminal.

The terminal uses one row per span. Async nodes appear in **Node timing**. Narrow tiles
keep the latest duration and move statistics to the selected row's details.
Wider tiles add percentile, maximum and sample count columns.

The native observer loads the PipeWireAO profiler extension and binds the
profiler on the same core. The core needs `libpipewire-module-profiler` and
the observer needs permission to bind it. If timing is unavailable, check
the selected remote and module installation, then stop and restart profiling.
No controller changes are needed to see PipeWire cycles. Profiling adds
no graph port or link. Instrumented nodes report additional timings on
the same subscription. The browser uses the existing bridge.

The standard profiler measures driver cycles and follower scheduling.
A cycle can process part of a WFS frame, or work on an earlier frame.
The profiler cannot determine by itself which command ports completed
an acquisition or which algorithms ran inside one node. The HIL owner
matches commands by generation and sequence. The filter graph executors
record algorithm spans. PipeWireAO carries these observations in the
profiler's node timing property with the node ID and object serial.

The buffers serve different purposes. The core's per-driver ring carries
cycle records to the main loop. The optional producer rings carry individual
frame or stage spans to that same profiler. A viewer can keep its own
history. For always-on WFS latency the owner sends the cumulative and
rolling histograms together. A new viewer can see earlier samples without
replaying events.

## Read the latency history

Each column is a disjoint HdrHistogram interval from the producer, normally
200 ms. Each snapshot carries up to eight recent intervals. The viewer
uses their monotonic boundaries to skip repeats and recover intermediate
columns between screen updates. Time runs to the right. Labels count back from **Latest**,
every five seconds on a typical wide panel. The spacing adapts to the width.

Choose **Settings → Heatmap traces → Bin width** for each trace or press **B** in the terminal. The choices
are 1, 2, 5, 10, 25, **50** (default), 100, 250 and 500 µs. The heatmap and its side
histogram regroup the retained counts immediately, even while frozen.
The choice is local to this viewer. It leaves recording, percentile precision
and the logarithmic Distributions view unchanged.

Latency increases upwards in microseconds. Bins start at zero and include
their lower edge. An HDR bucket that straddles a boundary contributes its
whole count to the bin containing the lowest equivalent value. Three-digit
HDR recording cannot resolve individual values within that bucket.
**Latency axis** defaults to **Auto**, which switches to log above a sixfold
range. Choose **Linear** or **Log** to keep the scale type fixed.

- **Color scale** defaults to **Log count**. **Interval share** shows the
  percentage of observations in the column. The color bar and cells use
  the same **Colormap**, initially **Classic blue**. Empty cells stay blank.
  The [bundled palettes](../config/colormaps.example.yaml) work without an
  operator view. Palettes in the view’s `colormap_files` take precedence by ID.
- **History** shows 10, 30 or 60 seconds. The optional rate strip shows
  WFS receipts per second. Red ticks mark intervals with late, missing
  or out-of-range frames. The dashed line marks the WFS period.
- **Heatmap traces → Add trace** stacks measurements on a common time axis
  aligned by command receipt. WFS to command starts at 50 µs per bin.
  Detailed tracing adds frame phases, scheduling delay and algorithms,
  initially at 5 µs per bin. Only matched calls contribute. Change or
  remove any trace independently. In the terminal, **V** cycles through
  traces and pages through those that don't fit. **B** changes the focused
  bin width.
- **Display → Hide percentiles** hides the overlay lines and markers on all
  heatmaps while preserving the **Percentile overlays** settings.
  The default lines are p50 and p99. Add, remove or style lines independently. Choose **Interval**, **1 s**, **10 s**,
  **60 s** or **Off** for each. Rolling lines pool HDR counts and restart
  after empty or missing intervals. The minimum counts for p50, p90, p95,
  p99 and p99.9 are 2, 10, 20, 100 and 1,000. **Max ~** marks the upper
  edge of the highest occupied HDR bucket.

Drag horizontally for statistics over complete intervals across all heatmaps.
In the terminal press **R**, move with the arrows and press **R** again.
**Clear range** or **Esc** clears the selection. **Resume** or **F** goes
live. Enable **Side histogram** to count observations by latency band
across the selected range or the displayed history.

History retains up to 60 s ending at the latest interval. On attachment
it starts with the available interval batch. A missing interval, an interval
too large to transmit or one longer than 1.5 s appears as a gap. The
producer still includes recorded samples in its statistics. With older
producers, **Legacy log bins** identifies the fallback that subtracts
cumulative counts between observations. Bin width controls require HDR intervals.
The TUI uses **!** for
events and **?** for gaps. **N** cycles between sources. A generation or
period change resets the plot. The statistics window changes the numbers
above it and the distributions independently of the history duration.

## Inspect one observation

Use **Freeze** or **F** to hold the current data in the selected panel across
statistics windows. **Resume** or **F** returns to the latest update. Collection
continues. Switch to **Wiring** to check the topology.

### Inspect a frame from the heatmap

Choose **Detailed tracing** in workspace profiling settings before the frame
arrives. Enable `PIPEWIREAO_TRACE_FRAMES=1` on the WFS producer and
[enable controller stages](#enable-controller-stages) before startup. For
the browser, deploy the matching `libpipewire-module-protocol-web` alongside
the browser assets. The standalone bridge loads this module at startup.

Open **Latency heatmap** and click a populated cell to inspect one interval.
If **Side histogram** is enabled, click a bar to inspect that latency band. In the TUI, arrow keys freeze the history and move between
populated cells. Move right past the newest column to reach the histogram.
Maximize a narrow panel to reveal it. Press **Enter** to inspect the
selection. A terminal cell can cover several intervals or latency bins.

The heatmaps freeze and a waterfall appears below them. The gold line marks
the selected frame’s command receipt. Each dot (◆ in the TUI) marks a bin
occupied by that frame. The readout uses measured durations. Repeated calls
can occupy several bins. **No matching trace** means that measurement is
unavailable for the selected frame.

The first frame has the longest WFS-to-command latency among the retained
matches. **Traced** counts those frames. **Recorded** counts all histogram
observations in the selection. Use **Previous** and **Next**, or `[` and `]`
in the TUI, to browse the matches. **Clear frame** or **Esc** closes the
waterfall and keeps the history frozen. **Resume** or **F** returns to live
timing. The standalone **Waterfall** panel remains independent.

**Margin** is the time left in the frame period at command receipt. A missed
period shows **Late by** instead. **Stage span** covers the first traced host
stage start through the last finish, including gaps. **Overlap** counts time
inside two or more traced host stages once. Overlapping spans alone cannot
establish simultaneous CPU execution. **To receipt** runs from the last
traced host stage finish to command receipt. Missing stage data shows a dash.
These fields exclude device timestamps.

Expand **WFS publication to command receipt** to see controller invocations.
**Wait to start processing** measures PipeWire signal to wake-up in the
callback that processed the input. The controller bar starts at wake-up,
or at the first stage when the callback timestamps are unavailable, and
ends at the last completed traced stage. The remaining time to receipt can
include transport and output handling. Host **Start** values are relative
to frame acquisition. Orange CUDA rows use offsets from the GPU replay's
start event. A replay can arrive later or be absent on an unsampled frame.

The viewer matches command receipt to the histogram interval and uses the
same HDR bucket and display bin as the chart. It retains up to 320 detailed
updates or 500,000 records, whichever limit comes first. Only recorded
frames are selectable. Older cells, gaps, a lost batch or a histogram-only
subscription can leave a count without any corresponding frame. If the
optional batch exceeds the bridge message limit, the bridge omits that
batch and counts the omitted records.

Frame, controller and cycle counters are independent. A controller join
requires a single identified input with matching generation, sequence and
WFS publication timestamp. Host stages must fit between publication and
receipt. Conflicting observed source identities suppress the join. A
histogram alone cannot recover a frame or any of its stages.

### Browse live traces

In **Waterfall**, choose **Settings → Display → Trace type** or use `[` and `]`
when no frame is pinned. Use **N** in the TUI to switch sources.

- **WFS frame** follows the latest frame with matching controller stages
  in the last three nonempty trace updates. Scheduling and device events
  appear when matched. Without a match the panel shows WFS phases alone.
- **Last over period** retains the most recent observed late receipt for
  the current generation while detailed frame tracing is active. Earlier
  histogram counts cannot recover a frame identity or phase timestamps.
- **Controller invocation** groups stages with the same invocation number
  and controller. The header names the controller, backend and call number.
  Zero on the host axis is the first recorded stage of that call. A call
  number is local to the controller and cannot identify a WFS frame or
  PipeWire cycle. Expand a stage to see available GPU timings.
- **PipeWire cycle** appears with **Tracing + cycles** and shows the driver and synchronous followers for one cycle.
  An invocation inside the cycle alone cannot identify a WFS frame.

Choose **Later stages** (**J** in the terminal) to follow the interval
from the second host stage to the end of the remaining stages. Offsets
still refer to the original frame or call. **Fit** or a second **J**
restores the full range. In the terminal, **Z** follows the selected host
span on a single timeline. Press **Z** again to fit. The ruler shows
microseconds relative to the host origin. GPU spans use their own clock.

The legend shows the categories in the current trace. Blue marks the
frame or cycle, teal a frame phase or previous activation, green the
signal-to-start delay, pink node processing, violet controller stages
and orange GPU execution.

### Measure a range

Hover over a host row to read the time at the crosshair. Starting a
measurement freezes only this panel. Times are relative to the start of
the displayed frame, invocation or cycle. The shaded interval shows its
start, end and duration (Δ) in microseconds. GPU rows stay on their own
scale and do not participate in host measurements.

| Action | Desktop and browser | Terminal |
|---|---|---|
| Mark a range | Drag the ruler or Shift-drag across host rows | Drag on a host row, or move with `,` and `.`, press `R`, move and press `R` again |
| Zoom in | Zoom to range | Enter |
| Return to an earlier range | Click a breadcrumb | Click a breadcrumb or press Backspace |
| Clear the measurement | Clear | Esc |
| Show the whole trace | Fit | `0` |
| Follow live frames | Resume | `F` |

Finish a selection to see the **Breakdown** table below the waterfall.
Scroll either area independently. In the terminal, use arrows for the tree,
**PgUp** and **PgDn** for the table, and **Home** or **End** for its limits.
Choose **Settings → Display → Range view → Summary** to hide the table and
keep the totals. **D** toggles the table in the terminal.

Both views count wall time once. **Solo** covers one recorded host stage,
**Overlap** covers two or more and **Unaccounted** covers none.

**In range** clips each call to the selection. **Shared** is the part of
that call that overlaps other stages. The rows below the calls list exact
overlap and gap intervals. Stage totals can include the same time twice.
Fused algorithms share one measurement. Search and collapsed branches
leave the calculation unchanged. Gaps can include scheduling, publication,
command delivery and missing trace records. They do not establish CPU idle time.

Repeat the selection inside a zoomed view to inspect a shorter interval.
The last 16 parent levels include the full trace. Switching frames or
resuming clears the measurement.

Search keeps matching ancestors visible. Expand branches with the triangles.
Scroll normally to reach lower rows. Use **+**, **−**, pinch or double-click
to zoom, drag to pan, and choose **Fit** to restore the full interval.
Select a row for relative times, status and statistics. Hover for absolute
host timestamps. In the TUI use **/** to search and arrows to navigate.

## Read one update

- A driver row spans signal through finish for the whole graph cycle. Compare
  elapsed time with the period computed from clock duration and rate.
- **Wait to start processing** is the scheduling delay from PipeWire
  signalling a follower until the data thread starts processing. The
  follower's own bar measures work from that start through completion.
  Elapsed time includes preemption. Async timestamps
  describe a previous activation. Reveal them in **Node timing** with
  **Previous async activations** or **A**. Bars show a fraction of the
  driver period. A dimmed value with a last-cycle number is the previous
  valid measurement. Its bar stays blank until a valid update. The status
  describes the current activation. Status 3 means finished. The observer
  ignores repeated async triggers and counts missing or misordered previous
  timestamps as **invalid async timestamps**. The last valid sample remains
  visible for up to two seconds. Rejected samples never enter percentiles.
- Stages appear separately by controller and local invocation.
  The TUI also shows stage timings on these local scales. Compare positions
  only within one section. A grouped call can represent multiple stages.
  Submission times are host-side only. Rows can retain a previous observation
  until they expire after two seconds.
- Values are microseconds. The current bars and the rolling statistics answer
  different questions. The latter cover up to 4,096 valid observations per
  row. The observer selects percentile ranks directly from those samples
  and reports the upper edge of the corresponding three-digit HdrHistogram
  bucket, capped at the exact maximum. The GUI shows p99.9 after 1,000
  samples. Xruns are counters supplied by the core.
- Incomplete, skipped, rejected, deferred, aborted, retry and submission
  records do not enter the completed duration distribution. Values over ten seconds count
  as overflows. The display receives the latest summary about five times a
  second, with at most 128 rows.

**Settings → Profile data quality** appears when the observer reports
nonzero counters. **Cycle gaps** count skipped driver sequence numbers,
including configured sampling. **Omitted records** include overwritten,
malformed and excess records. **Invalid async timings** count unusable
timestamps from previous async activations. For late or missing commands,
check the WFS statistics instead.

The profiler counter and stage invocation number have separate scopes.
Neither identifies a camera frame. Adding overlapping or nested durations
would double count work. Only a matched WFS record measures
command receipt. None of these timestamps measures physical actuation. GPU replay rows and their
algorithm children measure device time.

## Controller and algorithm distributions

Open **Distributions** in the workspace or press **H** in the TUI.
**Latency only** receives the controller histograms alongside WFS latency.
Set `PIPEWIREAO_PROFILE_STAGES=1` in the process hosting the CPU controller
before creating its graph. This applies to the PipeWireAO filter-chain
host for filtergraph-rs and to Julia FilterGraphPipeWire. Use matching
PipeWireAO libraries, module, clients and browser bridge. Meson must find
HdrHistogram_c (`hdr_histogram`) when building the native library.

Each controller node measures PipeWire signal to wake-up, callback entry
to return, and each successful host algorithm dispatch. A fused operation
has one duration. Empty feedback callbacks have no stage samples. These are
elapsed times and can include preemption. Avoid adding overlapping spans.
The WFS statistics window applies only to WFS measurements.

Controller counters accumulate from node startup, including time without
a viewer. A worker merges intervals and requests publication at 2 Hz
(every 500 ms). This leaves per-frame recording, WFS monitoring and
detailed tracing unchanged. The profiler sends cumulative
replacements with three-significant-digit HDR percentiles, exact in-range
maximum and logarithmic display counts. Reconnecting cannot double-count
samples. Durations above 10 s count as overflow.

Enable `PIPEWIREAO_TRACE_STAGES=1` on the controller and
`PIPEWIREAO_TRACE_FRAMES=1` on the WFS owner for **Detailed tracing**.
Select a frame from the heatmap to inspect overlap in the waterfall.
Only retained records carry start and finish times. Controller histograms
remain available when the detailed subscription stops.

## Monitor WFS to command latency

In **Latency heatmap**, set **Collection** to **Latency only** or press **P** in the TUI. This starts a histogram-only
subscription without requesting driver cycle hooks. Choose **Distributions** or
press **H** for the log distributions. The client selects `profiler.mode`
on its profiler connection. It checks the global's `profiler.modes` before
binding so an older core cannot silently start the full profiler.
The modes are `latency` (histograms), `frames` (histograms and detailed
node timings), `cycles` (histograms and graph cycles), and the legacy
`trace` (all three). The `frames` mode requires an updated profiler module
on the core. Upgrade the core before using this mode.

For browser deployments, update the bridge's `libpipewire-module-protocol-web`
alongside the WASM assets and restart the bridge. This module decodes the
native latency payload. An older module can report omitted rows when it
receives the extended interval format.

With a matching PipeWireAO SDK, profiler module and Julia binding, the
HIL owner records every matched duration in HdrHistogram, even with no
open viewer. The **Latency** row covers the acquisition generation,
including samples before attachment. The header identifies the latest frame.
The producer publishes a replacement snapshot about five times a second.
Latency displays the latest snapshot at most twice a second.
Cycles and both tracing modes refresh at up to five updates per second. The display
rate leaves per-frame recording and the measurement window unchanged.
Counts include late and missing commands. Missing commands and values over
10 seconds are excluded from percentiles. The maximum is exact for
in-range samples. The ridges use the upper edges of three-digit HDR buckets.

In **Latency heatmap** or **Distributions**, open **Settings → Display → WFS statistics**
and select **Since reset**, **10 s** or **60 s**. In the terminal press **W** to cycle through
the same windows. Switching windows keeps the current subscription. Freeze
retains all three views while the live history continues to advance.

**Since reset** covers the current acquisition generation. The producer
also maintains **10 s** and **60 s** HdrHistograms, so a newly connected
viewer can see samples collected before it attached. A generation change
clears all three. Earlier producers offer **Since reset** only.

The reader merges complete recorder intervals and expires them by their
monotonic end time, even when acquisition pauses. The usual interval is
200 ms. A boundary can include up to one extra interval of samples, or
more time if the reader stalls. The row shows the shorter duration during
startup. All three views use three significant digits for HDR percentiles
and the exact recorded maximum. The logarithmic bins draw the plot only.
Hover over a bin to see its edges. Cycle, stage and trace distributions
keep their separate 4,096-sample limit.

Pass `profile=false` to `prepare_pipewire_hil` to disable both modes.
Choose **Tracing + cycles** on older cores to request the legacy profiler stream.

Set `PIPEWIREAO_TRACE_FRAMES=1` on the simulator or pass `trace_frames=true`
to prepare detailed frame recording. If unset, the environment default
follows `PIPEWIREAO_TRACE_STAGES`. Choose **WFS frame** and expand the root
to split the current traced frame at terminal WFS
publication. The interval starts when the simulator makes the frame or
first row block available. It ends when the last matching command port
arrives and passes validation. All timestamps use the same host monotonic
clock. The match uses acquisition generation and sequence. No GPU sampling
setting affects these records.

The threshold is one configured WFS period. It is independent of the exchange timeout. Received, over-period
and missing counts cover observed outcomes for this generation. A missing
command contributes no synthetic duration. Free-running acquisition can
keep 64 frames pending. A newer complete reply retires earlier unresolved
frames. Reset and close cancel unresolved exposures. Totals cover the last
collection step and the display can lag at shutdown. A busy Julia owner
should run on a worker so the main thread can service refresh timers.
**Distributions** shows the distributions of total and phase durations.

Only detailed tracing allocates the ring of 16,384 outcomes in process memory.
An observer that falls behind can lose records. Check the omitted count
before interpreting a window. The observer computes rolling HdrHistogram
statistics off the exchange thread. The live view cannot guarantee a
final drain when the producer exits.

## Compare long tails

**Distributions** shows one colored ridge per elapsed-time distribution.
When both streams cover the same WFS and generation, the all-frame
histogram supplies the total. The phase rows cover traced frames only.
Rows follow the frame phases and controller execution plan, followed by
PipeWire timings. Each series keeps its color when p99 or visibility changes.
Read the horizontal axis as duration. Use Waterfall to compare start times.
Horizontal distance represents a ratio of durations, with eight bins per
doubling. Zero and one nanosecond share the first bin. Height shows the
fraction of that row's samples in a bin on a log scale from 0.01% to 100%.
A single sample remains visible even in a full window. Empty bins are blank.
White dots mark p99. Hover over a bin for its range, count and share.
Ridges overlap visually. Their heights never add together.

Hover over the row label for the measurement boundaries and producer key.

- **Frame ready → WFS publication** starts when the simulator makes the
  frame or first row block available and ends at the final WFS publication.
- **WFS publication → command receipt** runs from that publication to
  validation of the last matching command. Phase percentiles cannot be
  added to obtain the end-to-end percentile.
- **PipeWire graph cycle** names the driver, for example `classic-wfs`.
  Its duration includes synchronous followers. The number in a key such
  as `Driver 15` identifies the driving node on that core.
- **PipeWire node processing** runs from wake-up to finish.
  **Previous async activations** (**A** in the terminal) adds processing
  times from earlier activations of asynchronous nodes such as diagnostic
  sinks. Both Node timing and Distributions hide them by default.

The TUI uses the same bins and shows the maximum height in each character
cell. These plots cover completed elapsed work. Inspect **Wait to start processing**
in the waterfall for scheduling delay.

## Enable controller stages

The selected core's **Profiler** subscription carries cycle, latency, frame
and controller timing. The PipeWireAO main loop checks the subscription
every 10 ms. It batches WFS and controller records separately for up to
20 ticks (200 ms) to reduce protocol wakeups. A half-full message goes out
early. If records remain, the next tick continues draining the buffer.
The profiler module adds the node ID and serial and forwards
batches only to subscribers with read permission on that node. The bridge,
GUI and TUI require no shared directory or new ports.

For CPU stages set `PIPEWIREAO_TRACE_STAGES=1` in the controller process
before creating the NDArray filter chain or Julia PipeWireNode. GPU timing
also enables host stages. Use a matching PipeWireAO module for filtergraph-rs
and matching FilterGraphs, FilterGraphPipeWire and PipeWireAO.jl for Julia.

Each instrumented graph has a 16,384-record buffer with up to 64 stage
labels of at most 127 UTF-8 bytes each. The observer accepts up to 16
timing sources. It counts gaps between received batches as omitted records.
A prepared producer checks the pause flag once per invocation. Releasing
the last detailed trace subscription pauses new detailed recordings,
including GPU samples. In-flight work may finish. Wait for the last batch
and the next display refresh before stopping collection to inspect a final
frame. Stopping can discard unsent records. The timestamps describe the
original execution, independent of delivery time. Buffers and GPU resources
stay allocated until teardown.
Measure overhead with your own representative workload and deadline before
continuous use.

## Expand CUDA replays

Enable stage tracing as above. Also set the following in the **controller**
environment before preparing CUDA graphs.

```sh
export PIPEWIREAO_TRACE_GPU=1
```

Use a matching CUDA FGN bundle and native executor or the matching Julia
FilterGraphs CUDA extension and FilterGraphPipeWire. **CPU/GPU timeline**
shows the same expandable waterfall filtered to calls with paired CUDA
measurements. Search and fold the tree as in **Waterfall**. The host ruler
starts at dispatch and includes waits. Orange device rows use a separate
scale starting at the first CUDA event. Compare elapsed times numerically.
Horizontal alignment across clocks cannot establish when a kernel ran
relative to the CPU. A call with no events can be an unsampled call.

For instrumented Rust execution groups, expand the replay in Waterfall
or use **CPU/GPU timeline** to compare CUDA graph launch and stream
synchronization with device setup, algorithm intervals and readback.
Setup includes in-graph input copies and status initialization. Copies
submitted before graph launch are outside the device interval.

For the complete host trace use **Waterfall → Controller invocation**.
Expand a synchronous host stage to see **GPU replay**. Search for `GPU` to reveal
all measured replays with their ancestors. **Distributions** includes a separate
ridge for each device distribution. The terminal lists the duration below
its host stage and includes it in the **H** view.

Stage rows use the configured filter graph instance name. Search by that
name or the algorithm label, such as `vector-linear-combination-f32`.
Select a stage or its GPU child for the ordered list of **Node** names
and algorithm labels. Short groups show the names directly in the tree.
In aggregate mode each group has one measured interval. The terminal
shows algorithm details for the selected span.

### Inspect CUDA algorithms

Set the following before preparing a Rust CUDA execution group or calling
Julia’s `prepare_captured_graph`. Recreate the graph when changing modes.
Use `1` for replay duration alone.

```sh
export PIPEWIREAO_TRACE_GPU=algorithms
```

Expand the captured stage, then **GPU plan**. The heading counts recorded
steps and how many combine multiple graph nodes. **Fused · A + B** means
one measured interval covers both nodes. **Partial GPU plan** means the
recorded ranges do not cover the whole group in order. Aggregate timing
alone cannot identify the steps. The orange children
use the configured node names. Select one for its algorithm label, start
and end offsets from replay start and elapsed time. Search also matches
algorithm labels. Each measured child gets its own histogram ridge and
terminal entry. A fused launch has one interval for all its members.
Host-only preparation has no device bar.

CUDA records timing events inside the captured graph. Consecutive algorithms
can share a boundary. Parallel branches can overlap, and status operations
or copies can leave gaps. A child measures the interval around its enqueued
work, which can span several kernels. Do not sum these intervals to infer
the replay time. Use this mode for short investigations. By default the
extra graph nodes run on every replay even with the viewer closed.
Return to `1` and recapture for lower overhead.

### Sample filtergraph-rs GPU work

Before creating the NDArray filter chain, choose the sampling interval. Use a matching PipeWireAO host and CUDA
bundle. Leave the final line out for synchronous collection.

```sh
export PIPEWIREAO_TRACE_GPU=algorithms
export PIPEWIREAO_TRACE_GPU_EVERY=10
export PIPEWIREAO_TRACE_GPU_ASYNC=1
```

Invocations 1, 11, 21 and so on record all host stages and available
GPU durations together. Other calls skip both. The PipeWire cycle profiler
continues independently. In async mode the host's `fgn-gpu-reader` thread
queries completed events and writes the batch to the same private ring.
Place it on a separate CPU. If it falls behind, the graph skips the
sample, keeps processing and reports the skipped count on shutdown.
The viewer can show an older invocation while the reader catches up.
Unset both sampling options and recreate the chain for every-frame reads.

### Sample Julia GPU work

Set these in the Julia controller before preparing the capture. They apply
to either replay-only or per-algorithm timing. Both are optional.

```sh
export PIPEWIREAO_TRACE_GPU_EVERY=10
export PIPEWIREAO_TRACE_GPU_ASYNC=1
```

The first invocation and then every tenth invocation produce a captured
host span and its GPU measurements. Other invocations use the ordinary
CUDA executable without timing markers. The executables share controller
state. Sampling does not decimate the PipeWire profiler. The controller trace
shows a sampled dispatch on its own time scale. Read the invocation number before comparing
it with a late cycle. A very sparse sample can expire between updates.

Async mode uses the second default Julia thread (start with
`--threads=2,0`). Reserve a separate CPU for it using your deployment's
thread placement. It reads the completed CUDA events and publishes the
batch. If the reader is busy, the controller skips the sample and processes
the frame normally. Missing samples can bias histograms, and periodic
sampling can miss a repeating slow frame. Use full tracing briefly to
investigate such tails. To restore every-frame synchronous measurement,
unset both options and recapture.

### Names and time scales

The trace dictionary stores the algorithm label after the instance name
when both strings and their terminators fit in 128 bytes. Captured Julia
graphs reserve one dictionary entry for the dispatch. Up to 63 node
names fit. Larger captures, names exceeding the slot size or renamed
hot replacements show a generic group. Recreate the controller to refresh
the dictionary after renaming.

Orange replay rows start at zero on a separate device ruler shared within
the section. Algorithm bars use their measured offsets on this ruler. Its
upper bound covers the displayed GPU durations and their p99s.
The host zoom and overview apply only to host spans. CUDA event pairs provide
elapsed stream time. They cannot locate the replay on the host clock.
Never add the device duration to its enclosing host interval.

The markers surround one graph launch on the execution stream. They include
captured copies, stream gaps and scheduling delays between events. Transfers
submitted outside the replay are excluded. A synchronous Julia capture
appears once as **Captured graph**, even if it contains many algorithms.
Rust reports one pair per eligible dispatch, including a single grouped
replay. Multi-replay calls, asynchronous workers, borrowed device streams,
failed calls and missing event pairs have no device measurement. A zero
duration represents a measured interval below the timer resolution.

The observer derives device and host statistics separately. Each pair is
published with its own host invocation. Older readers may count tagged
records as omitted, so update the reader before enabling GPU tracing.
For host timing only, set `PIPEWIREAO_TRACE_STAGES=1`, unset
`PIPEWIREAO_TRACE_GPU` and recreate the controller. Stopping the viewer alone leaves producer instrumentation active.
