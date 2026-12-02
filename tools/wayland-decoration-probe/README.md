# Wayland decoration probe

An isolated regression test for the vendored SCTK 0.19.2 fallback frame. It
uses a Unix socket pair, published Wayland server library, and the GUI's system
libwayland client backend. It does not connect to a desktop compositor,
Waypipe, PipeWire, or an RTC, and does not open a window.

From the GUI repository root, on this development machine:

```sh
timeout 60s taskset -c 15 env CARGO_BUILD_JOBS=1 CARGO_TARGET_DIR="$PWD/target" \
  cargo run --locked --manifest-path tools/wayland-decoration-probe/Cargo.toml \
  -- --expect-no-resize
```

Reuse an existing shared Cargo target by changing `CARGO_TARGET_DIR`. The
CPU affinity and timeout are Linux development settings. Compilation can
exceed the timeout on an uncached machine; compile first, then run the built
probe under a 30-second timeout. Each run is isolated from the desktop.

The probe draws 36 frames at six sizes/scales with five decoration buffers
each. Releases are delayed three draw rounds. It requires zero pool resizes,
checks known background colors and unchanged unreleased contents, and verifies
all 180 buffers are released/destroyed and all 37 pools destroyed. It also
checks retained contents after pool destruction. The test is strict by default;
`--expect-no-resize` makes that intention explicit. `--fixed-size` selects
802×621 at scale 1 for a limited local allocation/draw measurement.

The original toolkit failed the same zero-resize assertion with six resizes,
five after attachment. The patched toolkit passed with zero, 535 content
checks, and 350 checks after originating pool destruction. See the [vendor record](../../vendor/README.md) for the workaround.

The server retains received backing FDs and checks their bytes independently
of pool resource lifetime. It does not execute EGL, winit window negotiation,
Weston's Pixman/RDP renderer, native titlebar input, or Waypipe. Process-wide
`getrusage` includes the local server and snapshot checking; printed debug draw
times do not establish forwarding latency or bandwidth. `draw_ns_p50` is the
median local `draw` duration, including pixel filling/request construction and
possible server-thread scheduling, and excluding subsequent roundtrips.
`pool_bytes` is cumulative requested capacity across pool creation/growth;
`largest_pool_bytes` is the largest individual pool capacity, not peak live
memory. `peak_buffers` counts retained server records. Use the compiled binary
directly for resource comparisons rather than timing Cargo compilation/launch.
These software checks
do not qualify scientific/RTC behavior or establish every desktop crash cause.

Client dispatch patterns are adapted from the MIT-licensed SCTK 0.19.2
`examples/simple_window.rs`; the original license and attribution are preserved
in [LICENSE.txt](LICENSE.txt). The probe has its own manifest and lockfile and
adds no GUI dependency.
