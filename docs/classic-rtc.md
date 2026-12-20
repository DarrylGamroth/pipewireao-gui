# Classic on rtc

From the GUI checkout on `rtc`, run the following as the login user.

```bash
./scripts/classic/deploy
```

This installs Classic if absent, configures the two systemd user services and
checks HTTP readiness. Repeating the command reuses the installed RTC and
restarts the browser bridge. Existing browser preferences are preserved
except for the generated asset and view paths.

## Operator checks

```bash
systemctl --user status pipewireao-session@classic-wfs classic-browser
journalctl --user -u pipewireao-session@classic-wfs -u classic-browser -n 50
~/.local/bin/classic-tui
```

Press F4 and Enter to attach to revolt-classic. Check the reported state
before using S to start acquisition. Starting the service leaves acquisition
ready for operator action. Use q to leave the TUI. The services continue.
Use `~/.local/bin/classic-start` to start both services and open a foreground
TUI from a terminal. Stop them with
`systemctl --user stop pipewireao-session@classic-wfs`.

On the existing host, open Classic at the LAN address configured in
`~/.config/pipewireao/classic-browser.json` on port 8081. Confirm live
session discovery and advancing simulator frames. Anyone with access to
this HTTP listener can observe and control the simulator without a token.
Keep the listener confined to the trusted network.

A fresh install defaults to [local observation](http://127.0.0.1:8081).
To reproduce the existing LAN setup, provision the reviewed browser JSON from
the host before deployment. Check `server.address` and `server.origin` against
the target address. Plain HTTP on the LAN and RTC commands require explicit
`server.allow-insecure-network` and `rtc.allow-controls` settings. The deploy
command preserves those choices and sets the asset and view paths.
It refuses to replace a different RTC service template in the user unit directory.

## Installation inputs and layout

This is a site deployment of prepared software. It requires the local Julia
1.13.5 installation and package depot, the x86-64 AVX-512 PipeWireAO 4.0.13
artifact, jq, curl, flock and a systemd user session. The host profile selects
CPU simulation on CPUs 8–11. The running user manager needs hard limits of
95 for RTPRIO and 4 GiB for MEMLOCK. The persistent system drop-in is
`/etc/systemd/system/user@1000.service.d/90-pipewireao-limits.conf`.

| Location | Contents |
| --- | --- |
| `~/.local/bin` | Classic launchers, TUI and bridge |
| `~/.local/lib/pipewireao` | Julia depot, web module and native build SDK |
| `~/.local/share/pipewireao` | Browser assets, instrument source, pinned site project and installed classic-wfs |
| `~/.config/pipewireao` | CPU profile and browser configuration |
| `~/.config/systemd/user` | RTC unit link, depot override and browser unit |
| `~/.local/state/pipewireao` | Deployment lock and installation diagnostics |
| `$XDG_RUNTIME_DIR/pipewireao-session-classic-wfs` | Per-invocation launch record and sockets |

For a fresh installation on a matching host, supply a trusted input tree with
`./scripts/classic/deploy /path/to/inputs`. Assemble it from the above
installation by copying `source`, `site` and `browser` from the data directory,
`modules`, `sdk`, `depot/packages` and `depot/artifacts` from the library
directory and the two `bin/pipewireao-{bridge,tui}` executables, retaining
these relative paths. The seed step refuses to replace existing inputs.
The host must have the same network address and CPU placement or a reviewed
site configuration. Git alone does not supply the prepared inputs.

Use the Classic graph from adaptive-optics-simulations revision `3e36e2f`
with RTC `1abc12fe` and simulator integration `e96f69e`. The installer loads
the HIL extension before exporting the graph. Never relocate an installed
application by copying its activation file. The installer binds it to local
file identities. For a changed host profile or pinned environment, stop the
session and move the existing classic-wfs directory aside before installing.
Keep recovery inputs until the replacement passes the checks above.

### Verification on rtc

The migration used GUI revision `6d3143d` with the workstation's existing
edits, Julia 1.13.5 and Classic on CPU. The direct TUI attached and started
acquisition with 20 owned links. A second deployment with the old directory
unavailable preserved the running controller. HTTP and the session WebSocket
returned the application and a Ready event from the workstation.

The pinned Julia manifests retain historical local registry URLs. Julia may
warn during preparation that it cannot clone LocalTelemetry. The installed
package sources were present in the depot. Preserve those packages and the
site project for repeat installations. Do not edit the sealed manifests.
