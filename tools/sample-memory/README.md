# Sample memory experiment

This harness measures actual native allocator requests, Linux process memory,
and finite sample-ID freshness. It uses the production pool, byte wrapper,
capture queue/frame types, chunk copy, latest-sample retention, and poll snapshots.
The conversion from captured frame to snapshot follows the worker drain path.
It does not create a PipeWire connection or change a running RTC session.

Builds inject a temporary test module into `sample_observation.rs`, then remove
only that injection. Run with no concurrent Cargo invocation and no concurrent
edits to that module. The baseline adapter uses the original eager pool; the
candidate adapter uses the production preparation target and interest API.
Each complete owner pass refills every active source and performs the production
global recycle-cache trim after all refills; this order permits cross-source
reuse before releasing unused capacity.
The build cleans only the client package's release artifacts before compiling:
shared-target dep-info can otherwise retain absolute paths from the other
worktree and incorrectly reuse its API. Dependency builds and debug outputs
remain available. The build resolves Cargo metadata and rejects targets outside this repository
or the supplied worktree before cleaning client artifacts.

```sh
export SDK=/path/to/pipewireao-sdk
export PKG_CONFIG_PATH="$SDK/lib/pkgconfig"
export LD_LIBRARY_PATH="$SDK/lib"
export CARGO_TARGET_DIR="$PWD/target/memory-validation"
export CARGO_BUILD_JOBS=4
git worktree add --detach /tmp/gui-sample-memory-before f22cbe9
python3 tools/sample-memory/build.py /tmp/gui-sample-memory-before baseline /tmp/gui-sample-memory-before-bin
python3 tools/sample-memory/run.py /tmp/gui-sample-memory-before-bin baseline > /tmp/gui-sample-memory-before.jsonl
python3 tools/sample-memory/build.py "$PWD" candidate /tmp/gui-sample-memory-after-bin
python3 tools/sample-memory/run.py /tmp/gui-sample-memory-after-bin candidate > /tmp/gui-sample-memory-after.jsonl
```

Each case runs three independent fresh processes. Inputs are 352² or 2048²
Float32 arrays. Requested views are raw, raw plus one optical selection, raw plus
optical and electrical selections, or all nine independent selections. Other
cases use four panels sharing one source or multiple independent sources. Every
source offers all nine classification combinations first, then sixteen raw
samples between each classified sample. Each source publishes 162 owned frames.

Phases are idle; cold preparation; 18-frame warmup; 72-frame steady observation;
72 frames with an old poll snapshot held by a stalled reader; zero demand with
all current selection maps pruned and old reader payloads checked; replacement
format preparation at one quarter the byte size while old snapshots remain held;
close followed by production idle cache maintenance; and fresh preparation plus
publication after close. Extra panels clone poll
snapshots and share image payloads. Publication is sequential and demand driven;
these runs establish no arrival-rate or latency bound.
The baseline has no selection-interest API, so its zero-demand adapter leaves
its original caches unchanged. Candidate format retirement calls the actual
`pool.retire()` before dropping the owner reference, releasing prepared spares
while older checked-out snapshots remain readable.

The global allocator records requested bytes (including reallocations), live and
phase-peak bytes, and counts. Large allocations are requests of at least 64 KiB.
The large live-byte delta from idle includes image storage and any large pool
bookkeeping allocation. The source array and capture queue exist before idle.
Candidate production counters separately report actual payload capacities,
including recycled storage; the original baseline has no such counter. This is
measured allocation traffic, not a pool-size estimate. RSS, private dirty memory,
and kernel RSS high water come from `/proc`.
Unique retained image bytes are measured by deduplicating actual snapshot Arc
identities, including old reader snapshots. Allocator live bytes, semantic
retention, RSS, and RSS high water are different metrics.

Each publication asserts zero allocation requests during acquire, payload copy,
captured-frame construction, and queue push. Snapshot conversion, requested-view
retention, pool refill, and reporting occur outside that boundary. Every poll
checks latest raw ID and payload ID; requested optical/electrical/pair IDs must
equal the latest matching offered ID. Every retained selected payload must still
contain its own recorded ID, and old reader lengths/IDs remain valid after demand
is pruned. Allocation shortage is counted; these
bounded cases require zero publication drops. Rejected pool preparation is
reported separately and recovery must succeed after old readers close. Close
includes the production owner's idle `trim_recycled_samples()` call after all
retired pools and reader leases are released; measuring before that maintenance
would incorrectly present the transient recycle cache as settled close memory.

Summarize JSON results before removing temporary binaries, JSON, worktrees, and
Cargo output according to repository retention rules. Preserve only harness
sources and the concise measurement report.
