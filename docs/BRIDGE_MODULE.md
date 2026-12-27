# WebSocket bridge module

## Trying the module

The loadable entry point and its PipeWire callbacks live in
[`modules/bridge/src/`](../modules/bridge/src/). The HTTP and WebSocket server
lives in [`crates/bridge`](../crates/bridge/), alongside the
[standalone launcher](../crates/bridge/src/bin/pipewireao-bridge/).
The server signals a PipeWire loop event after its runtime exits. The destroy
hook joins the worker before removing the event source.

Build with `cargo build --manifest-path modules/bridge/Cargo.toml` and the same
native SDK environment as the standalone bridge. Cargo emits
`libpipewire_module_protocol_web.so`; place a copy in a private module directory
with PipeWire's conventional name `libpipewire-module-protocol-web.so`. Add that
directory to `PIPEWIREAO_MODULE_DIR` alongside the SDK module directory. A local
host calls `pw_context_load_module` with the name
`libpipewire-module-protocol-web` and an argument string such as:

```text
{
    server.address = [ "tcp:127.0.0.1:8080" ]
    remote.name = "/absolute/path/to/private/pipewire-socket"
    auth.mode = none
    assets.path = "/absolute/path/to/browser/dist"
    view.config = "/absolute/path/to/operator-views.yaml"
    rtc.allow-controls = true
}
```

Save these arguments in `bridge.conf` to run the standalone host. The file
contains the listener, authentication and capability settings. Use
`--config` on its own for this launch.

```sh
pipewireao-bridge --config bridge.conf
```

The same name/args fit the standard `context.modules` configuration of a
separate host. The standalone host owns a PipeWireAO-rs `LocalModule` in
its own context. SIGINT and SIGTERM stop the loop and the owner unloads the
module before the context is released. If the module retires first, the
`on_free` callback stops the loop after the destroy hooks have run and the
host reports an unexpected shutdown. The remote daemon stays independent.
The local developer host and opt-in Playwright workflow are in
[`tools/module-review/README.md`](../tools/module-review/README.md).

Remote shutdown synchronization now waits at most two seconds before normal
local owner destruction. Native callback quiescence and thread joins still
complete before module destruction returns; no worker is detached. The deadline
bounds waiting for remote replies, not a malfunctioning local callback. A remote
may retain its objects until it resumes and processes connection loss. Avoid
observing the loading context itself: normal operation assumes an independent
remote whose event loop continues running.
