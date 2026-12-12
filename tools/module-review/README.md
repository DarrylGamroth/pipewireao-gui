# Bridge module lifetime test

The CI smoke test launches a private PipeWire core and loads and unloads the
bridge twice. It checks listener closure, advertised capabilities and cleanup
of the local host's threads. Use the same PipeWireAO SDK environment as
[the build instructions](../../README.md#build-and-test), with the SDK
`bin` directory on `PATH`.

```sh
cargo build --locked -p pipewireao-module-protocol-web
cc tools/module-review/host.c $(pkg-config --cflags --libs libpipewire-ao-0.3) -o /tmp/gui-module-host
python3 tools/module-review/smoke.py /tmp/gui-module-host target/debug/libpipewire_module_protocol_web.so
```

For module arguments and standalone hosting, see [the bridge module
guide](../../docs/BRIDGE_MODULE.md#trying-the-module).

## Workspace coverage

The coverage gate uses a private core, generated FITS data, and the public
RTC package. It checks native video and ndarray observation, read-only RTC
Status, two browser clients switching sessions, and bridge unload. The FITS
plugin, queue module, and fixture SDK are pinned by the installer. The fixture
uses loopback ports and creates its own discovery directory.

The live test copies the Julia fixture project and manifest to its temporary
directory. It resolves the exact PipeWireAORTC and PipeWireAO_jll versions
from the project and preserves the other registry package versions. Bundled
libraries follow the Julia installation. Keep the installer’s SDK download
and checksum aligned with the PipeWireAO_jll pin.
The Status fixture does not require AdaptiveOpticsSim.

From the repository root, keep the usual native build SDK environment active.
Install Meson, Ninja, Julia 1.13, cargo-llvm-cov 0.9.1, and Playwright 1.64.0
with Chromium. Build the browser with its `review` feature.

```sh
scratch=$(mktemp -d)
export CARGO_TARGET_DIR="$scratch/target"
export CARGO_LLVM_COV_TARGET_DIR="$CARGO_TARGET_DIR"
tools/module-review/install-fixtures.sh "$scratch/fixtures"
julia --startup-file=no -e 'using Pkg; Pkg.Registry.add("General"); Pkg.Registry.add(Pkg.RegistrySpec(url="https://github.com/DarrylGamroth/PackageRegistry.git"))'
(cd browser && trunk build --locked --release --features review --dist "$scratch/browser")
scripts/test-native-coverage.sh "$scratch/fixtures/sdk" "$scratch/browser" "$scratch/lcov.info"
rm -r -- "$scratch"
```

The runner enforces 90.01% line coverage across the Rust workspace and writes
the passing LCOV report. The separate browser CI job checks the WASM host.
