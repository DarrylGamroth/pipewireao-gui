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

## Operator-view configuration

A view file defines panels, source bindings, labels, and default layouts. Start
with [the example YAML](config/operator-views.example.yaml) and use the
[configuration reference](docs/gui-guide.md#operator-view-configuration) for
all panel kinds and fields. A configured session label filters the session
picker. The native connection still verifies the selected session's identity.

## Build and test

CI uses Rust 1.100.0 and the published PipeWireAO SDK 4.0.2 built from the
[public core source](https://github.com/DarrylGamroth/PipeWireAO/commit/156daf39e1ecfab590d045c6b6672acdbed3f49f).
Use the [same SDK release](https://github.com/DarrylGamroth/PipeWireAO_jll.jl/releases/tag/PipeWireAO-v4.0.2%2B0)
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
