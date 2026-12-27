# GUI development fixtures

Run these fixtures against a test PipeWireAO core. See the [SDK setup](../docs/gui-guide.md#build-and-test) for the shared library, module and plugin paths.

## Julia setup

The graph fixtures require Julia 1.13 or later in the 1.x series.
[Project.toml](Project.toml) accepts PipeWireAO 0.10.x and
PipeWireAO_jll 5.x. The native SDK and the
[live RTC coverage fixtures](../tools/module-review/README.md#workspace-coverage)
have separate, exact version pins.

From the repository root, add any missing registries once, then instantiate
the scripts environment and run its tests.

```sh
julia --startup-file=no -e 'using Pkg; Pkg.Registry.add("General")'
julia --startup-file=no -e 'using Pkg; Pkg.Registry.add(Pkg.RegistrySpec(url="https://github.com/DarrylGamroth/PackageRegistry.git"))'
julia --startup-file=no --project=scripts -e 'using Pkg; Pkg.instantiate()'
julia --startup-file=no --project=scripts scripts/runtests.jl
```

Git ignores `scripts/Manifest.toml`. A fresh checkout resolves compatible
versions. If Julia warns that the project requirements have changed since
the last resolution, refresh the local manifest from the repository root.

```sh
julia --startup-file=no --project=scripts -e 'using Pkg; Pkg.resolve()'
```

## SPIDERS and focal-plane detector

Use the simulations repository's satellite environment for this fixture.
The SPIDERS diagnostic camera covers 384 × 384 pixels so the four apodizer
orders and four DM orders fit. The other camera uses the unchopped
six-aperture optical example. Both run on CPU and share a private test core.
This fixture runs no RTC controller. It publishes one pair and one science
image per update with a half-second pause between updates. The timestamps
follow the two instrument profiles in model time.

Set `sim` to a checkout of `adaptive-optics-simulations` containing the
prepared SPIDERS optics and `project` to its satellite Julia environment.
See `tools/satellite_spots/README.md` in that checkout for setup with
`focal-plane-sources.tar.gz`. Use a fresh output directory.

```sh
out=$(mktemp -d)
julia --startup-file=no --project="$project" scripts/run_focal_plane_observer.jl "$sim" "$out"
```

Append `--check` to validate three simulated updates and exit without
writing to the standalone monitor. In normal operation wait for **Remote**
and use the same `out` path in another shell with the GUI SDK configured.

```sh
pipewireao-gui --pipewire-remote "$(cat "$out/remote")" --view-config "$out/views.yaml"
```

For a browser use the matching bridge and browser assets.

```sh
pipewireao-bridge --no-auth --listen 127.0.0.1:8080 --assets browser/dist \
  --remote "$(cat "$out/remote")" --view-config "$out/views.yaml"
```

In the browser choose **Connect… → Connect**. For the terminal use

```sh
pipewireao-tui --pipewire-remote "$(cat "$out/remote")" --view-config "$out/views.yaml"
```

Choose **Images → SPIDERS SCC** or **Focal-plane detector** and the matching
analysis panel. Check [Detector layers](../docs/gui-guide.md#focal-plane-detector-layers).
The RTC indicator stays disconnected. The terminal's **F8** monitor reads
the SCC snapshot under `$XDG_RUNTIME_DIR/pipewireao-satellite-spots`.
Run one writer per snapshot directory. Stop the bridge and observer with
Ctrl-C when finished.

## Iris video

Install the [Iris SPA plugin and Iris GenTL](https://github.com/DarrylGamroth/pipewireao-spa-plugin-iris#install).
Use the [PipeWireAO 5.0.0 SDK](https://github.com/DarrylGamroth/PipeWireAO_jll.jl/releases/tag/PipeWireAO-v5.0.0%2B0)
and its bundled queue module. Build the Iris plugin against that same SDK.
A camera needs its own GenTL producer. For software testing, build `iris-test-cti.cti` using the Iris plugin's
[simulator instructions](https://github.com/DarrylGamroth/pipewireao-spa-plugin-iris#simulator-tests).

Copy the SDK's `pipewire.conf` and `client.conf` to a test configuration
directory and put [iris-video-test.conf](iris-video-test.conf) in its
`pipewire.conf.d` directory. Start `pipewire-ao` with `PIPEWIREAO_CONFIG_DIR`
set to that configuration directory and `PIPEWIREAO_RUNTIME_DIR` set to a
fresh directory. Include the Iris plugin directory in
`PIPEWIREAO_SPA_PLUGIN_DIR` alongside the SDK plugins. For the mock CTI, set
`IRIS_FAULT=progressive-pool` in the daemon environment.

In a shell configured for that SDK, select the test socket for the fixture and
GUI. The example uses stream-only acquisition with the simulated producer.

```sh
export PIPEWIREAO_REMOTE="$PIPEWIREAO_RUNTIME_DIR/pipewire-ao-0"
julia --startup-file=no --project=scripts scripts/run_iris_test_graph.jl \
  --remote "$PIPEWIREAO_REMOTE" \
  --producer /path/to/iris-test-cti.cti --acquisition-control stream-only
```

Attach the desktop or browser GUI to the test socket with
[iris-video-source.yaml](../config/iris-video-source.yaml) to display the
capacity-one queue output. For the desktop, run:

```sh
cargo run -- --pipewire-remote "$PIPEWIREAO_REMOTE" \
  --view-config config/iris-video-source.yaml
```

For the browser, pass the same socket with `--remote` and the same view file
with `--view-config` to the [bridge](../browser/README.md). The fixture prints
**Ready** after creating the source and link. Ctrl+C removes both. Stop the
test daemon to retire the queue. Run the script with `--help` for serial,
interface, device and stream selection.
For deployed camera properties and controls, use the
[Iris source configuration guide](https://github.com/DarrylGamroth/pipewireao-spa-plugin-iris#configure-a-source).

## Other fixtures

| Script | Purpose |
| --- | --- |
| [run_egrabber_test_graph.jl](run_egrabber_test_graph.jl) | Publish an eGrabber camera through a capacity-one video queue using the [eGrabber view](../config/egrabber-video-source.yaml). |
| `run_observation_test_graph.jl` | Publish generated video and ndarray frames to exercise observation without camera hardware. |
| `run_pixel_calibration_test_graph.jl` | Attach pixel calibration, frame assembly and a capacity-one ndarray queue to a test source producing `GRAY8`, `GRAY16_LE` or `GRAY16_BE`. Set a positive frame rate and restart acquisition after changing the camera format. The GUI observes `calibrated-pixels-queue-output`. |
| `test_queue_observer.py` | Exercise ndarray queue observation on a private core using the queue project's test peer and the GUI's `native-observation` example. |
| `test-native-registry.sh` | Start a private core and run the native registry tests. CI invokes it with the workspace coverage command. |
| `export_actuator_layout.jl` | Validate and emit an offline actuator layout from an explicit YAML file. |

`run-local-pipewireao-daemon.sh` starts a daemon from a PipeWireAO source
build selected with `PIPEWIREAO_BUILD`. `run-gui.sh` launches the desktop
against an installed SDK. The [GUI reference](../docs/gui-guide.md) describes
the associated settings and view bindings.
