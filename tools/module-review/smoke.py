"""Check module lifetime and standalone shutdown on an isolated PipeWire core."""

import argparse
import json
import os
import signal
import socket
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.request import urlopen

from review import command, line, wait_for_thread_count


def check_standalone(bridge, env, port):
    usage = subprocess.run([bridge, "--help"], env=env, check=True, text=True,
                           capture_output=True, timeout=5)
    assert "Usage: pipewireao-bridge" in usage.stdout
    # Reuse the port released by the module host. Wait for a real HTTP reply
    # before signalling the process so startup cannot race this check.
    address = f"127.0.0.1:{port}"
    for stop in (signal.SIGINT, signal.SIGTERM):
        proc = subprocess.Popen([bridge, "--no-auth", "--listen", address,
                                 "--remote", "review-core"], env=env)
        try:
            deadline = time.monotonic() + 10
            while True:
                try:
                    with urlopen(f"http://{address}/backend-capabilities", timeout=2) as response:
                        assert json.load(response)["rtc_controls"] is False
                    break
                except OSError:
                    if proc.poll() is not None or time.monotonic() >= deadline:
                        raise
                    time.sleep(0.05)
            proc.send_signal(stop)
            assert proc.wait(timeout=5) == 0
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()


def check_retirement(bridge, env, library, fixture):
    # Only the temporary module symlink is exchanged. A new host loads
    # the test module, which returns success and schedules its own removal.
    library.unlink()
    library.symlink_to(fixture)
    result = subprocess.run([bridge, "--no-auth", "--remote", "review-core"],
                            env=env, text=True, capture_output=True, timeout=5)
    assert result.returncode == 1, result
    assert "bridge module stopped unexpectedly" in result.stderr, result


def exercise(host, module, directory, bridge=None, retiring_module=None):
    name = "libpipewire-module-protocol-web"
    library = directory / (name + ".so")
    library.symlink_to(module)
    env = dict(os.environ, XDG_RUNTIME_DIR=str(directory), PIPEWIREAO_RUNTIME_DIR=str(directory),
               PIPEWIREAO_MODULE_DIR=f"{directory}:{os.environ['PIPEWIREAO_MODULE_DIR']}",
               PIPEWIREAO_DLCLOSE="true", PIPEWIREAO_REMOTE="")
    # Only the native protocol is needed. Avoid device discovery and local drop-ins.
    config = directory / "private.conf"
    config.write_text("""context.properties = { core.daemon = true core.name = review-core }
context.modules = [ { name = libpipewire-module-protocol-native } ]
""")
    remote = directory / "review-core"
    core = subprocess.Popen(["pipewire-ao", "-c", str(config)], env=env)
    try:
        deadline = time.monotonic() + 10
        while not remote.is_socket():
            if core.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError("private core did not publish its socket")
            time.sleep(0.05)
        # The stock daemon and PipeWireAO can have different runtime directories.
        env["PIPEWIRE_RUNTIME_DIR"] = str(directory / "stock-pipewire")
        properties = 'auth.mode=none server.address=[ "tcp:127.0.0.1:0" ] remote.name=review-core'
        proc = subprocess.Popen([host, name, properties], env=env, stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, text=True)
        try:
            assert line(proc) == "HOST_READY"
            threads = len(list(Path(f"/proc/{proc.pid}/task").iterdir()))
            for _ in range(2):
                loaded = command(proc, "load")
                assert loaded.startswith("LOADED tcp:127.0.0.1:"), loaded
                assert str(module) in Path(f"/proc/{proc.pid}/maps").read_text()
                port = int(loaded.rsplit(":", 1)[1])
                with urlopen(f"http://127.0.0.1:{port}/backend-capabilities", timeout=3) as response:
                    assert json.load(response)["rtc_controls"] is False
                assert command(proc, "unload") == "UNLOADED"
                wait_for_thread_count(proc, threads)
                with socket.socket() as probe:
                    probe.settimeout(2)
                    assert probe.connect_ex(("127.0.0.1", port)) != 0
            proc.stdin.write("quit\n")
            proc.stdin.flush()
            assert proc.wait(timeout=5) == 0
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        if bridge is not None:
            check_standalone(bridge, env, port)
            # Token mode without a token file must fail during module load.
            failed = subprocess.run([bridge, "--remote", "review-core"], env=env,
                                    text=True, capture_output=True, timeout=5)
            assert failed.returncode == 1, failed
            assert "cannot load libpipewire-module-protocol-web" in failed.stderr, failed
            if retiring_module is not None:
                check_retirement(bridge, env, library, retiring_module)
    finally:
        core.terminate()
        try:
            core.wait(timeout=5)
        except subprocess.TimeoutExpired:
            core.kill()
            core.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("module", type=Path)
    parser.add_argument("--bridge", type=Path, help="also exercise standalone signal shutdown")
    parser.add_argument("--retiring-module", type=Path, help="module that schedules its own destruction")
    args = parser.parse_args()
    if args.retiring_module and not args.bridge:
        parser.error("--retiring-module requires --bridge")
    with tempfile.TemporaryDirectory(prefix="pw-gui-") as temp:
        exercise(args.host.resolve(strict=True), args.module.resolve(strict=True), Path(temp),
                 args.bridge.resolve(strict=True) if args.bridge else None,
                 args.retiring_module.resolve(strict=True) if args.retiring_module else None)
    print("Two private-core module load/unload cycles passed")
    if args.bridge:
        print("Standalone signal shutdown and module load failure checks passed")
    if args.retiring_module:
        print("Standalone module retirement check passed")
