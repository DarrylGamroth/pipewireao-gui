# PipeWireAO GUI

[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![CI](https://github.com/DarrylGamroth/pipewireao-gui/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/DarrylGamroth/pipewireao-gui/actions/workflows/ci.yml?query=branch%3Amain)
[![Coverage on Codecov](https://codecov.io/gh/DarrylGamroth/pipewireao-gui/graph/badge.svg)](https://app.codecov.io/gh/DarrylGamroth/pipewireao-gui/branch/main)

PipeWireAO GUI is an engineering workstation for adaptive optics. It shows the
live PipeWire graph, detector images, deformable mirror positions, and time
series in a dockable workspace. File inspection opens local FITS images,
vectors, and cubes without an RTC connection. Image and mirror panels can
export their data to FITS.

The Linux desktop app connects directly to PipeWireAO. The browser app uses the
same Rust and egui panels and connects through a WebSocket bridge. Both observe
read-only by default. The RTC owns session state and decides whether a requested
change takes effect.

## Connect to a running RTC

Start the instrument's services, then launch the native app with its
operator-view file.

```sh
scripts/run-gui.sh --view-config /path/to/operator-views.yaml
```

The launcher defaults to `/opt/pipewireao`. Set `PIPEWIREAO_PREFIX` for a
different SDK installation. Set `PIPEWIREAO_GUI_CPUS` to opt into CPU affinity. See the
[installed SDK guide](docs/gui-guide.md#launch-against-installed-pipewireao)
for the SDK environment and a direct Cargo launch.

The native GUI verifies the selected session before attaching. If more than one
session is available, choose one in the session picker. The **RTC session**
panel shows status and available controls. The **PipeWire graph** panel shows
nodes, links, and published properties.

For the browser, [build the WASM app and start the bridge](browser/README.md).
Open the URL printed by the bridge. Choose **Connect…** and enter the bridge
token if required. Use **Connection…** to switch sessions after connecting.

## Profile the graph

Open **Workspace → Profiling** in the desktop, browser or terminal client.
Choose **Latency heatmap**, **Latency percentiles**, **Distributions**,
**Node timing**, **Waterfall** or **CPU/GPU timeline**. Arrange the
panels side by side and save the layout. Choose **Settings → Workspace
profiling → Collection** (**s** in the terminal) to start, change or stop
collection. All panels share the subscription and can freeze independently.
Use **Settings → Display** for each panel's window, bins or trace source.

**PipeWire graph** stays on wiring and properties. In **Waterfall**,
set **Collection** to **Detailed tracing** to follow live frames. Click a populated
heatmap cell to pin a retained frame. **Resume** returns to live updates.
Drag the ruler to see stages, overlaps and gaps below the waterfall.
Choose **Settings → Display → Range view → Summary** to hide the table.
In the terminal, **D** toggles the table.
In **Latency percentiles**, choose a trace and WFS curves in **Settings → Display**.
Frame tracing includes the controller's signal-to-start delay. To add
graph-wide driver and follower timings, choose **Tracing + cycles** in
the Collection dropdown.
**Freeze** holds the display while collection continues. Choose
**Settings → Workspace profiling → Collection → Latency only** to release cycle and trace collection.

From Graph or a profiling panel in the TUI, press **O** for the heatmap,
**T** for Waterfall, **C** for node timing, **H** for distributions, **Y** for
percentiles or **U** for CPU/GPU. **g** returns to wiring. Use **s** for settings,
**W** for the statistics window, **F** to freeze and **L** for latency only.
In Waterfall use `[` and `]` to change
the observation type, arrows to navigate and **/** to find a span. Both native clients accept
`--pipewire-remote SOCKET --profile` for direct read-only observation.
Choose **Collection → Off** or press **P** in an active terminal panel to stop. The selected core must load
`libpipewire-module-profiler`. Use a matching bridge with the full events
protocol for the browser.

The timeline separates wake delay from elapsed work. Optional local stage
traces show host dispatches inside a filtergraph-rs or Julia controller.
Set `PIPEWIREAO_TRACE_GPU=1` on the controller
to expand synchronous stages and inspect CUDA replay durations.
See [Live timing](docs/live-timing.md) for setup, units and limitations.

PipeWireAO SDK 5.0.3 supports all four profiler modes. The packaged SDK
includes HdrHistogram_c for ndarray controller statistics. Set
`PIPEWIREAO_PROFILE_STAGES=1` in the controller process to collect them.
The WFS latency heatmap also needs a producer that reports command receipt
histograms, such as AdaptiveOpticsSimPipeWireHIL 0.6.8.

## Inspect satellite spots

To compare measured spots with a live image, use [Detector layers](docs/gui-guide.md#focal-plane-detector-layers)
and the matching analysis table on desktop, browser or terminal. The standalone monitor also
shows history and commissioning alerts.

Choose **File → Satellite spots…** on the desktop or press **F8** in the
terminal. Normal launch commands are unchanged. These read-only views follow
the local satellite-spot observer in the adaptive-optics simulations repo.
The observer supplies the image, centroids, plate scale, rotation, principal
RMS widths, signal, SCC fringe amplitudes, phases and quality flags. Run it
on a live camera queue, a simulation or a recorded FITS acquisition. Opening
the monitor does not start a camera, change a control or attach another link.

Commissioning sessions supply the last 120 measurements, including samples
between refreshes. The view compares apodizer drift, RMS width and complex
fringe change to the session reference. It shows active warnings and counts
flagged samples. Drag **samples ago** or press **←** and **→** in the TUI
to pause and inspect earlier measurements. The detector and current alerts
stay on the most recent frame. Resume to follow new samples. A change in fringes alone cannot identify a reference fault.

The desktop shows four enlarged orders per family. Press **z** in the
terminal to switch between the detector and the cutouts. Violet crosses mark
predicted orders. Numbers or circles mark measured orders. The center trail
uses detector coordinates with rows increasing down. On dynamic simulations
the cross in the trail marks the injected position and the gold ellipse
shows one standard deviation along each principal axis from repeated
detector simulations at fixed pointing. It excludes atmospheric motion.
Older snapshots can omit these predictions and uncertainties.

The default file is `$XDG_RUNTIME_DIR/pipewireao-satellite-spots/latest.json`,
falling back to `$HOME/.cache/pipewireao-satellite-spots/latest.json`.
To follow another file, enter its path and select **Open** or use **o** and
**Enter** in the TUI. Press **Space** to pause the terminal display and
**Esc** to return. The desktop has a **Pause** button. The local file
reader runs outside rendering, retains one log-scaled preview and at most
120 displayed mean signals per family. A live snapshot older than two seconds
is stale. The file is local to each client host and is never sent over the
browser bridge.

Cyan numbers mark the apodizer orders and amber marks the DM orders. A plus
marks each accepted center. Coordinates are one-based (column, row). The
angle runs from +column toward +row. Check pairing before interpreting phase.
For difference archives, the displayed signal and widths describe the local
fringe envelope. They cannot establish stellar flux.

## Operator-view configuration

A view file defines panels, source bindings, labels, and default layouts. Start
with [the example YAML](config/operator-views.example.yaml) and use the
[configuration reference](docs/gui-guide.md#operator-view-configuration) for
all panel kinds and fields. A configured session label filters the session
picker. The native connection still verifies the selected session's identity.

## Build and test

CI uses Rust 1.100.0 and PipeWireAO SDK 5.0.3 built from the
[public core source](https://github.com/DarrylGamroth/PipeWireAO/commit/b7e9f5c6d214f90b5adac0e939b156e23778c3b2).
Use the [same SDK release](https://github.com/DarrylGamroth/PipeWireAO_jll.jl/releases/tag/PipeWireAO-v5.0.3%2B0)
or build that core revision locally. The native Rust bindings are pinned to
the matching public API. On Debian or Ubuntu, install
`clang`, `libclang-dev`, `libgtk-3-dev`, `libcfitsio-dev`, and `pkg-config`.
Set the [native SDK environment](docs/gui-guide.md#build-and-test) before running
native checks.

```sh
cargo fmt-project --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

The [Julia graph fixtures](scripts/README.md#julia-setup) require Julia 1.13 or
later in the 1.x series. Their dependencies can use compatible patch releases.

For WASM, install the `wasm32-unknown-unknown` Rust target and run the shared
library, production browser, and browser review harness checks.

```sh
rustup target add wasm32-unknown-unknown
cargo fmt --manifest-path browser/Cargo.toml -- --check
cargo fmt --manifest-path tools/browser-review/Cargo.toml -- --check
cargo check-wasm --locked
cargo check-browser-live --locked
cargo check-browser --locked
cargo clippy --locked --manifest-path browser/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
cargo clippy --locked --manifest-path tools/browser-review/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
python3 tools/browser-review/check_dependencies.py
```

The [CI workflow](.github/workflows/ci.yml) runs on pushes and pull requests.
The native workspace must exceed 90% line coverage. The report combines unit
tests with public fixtures for live samples, RTC Status, browser session
switching, and module unload. CI retains `lcov.info` and uploads it to Codecov
using GitHub OIDC. See the [local coverage instructions](tools/module-review/README.md#workspace-coverage)
to run the same gate.

## Documentation

- [GUI reference](docs/gui-guide.md) for launch options, view configuration,
  test fixtures, and transport diagnostics.
- [Development fixtures](scripts/README.md) for Iris video and generated observations.
- [File inspection](docs/IMAGE_INSPECTION.md) and [FITS export](docs/FITS_EXPORT.md).
- [Client interface](docs/CLIENT_INTERFACE.md) and [bridge implementation](docs/BRIDGE_IMPLEMENTATION.md).
- [Development contract](docs/development-contract.md) and [contributor instructions](AGENTS.md).

### Optional inspection for GUI development

Enable the [desktop inspection feature](docs/gui-guide.md#optional-inspection-for-gui-development)
when testing the widget tree with an external inspector.

## License

Project code and documentation are licensed under [MIT](LICENSE). Third-party
code and palette data retain their notices in [vendor/](vendor/),
[tools/wayland-decoration-probe/](tools/wayland-decoration-probe/) and the
[colormap catalog](config/colormaps.example.yaml).
