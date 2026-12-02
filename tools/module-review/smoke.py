"""Load and unload the just-built module twice against an isolated PipeWire core."""

import argparse
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
from urllib.request import urlopen

from review import command, line, wait_for_thread_count


def exercise(host, module, directory):
    name = "libpipewire-module-protocol-web"
    (directory / (name + ".so")).symlink_to(module)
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
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="pw-gui-") as temp:
        exercise(args.host.resolve(strict=True), args.module.resolve(strict=True), Path(temp))
    print("Two private-core module load/unload cycles passed")
