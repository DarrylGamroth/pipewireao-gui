"""Playwright canvas workflows against the fixture-only WASM review host.

Paint evidence supplies real glyph bounds, not hidden buttons or state setters.
All interactions use browser mouse/keyboard events. Screenshots remain necessary
for layout review; matching painted text alone is not a visual-quality oracle.
"""

import argparse
import json
from pathlib import Path

from playwright.sync_api import sync_playwright


def painted(page):
    return page.evaluate("JSON.parse(document.getElementById('paint-evidence').textContent || '[]')")


def text_at(page, text, *, side=None):
    # Select actual painted controls after input/animation processing, rather
    # than assuming a software-rendered frame finishes within a fixed delay.
    entry = page.wait_for_function("({text, side, width, height}) => {"
        "const entries = JSON.parse(document.getElementById('paint-evidence').textContent || '[]');"
        "const settings = entries.filter(entry => entry.text === 'Settings' && entry.y > 40).at(-1);"
        "const settingsLeft = settings?.left ?? width;"
        "const settingsTop = settings?.y ?? 0;"
        "return entries.filter(entry => entry.text === text && 0 < entry.y && entry.y < height"
        "&& entry.clip_left <= entry.x && entry.x <= entry.clip_right"
        "&& entry.clip_top <= entry.y && entry.y <= entry.clip_bottom"
        "&& (side !== 'tree' || entry.x < 230)"
        "&& (side !== 'settings' || (entry.x >= settingsLeft && entry.y >= settingsTop))"
        "&& (side !== 'display' || (entry.x < settingsLeft || entry.y < settingsTop))).at(-1); }",
        arg={"text": text, "side": side, **page.viewport_size}, timeout=5000)
    return entry.json_value()


def assert_settings_order(page, *labels):
    rows = [text_at(page, label, side="settings")["y"] for label in labels]
    assert all(before < after for before, after in zip(rows, rows[1:])), dict(zip(labels, rows))


def click(page, text, *, side=None, settled=False):
    entry = text_at(page, text, side=side)
    if settled:
        # A newly expanded section can paint its controls while their bounds
        # are still moving. Clicking that earlier frame can miss the combo.
        stable_frames = 0
        for _ in range(30):
            page.wait_for_timeout(100)
            current = text_at(page, text, side=side)
            stable_frames = stable_frames + 1 if all(
                abs(current[axis] - entry[axis]) < 0.5 for axis in ("x", "y")
            ) else 0
            entry = current
            if stable_frames >= 3:
                break
        else:
            raise AssertionError(f"Painted control did not settle: {text}")
    click_at(page, entry)


def click_at(page, entry, *, delay=0):
    # The next control can be disabled until this click reaches egui. Observe
    # its next painted frame before delivering another input. Arrange observation
    # at pointer release: that frame may finish before mouse.click returns, while
    # earlier background paints must not satisfy the wait.
    page.evaluate("() => {"
        "const state = { observed: false };"
        "state.observer = new MutationObserver(() => {"
        "state.observed = true; state.observer.disconnect(); });"
        "state.arm = () => state.observer.observe("
        "document.getElementById('paint-evidence'), {childList: true});"
        "document.addEventListener('pointerup', state.arm, {once: true, capture: true});"
        "window.__review_paint = state; }")
    try:
        page.mouse.click(entry["x"], entry["y"], delay=delay)
        page.wait_for_function("() => window.__review_paint.observed", timeout=5000)
    finally:
        page.evaluate("() => { window.__review_paint.observer.disconnect();"
            "document.removeEventListener('pointerup', window.__review_paint.arm, true);"
            "delete window.__review_paint; }")
    page.wait_for_timeout(250)


# The navigation TextEdit is the first painted row below Workspace. Its current
# text can be a saved query; use the shelf clip to exclude header controls.
FIND_NAVIGATION_SEARCH = """({expected}) => {
    const entries=JSON.parse(document.getElementById('paint-evidence').textContent||'[]');
    const visible=e=>e.clip_left<=e.x && e.x<=e.clip_right && e.clip_top<=e.y && e.y<=e.clip_bottom;
    const heading=entries.find(e=>e.text==='Workspace' && visible(e));
    if(!heading) return null;
    const field=entries.filter(e=>visible(e) && e.top>=heading.bottom
        && e.x>=heading.clip_left && e.x<=heading.clip_right
        && e.clip_left>=heading.clip_left && e.clip_right<=heading.clip_right)
        .sort((a,b)=>a.top-b.top || a.left-b.left)[0];
    return field && (!expected || field.text===expected) ? field : null;
}"""


def search(page, query):
    entry = page.wait_for_function(FIND_NAVIGATION_SEARCH,
        arg={"expected": ""}, timeout=5000).json_value()
    click_at(page, entry)
    # A closing menu can consume the first outside click. If the post-click
    # paint confirms no TextEdit focus, deliberately focus the field once more.
    focused = page.evaluate("() => JSON.parse(document.getElementById('client-evidence')?.textContent||'{}').text_edit_focused")
    if focused is False:
        entry = page.wait_for_function(FIND_NAVIGATION_SEARCH,
            arg={"expected": ""}, timeout=5000).json_value()
        click_at(page, entry)
    # Live acceptance exposes egui's actual TextEdit focus. Older fixture assets
    # lack that optional evidence; they still use the post-pointer paint above.
    page.wait_for_function("() => {"
        "const evidence=JSON.parse(document.getElementById('client-evidence')?.textContent||'{}');"
        "return !('text_edit_focused' in evidence) || evidence.text_edit_focused; }", timeout=5000)
    page.keyboard.press("Control+a")
    page.keyboard.press("Backspace")
    if query:
        page.keyboard.type(query)
    # The filtered tree follows this TextEdit in the same rendered frame.
    page.wait_for_function(FIND_NAVIGATION_SEARCH,
        arg={"expected": query or "Search panels and bindings"}, timeout=5000)


def details(page, output, name, expected):
    page.mouse.move(page.viewport_size["width"] - 150, 700)
    page.mouse.wheel(0, -2000)
    page.wait_for_timeout(250)
    click(page, "Details", side="settings")
    evidence = {entry["text"] for entry in painted(page)}
    page.screenshot(path=str(output / f"{name}-details.png"))
    for step in range(3):
        page.mouse.move(page.viewport_size["width"] - 150, 700)
        page.mouse.wheel(0, 400)
        page.wait_for_timeout(200)
        evidence.update(entry["text"] for entry in painted(page))
    assert set(expected).issubset(evidence), (name, set(expected) - evidence)
    page.screenshot(path=str(output / f"{name}-details-bottom.png"))
    page.mouse.wheel(0, -2000)
    page.wait_for_timeout(250)
    click(page, "Details", side="settings")


def run(args):
    output = Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    errors = []
    checks = []
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=args.chromium, headless=True,
            args=["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader",
                f"--force-device-scale-factor={args.dpr}"])
        page = browser.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=args.dpr)
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.on("console", lambda message: errors.append(message.text) if message.type == "error" else None)
        page.goto(args.url)
        page.wait_for_function("document.getElementById('paint-evidence')?.textContent?.includes('Workspace')")
        page.wait_for_timeout(500)
        # Chromium's context-only DPR emulation changes devicePixelRatio but
        # not ResizeObserver's device-pixel box. Match the browser launch DPR
        # and assert the real backing size instead of masking a density error.
        assert page.evaluate("document.querySelector('canvas').width") == round(1440 * args.dpr)
        page.screenshot(path=str(output / "startup.png"))
        # The vector chevron uses the same 28 px shelf rail in both states.
        # Locate it from the actual Settings heading and workspace edge;
        # the text-only paint hook cannot expose icon bounds.
        settings = text_at(page, "Settings", side="settings")
        settings_left = settings["left"]
        shelf_y = (settings["top"] + page.viewport_size["height"] - 8) / 2
        page.mouse.click(settings_left - 14, shelf_y)
        page.wait_for_function("!JSON.parse(document.getElementById('paint-evidence').textContent)"
            ".some(entry => entry.text === 'Settings' && entry.y > 40)", timeout=5000)
        page.screenshot(path=str(output / "settings-collapsed.png"))
        page.mouse.click(page.viewport_size["width"] - 22, shelf_y)
        assert abs(text_at(page, "Settings", side="settings")["left"] - settings_left) < 2
        checks.append("close and reopen Settings using the persistent chevron shelf")
        # Resize the workspace-owned divider with actual pointer events, then
        # verify that selecting a sibling pixel view keeps the same geometry.
        settings = text_at(page, "Settings", side="settings")
        divider_x = settings["left"]
        page.mouse.move(divider_x, 300)
        page.mouse.down()
        page.mouse.move(divider_x - 100, 300, steps=10)
        page.mouse.up()
        page.wait_for_timeout(300)
        resized_left = text_at(page, "Settings")["left"]
        assert resized_left < settings["left"] - 70
        search(page, "high-order")
        click(page, "Calibrated pixels", side="tree")
        assert abs(text_at(page, "Settings")["left"] - resized_left) < 2
        page.screenshot(path=str(output / "shared-settings-width.png"))
        checks.append("drag shared Settings divider and preserve width across sibling views")
        # Restore the standard review width before the role-specific matrix.
        page.mouse.move(resized_left, 300)
        page.mouse.down()
        page.mouse.move(divider_x, 300, steps=10)
        page.mouse.up()
        page.wait_for_timeout(300)
        image_settings = ["Viewport", "Colour scale", "Colormap", "Query region", "Measurements"]
        for group, task, expected in [
            ("high-order", "Detector image", ["Node name", "Media name", "layout", "slopes", "flux", "validity"]),
            ("high-order", "Calibrated pixels", ["Node name", "Media name", "layout", "slopes", "flux", "validity"]),
            ("pyramid", "Detector image", ["Node name", "Media name", "layout", "flux"]),
            ("pyramid", "Calibrated pixels", ["Node name", "Media name", "layout", "flux"]),
            ("deformable", "Demanded", ["layout", "demanded", "Preview data"]),
            ("deformable", "Applied", ["layout", "applied", "Preview data"]),
            ("deformable", "Offset", ["layout", "offset", "Preview data"]),
            ("deformable", "Shape control", ["layout", "offset", "Preview data"]),
            ("status", "Correction Controller", ["Configured component", "Live view", "Unimplemented"]),
        ]:
            search(page, group)
            click(page, task, side="tree")
            assert "Settings" in [x["text"] for x in painted(page)]
            if group in ("high-order", "pyramid"):
                tail = ["Histogram"] if task == "Calibrated pixels" else []
                assert_settings_order(page, *image_settings, *tail, "Export", "Metadata")
            elif group == "deformable":
                head = ["Shape contributions"] if task == "Shape control" else []
                assert_settings_order(page, *head, "Display", "Colour scale", "Measurements",
                                      "Export", "Metadata")
            name = f"{group}-{task.lower().replace(' ', '-')}"
            page.screenshot(path=str(output / f"{name}.png"))
            details(page, output, name, expected)
            checks.append(f"open {group}/{task} and inspect role-specific Details")
        checks.append("image and DM Settings follow display, inspection, export and metadata order")
        search(page, "pyramid")
        assert not any(entry["text"] == "Differential signal" for entry in painted(page))
        checks.append("PWFS navigation contains configured images without a differential study")
        click(page, "Detector image", side="tree")
        click(page, "Colour scale", side="settings")
        percentile = text_at(page, "99.99", side="settings")
        page.mouse.dblclick(percentile["x"], percentile["y"])
        # egui switches the DragValue to its browser text-input bridge on a
        # rendered frame. Send keys only after that bridge owns keyboard focus.
        page.wait_for_function("document.activeElement?.tagName === 'INPUT'", timeout=5000)
        page.keyboard.press("Control+a")
        page.keyboard.type("95")
        page.keyboard.press("Enter")
        page.wait_for_function("JSON.parse(document.getElementById('paint-evidence').textContent)"
            ".some(entry => ['95', '95.0', '95.00'].includes(entry.text))", timeout=5000)
        checks.append("edit percentile with browser keyboard without Apply")
        click(page, "Query region", side="settings")
        click(page, "Show region", side="settings")
        click(page, "Measurements", side="settings")
        assert sum(entry["text"] == "Measurements" for entry in painted(page)) == 1
        for pupil in range(1, 5):
            text_at(page, f"Pupil {pupil} flux", side="settings")
        click(page, "Pupil 1 flux", side="settings", settled=True)
        settings_left = text_at(page, "Settings", side="settings")["left"]
        assert not any(entry["text"] == "Pupil 1 flux" and entry["x"] < settings_left
            for entry in painted(page))
        click(page, "Pupil 1 flux", side="settings", settled=True)
        text_at(page, "Pupil 1 flux", side="display")
        checks.append("PWFS choices share one Measurements tree and toggle a pupil flux card")
        click(page, "Whole image", side="settings", settled=True)
        click(page, "Query region", side="settings")
        for statistic in ["Finite samples", "Minimum", "Maximum", "Mean", "Std deviation", "Sum", "RMS"]:
            text_at(page, statistic, side="settings")
        for statistic in ["Finite samples", "Std deviation"]:
            click(page, statistic, side="settings", settled=True)
        text_at(page, "Finite samples", side="display")
        text_at(page, "Std deviation", side="display")
        page.screenshot(path=str(output / "query-statistics.png"))
        checks.append("select shared query-region readout cards")
        click(page, "Metadata", side="settings")
        click(page, "Layers", side="settings")
        click(page, "Details", side="settings")
        page.screenshot(path=str(output / "pyramid-pixel-settings.png"))
        click(page, "Dark theme")
        page.screenshot(path=str(output / "light-theme.png"))
        search(page, "deformable")
        click(page, "Demanded", side="tree")
        text_at(page, "Smooth", side="settings")
        page.screenshot(path=str(output / "dm-actuator-map.png"))
        click(page, "Smooth", side="settings")
        assert not any(entry["text"] in ["Surface height", "Rotation", "Constrain edge", "Actuator overlay"]
            for entry in painted(page))
        page.screenshot(path=str(output / "dm-smoothed-map.png"))
        click(page, "Smooth", side="settings")
        checks.append("toggle cubic B-spline DM smoothing through the real checkbox; no 3D controls")
        click(page, "Measurements", side="settings")
        for measurement in ["Actuators", "RMS", "Minimum", "Maximum", "RMS²"]:
            text_at(page, measurement, side="settings")
        click(page, "Maximum", side="settings", settled=True)
        settings_left = text_at(page, "Settings", side="settings")["left"]
        assert not any(entry["text"] == "Maximum" and entry["x"] < settings_left
            for entry in painted(page))
        click(page, "Maximum", side="settings", settled=True)
        text_at(page, "Maximum", side="display")
        checks.append("DM checkbox list toggles a summary without removing its Settings choice")
        page.screenshot(path=str(output / "light-dm.png"))
        click(page, "Dark theme")
        click(page, "Shape control", side="tree")
        click(page, "Manual actuator offsets", side="settings")
        click(page, "Select actuator", side="settings", settled=True)
        # Select the shared actuator-index entry through the real popup.
        selector = text_at(page, "Select actuator", side="settings")
        actuator = page.wait_for_function("({x,y}) => JSON.parse(document.getElementById('paint-evidence').textContent)"
            ".find(entry => entry.text === '0' && entry.x >= x && entry.y > y)",
            arg={"x": selector["left"], "y": selector["y"]}, timeout=5000).json_value()
        page.mouse.click(actuator["x"], actuator["y"])
        text_at(page, "Offset", side="settings")
        page.screenshot(path=str(output / "manual-actuator.png"))
        click(page, "Manual actuator offsets", side="settings")
        checks.append("select a manual actuator through the preview shape-control combo")
        mode = text_at(page, "M1  Piston", side="settings")
        value = min([entry for entry in painted(page) if entry["text"] == "0.0000"
            and entry["x"] > 1100], key=lambda entry: abs(entry["y"] - mode["y"]))
        page.mouse.dblclick(value["x"], value["y"])
        page.wait_for_function("document.activeElement?.tagName === 'INPUT'", timeout=5000)
        page.keyboard.press("Control+a")
        page.keyboard.type("0.01")
        page.keyboard.press("Enter")
        page.wait_for_timeout(300)
        page.wait_for_function("JSON.parse(document.getElementById('paint-evidence').textContent)"
            ".some(entry => entry.text === '0.0100')", timeout=5000)
        assert not any(entry["text"] == "Submit preview" for entry in painted(page))
        page.screenshot(path=str(output / "shape-edited.png"))
        checks.append("edit automatically applied local preview shape, no submit action or native intents")
        search(page, "pyramid")
        click(page, "Detector image", side="tree")
        page.set_viewport_size({"width": 800, "height": 700})
        page.wait_for_timeout(400)
        page.screenshot(path=str(output / "narrow.png"))
        checks.append("resize production responsive settings at 800x700")
        page.set_viewport_size({"width": 800, "height": 450})
        page.wait_for_timeout(400)
        page.screenshot(path=str(output / "short-query-statistics.png"))
        checks.append("short workspace with bounded query statistics and WFS summaries")
        page.set_viewport_size({"width": 1440, "height": 1000})
        page.wait_for_timeout(300)
        # The visible detector body opens Settings even if its tab title is scrolled out.
        detector = next(entry for entry in painted(page) if entry["text"] == "Preview"
            and 0 < entry["y"] < 140 and 230 < entry["x"] < 700)
        page.mouse.click(detector["x"], detector["y"], button="right")
        page.wait_for_timeout(250)
        page.wait_for_function("JSON.parse(document.getElementById('paint-evidence').textContent).filter(e => e.text === 'Layers').length >= 2")
        page.screenshot(path=str(output / "panel-settings-popup.png"))
        checks.append("right-click opens the full panel settings while retaining the drawer")
        page.keyboard.press("Escape")
        page.wait_for_function("JSON.parse(document.getElementById('paint-evidence').textContent).filter(e => e.text === 'Layers').length === 1")
        # Dock/Undock are vector icons covered by native accessible tests.
        # Reload the disconnected fixture before the science-template review.
        page.reload()
        page.wait_for_function(
            "document.getElementById('paint-evidence')?.textContent?.includes('Workspace')"
        )
        page.wait_for_timeout(500)
        search(page, "")
        click(page, "Science example")
        page.screenshot(path=str(output / "science-template.png"))
        for task in ["Science image", "Corrected PSF", "Uncorrected PSF", "Diffraction-limited reference",
            "Uncompensated pupil OPD", "Residual wavefront (OPD)"]:
            click(page, task, side="tree")
            details(page, output, task.lower().replace(" ", "-"), ["Node name", "Media name"])
            checks.append(f"inspect science-template Details: {task}")
        search(page, "science")
        assert "Science camera" in [x["text"] for x in painted(page)]
        page.screenshot(path=str(output / "science-search.png"))
        checks.append("search YAML science-camera group")
        assert not errors, errors
        browser_version = browser.version
        browser.close()
    (output / "results.json").write_text(json.dumps({"checks": checks, "browser_errors": errors,
        "dpr": args.dpr, "chromium": browser_version,
        "scope": "fixture-only shared renderers; no native or RTC connection"}, indent=2) + "\n")
    print(json.dumps({"checks": len(checks), "browser_errors": errors, "output": str(output)}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", default="http://127.0.0.1:8080")
    parser.add_argument("--chromium", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--dpr", type=float, default=1)
    run(parser.parse_args())
