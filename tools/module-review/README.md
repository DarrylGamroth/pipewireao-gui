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
