"""Exercise an instrumented module, native adapter and two real browser clients."""

import argparse
from contextlib import ExitStack
import importlib.util
from pathlib import Path
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import uuid

from playwright.sync_api import TimeoutError as BrowserTimeout, sync_playwright

from review import command, line, wait_for_thread_count

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PROJECT = HERE / "fixture"
OBSERVATION = ROOT / "scripts/run_observation_test_graph.jl"
MODULE = "libpipewire-module-protocol-web"

sys.path.insert(0, str(HERE.parent / "browser-review"))
from live_review import wait_state

# Both review directories have a review.py. Reuse the browser canvas controls
# under their own module name while keeping the module host helpers imported.
spec = importlib.util.spec_from_file_location("canvas_review", HERE.parent / "browser-review/review.py")
canvas = importlib.util.module_from_spec(spec)
spec.loader.exec_module(canvas)


VIEWS = """schema_version: 11
session: {label: gui-coverage}
view:
- id: video
  kind: video_source
  title: Fixture video
  source: {node_name: gui-observation-video-queue-output, media_name: raw-video-frame}
  egui: {open_on_start: true}
- id: ndarray
  kind: ndarray
  title: Fixture ndarray
  source: {node_name: gui-observation-ndarray-queue-output, media_name: raw-detector-pixels}
  egui: {open_on_start: true}
"""


def workspace():
    # Put both samples on screen regardless of viewport/docking history.
    tabs = [{"View": name} for name in ("video", "ndarray")]
    return {
        "schema_version": 8, "view_kinds": {"video": "video_source", "ndarray": "ndarray"},
        "update_rate_millis": 33, "show_source_control_tooltips": True,
        "settings_layout": {"preferred_width": 320, "collapsed": False},
        "tiles": {
            "selected": tabs[0],
            "panels": [{"tab": tab, "visible": True, "detached": False, "window_rect": None}
                       for tab in tabs],
            "tree": {
                "id": 14717, "root": 5, "height": None, "width": None,
                "tiles": {"next_tile_id": 6, "invisible": [], "tiles": {
                    "1": {"Pane": tabs[0]}, "2": {"Pane": tabs[1]},
                    "3": {"Container": {"Tabs": {"children": [1], "active": 1}}},
                    "4": {"Container": {"Tabs": {"children": [2], "active": 2}}},
                    "5": {"Container": {"Grid": {"children": [3, 4], "layout": {"Columns": 2},
                                                 "col_shares": [], "row_shares": []}}},
                }},
            },
        },
    }


def click(page, label):
    canvas.click(page, label, settled=True)


def session_menu(page):
    if page.evaluate("""JSON.parse(document.getElementById('paint-evidence').textContent)
            .some(row => row.text === 'Connection')"""):
        return
    entry = page.wait_for_function("""() => {
        const rows = JSON.parse(document.getElementById('paint-evidence').textContent);
        return rows.find(row => ['Connect…', 'Connection…', 'Reconnect…'].includes(row.text)
            && row.y < 40 && row.clip_left <= row.x && row.x <= row.clip_right);
    }""").json_value()
    canvas.click_at(page, entry)
    canvas.text_at(page, "Connection")


def live_images(page, after_generation=0):
    try:
        return wait_state(page, f"""state.generation > {after_generation} && state.status === 'Connected'
            && state.views?.filter(view => ['video','ndarray'].includes(view.id)
                && view.status === 'Data available').length === 2
            && state.frames?.some(frame => frame.shape[0] === 32 && frame.shape[1] === 24)
            && state""", timeout=35_000)
    except BrowserTimeout as error:
        evidence = page.locator("#client-evidence").text_content()
        raise AssertionError(f"Live samples unavailable. Browser state: {evidence}") from error


def session_reply(payload):
    # Session POD begins with generation and correlation Longs, then JSON.
    if not isinstance(payload, bytes):
        return {}
    length = struct.unpack_from("<I", payload, 40)[0]
    return json.loads(payload[48:47 + length])


def select_session(page, session_socket, label, session_id):
    previous = live_images(page)
    session_menu(page)
    with session_socket.expect_event("framereceived", lambda data: session_reply(data).get("event") == "Selected") as reply:
        click(page, label)
    assert (session_reply(reply.value)["selection"]["session"] or {}).get("session_id") == session_id
    # Leave this client on its new observation connection before it becomes
    # the witness for the other browser's switch.
    live_images(page, after_generation=previous["generation"])


def switch_sessions(page, peer, session_id, session_socket):
    other = live_images(peer)
    session_menu(page)
    # The initial catalogue refresh must finish before the manual action.
    canvas.text_at(page, "PipeWire only · Configured PipeWire remote")
    with session_socket.expect_event("framereceived", lambda data: session_reply(data).get("event") == "Choices"):
        click(page, "Refresh")
    # A reply can reach Playwright before egui has repainted the enabled picker.
    page.wait_for_timeout(300)
    select_session(page, session_socket, "Connect", session_id)
    wait_state(page, f"state.rtc?.selected_uuid === {json.dumps(session_id)} && state.rtc?.fresh_status")
    select_session(page, session_socket, "PipeWire only · Configured PipeWire remote", None)
    later = live_images(peer)
    assert later["generation"] == other["generation"], "switch reconnected the other browser"
    assert later["frames"][0]["revision"] > other["frames"][0]["revision"]


def fits_file(path):
    cards = ["SIMPLE  =                    T", "BITPIX  =                   16",
             "NAXIS   =                    2", "NAXIS1  =                    3",
             "NAXIS2  =                    2", "END"]
    header = "".join(card.ljust(80) for card in cards).ljust(2880).encode("ascii")
    values = struct.pack(">6h", 1, 2, 3, 4, 5, 6)
    path.write_bytes(header + values.ljust(2880, b"\0"))
    return path


def inspect_file(page, path):
    click(page, "File")
    with page.expect_file_chooser() as chooser:
        click(page, "Open FITS…")
    chooser.value.set_files(path)
    page.wait_for_function(
        """name => JSON.parse(document.getElementById('paint-evidence').textContent)
            .some(row => row.text === name)""", arg=path.name,
    )
    page.wait_for_function(
        """() => JSON.parse(document.getElementById('paint-evidence').textContent)
            .some(row => row.text === 'Finite samples')""",
    )


def stop(process):
    if process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=6)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=6)


def close_source(source):
    source.stdin.close()
    source.wait(timeout=6)


def child(stack, args, env, *, stdin=None, stdout=None):
    process = subprocess.Popen(args, cwd=ROOT, env=env, stdin=stdin, stdout=stdout, text=True)
    stack.callback(stop, process)
    return process


def native_test(env, name):
    subprocess.run(
        ["cargo", "test", "--locked", "--workspace", "--lib", "--", name, "--ignored"],
        cwd=ROOT, env=env, check=True, timeout=240,
    )


def exercise(args, directory, stack):
    # The checked-in lock supplies transitive versions. Resolve the exact RTC
    # and SDK pins in a private copy so local fixture edits stay untouched.
    project = directory / "fixture"
    project.mkdir()
    for name in ("Project.toml", "Manifest.toml"):
        shutil.copyfile(PROJECT / name, project / name)
    julia = ["julia", "--startup-file=no", "--threads=1", f"--project={project}"]
    subprocess.run(julia + ["-e", """
        using Pkg
        Pkg.update(["PipeWireAORTC", "PipeWireAO_jll"];
                   preserve=Pkg.PRESERVE_ALL, update_registry=false)
        Pkg.instantiate(; update_registry=false)
    """], check=True)

    sdk = args.sdk
    config = directory / "config"
    (config / "pipewire.conf.d").mkdir(parents=True)
    for name in ("pipewire.conf", "client.conf"):
        shutil.copyfile(sdk / "share/pipewire-ao" / name, config / name)
    (config / "pipewire.conf.d" / "90-fixtures.conf").write_text("""
context.properties = {
    support.dbus = false
    context.data-loops = [
      { loop.name = ordinary loop.class = data.rt loop.idle = eventfd }
    ]
}
context.spa-libs = { api.fits.* = fits/libspa-fits }
""")
    remote = directory / "pipewire-ao-0"
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk / "lib"),
               PIPEWIREAO_CONFIG_DIR=str(config), PIPEWIREAO_REMOTE=str(remote),
               XDG_CONFIG_HOME=str(config), XDG_RUNTIME_DIR=str(directory),
               PIPEWIRE_RUNTIME_DIR=str(directory), PIPEWIREAO_RUNTIME_DIR=str(directory),
               PIPEWIREAO_SPA_PLUGIN_DIR=str(sdk / "lib/spa-ao-0.2"),
               PIPEWIREAO_MODULE_DIR=str(sdk / "lib/pipewire-ao-0.3"),
               PIPEWIREAO_DLCLOSE="true", PIPEWIREAO_GUI_TEST_INSTALLED_PLUGINS="1",
               JULIA_LOAD_PATH=f"{project}:@stdlib", OPENBLAS_NUM_THREADS="1")
    env.pop("PIPEWIRE_REMOTE", None)
    core = child(stack, [sdk / "bin/pipewire-ao"], env)
    deadline = time.monotonic() + 10
    while not remote.is_socket():
        assert core.poll() is None and time.monotonic() < deadline, "fixture core socket unavailable"
        time.sleep(0.025)

    native_test(env, "native_observation_lifecycle")
    source = child(stack, julia + [OBSERVATION, "--installed-plugins", "--width", "32",
                                   "--height", "24", "--rate", "30/1"],
                   env, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    stack.callback(close_source, source)
    assert line(source, timeout=180).startswith("Ready:")
    session_id = str(uuid.uuid4())
    rtc = child(stack, julia + [HERE / "fixture/rtc.jl", remote, str(core.pid),
                                directory / "rtc.conf", session_id], env, stdout=subprocess.PIPE)
    assert line(rtc, timeout=240) == "RTC ready"
    native_test(dict(env, PIPEWIREAO_GUI_NATIVE_SESSION_UUID=session_id),
                "native_session_selection_and_read_only_status")

    view = directory / "views.yaml"
    view.write_text(VIEWS)
    (directory / f"{MODULE}.so").symlink_to(args.module)
    env["PIPEWIREAO_MODULE_DIR"] = f"{directory}:{env['PIPEWIREAO_MODULE_DIR']}"
    options = (f'auth.mode=none server.address=[ "tcp:127.0.0.1:0" ] remote.name="{remote}" '
               f'assets.path="{args.assets}" view.config="{view}" rtc.allow-controls=true')
    host = child(stack, [args.host, MODULE, options], env,
                 stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    assert line(host) == "HOST_READY"
    threads = len(list(Path(f"/proc/{host.pid}/task").iterdir()))
    loaded = command(host, "load")
    assert loaded.startswith("LOADED tcp:127.0.0.1:"), loaded
    port = int(loaded.rsplit(":", 1)[1])

    pw = stack.enter_context(sync_playwright())
    pages = []
    sessions = []
    for _ in range(2):
        browser = pw.chromium.launch(args=["--use-gl=angle", "--use-angle=swiftshader",
                                          "--enable-unsafe-swiftshader"])
        stack.callback(browser.close)
        page = browser.new_page(viewport={"width": 1150, "height": 800})
        page.add_init_script("localStorage.setItem('pipewireao-gui-workspace', "
                             + json.dumps(json.dumps(workspace())) + ");")
        page.goto(f"http://127.0.0.1:{port}/")
        page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60_000)
        with page.expect_event("websocket", lambda ws: ws.url.endswith("/sessions"),
                               timeout=35_000) as discovery:
            session_menu(page)
            click(page, "Connect")
        live_images(page)
        pages.append(page)
        sessions.append(discovery.value)
    for index, page in enumerate(pages):
        switch_sessions(page, pages[1-index], session_id, sessions[index])
    inspect_file(pages[0], fits_file(directory / "inspection.fits"))
    for page in pages:
        session_menu(page)
        click(page, "Disconnect")
        wait_state(page, "state.status === 'Disconnected'")
    assert command(host, "unload") == "UNLOADED"
    wait_for_thread_count(host, threads, timeout=3)
    with socket.socket() as probe:
        assert probe.connect_ex(("127.0.0.1", port)) != 0
    host.stdin.write("quit\n")
    host.stdin.flush()
    assert host.wait(timeout=5) == 0
    print("Native lifecycle, RTC Status, browser streams and switching, and module unload passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("sdk", "host", "module", "assets"):
        parser.add_argument(name, type=lambda value: Path(value).resolve(strict=True))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="gui-live-") as runtime, ExitStack() as stack:
        exercise(args, Path(runtime), stack)
