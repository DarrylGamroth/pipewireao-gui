"""Playwright review of the fixture-only egui_tiles workspace.

Every action uses a painted control and a real browser pointer/keyboard event.
The host is preview-only; this review does not invoke native or RTC adapters.
"""

import argparse
import json
from pathlib import Path

from playwright.sync_api import sync_playwright

from review import click, painted, search, text_at


def visible_tab(page, title):
    """Find a painted tab title in the main workspace, not the navigation tree."""
    entry = page.wait_for_function(
        "({title, width}) => JSON.parse(document.getElementById('paint-evidence').textContent || '[]')"
        ".filter(entry => entry.text === title && 230 < entry.left && entry.left < width - 350"
        " && 0 < entry.top && entry.top < 140).sort((a, b) => a.top - b.top)[0]",
        arg={"title": title, "width": page.viewport_size["width"]},
        timeout=5000,
    )
    entry = entry.json_value()
    # The paint hook reports a galley's full bounds even when the scrollable
    # tab strip clips its right side. Its center can sit underneath the scroll
    # buttons. Use the visible leading glyphs, not that unclipped center.
    entry["x"] = entry["left"] + min(5, (entry["right"] - entry["left"]) / 2)
    return entry


def run(args):
    output = Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    errors = []
    checks = []
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            executable_path=args.chromium,
            headless=True,
            args=[
                "--use-gl=angle",
                "--use-angle=swiftshader",
                "--enable-unsafe-swiftshader",
                f"--force-device-scale-factor={args.dpr}",
            ],
        )
        page = browser.new_page(
            viewport={"width": 1440, "height": 1000},
            device_scale_factor=args.dpr,
        )
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.on(
            "console",
            lambda message: errors.append(message.text)
            if message.type == "error"
            else None,
        )
        page.goto(args.url)
        page.wait_for_function(
            "document.getElementById('paint-evidence')?.textContent?.includes('Workspace')"
        )
        page.wait_for_timeout(500)
        assert page.evaluate("document.querySelector('canvas').width") == round(
            1440 * args.dpr
        )
        page.screenshot(path=str(output / "tiles-initial-grid.png"))
        checks.append("start the production tiles workspace with its pixel/DM grid")

        search(page, "high-order")
        click(page, "Calibrated pixels", side="tree")
        text_at(page, "Calibrated pixels", side="settings")
        page.screenshot(path=str(output / "calibrated-pixels-grid.png"))
        checks.append("find and select calibrated SHWFS pixels through Workspace search")

        click(page, "Subaperture flux", side="settings")
        page.screenshot(path=str(output / "calibrated-flux-toggle.png"))
        checks.append("toggle the existing Subaperture flux Settings checkbox by pointer")

        tab = visible_tab(page, "Calibrated pixels")
        page.mouse.click(tab["x"], tab["y"], button="right")
        # Tabs now open the panel's full Settings popup. Undock remains an
        # icon-only toolbar action, covered by native accessible-widget tests.
        # The foreground popup paints after the docked Settings shelf.
        text_at(page, "Subaperture flux")
        page.screenshot(path=str(output / "calibrated-pixels-popup.png"))
        checks.append("open calibrated pixels Settings through its real tab context menu")

        click(page, "Subaperture flux")
        page.screenshot(path=str(output / "popup-local-flux-toggle.png"))
        checks.append("toggle Subaperture flux in the panel Settings popup")

        # Dock/Undock are vector icons. Their accessible actions, ordering and
        # round trip are covered by native kittest; the paint hook exposes text.
        page.reload()
        page.wait_for_function(
            "document.getElementById('paint-evidence')?.textContent?.includes('Workspace')"
        )
        page.wait_for_timeout(500)

        # The host's read-only paint evidence exposes rendered text bounds, not
        # geometry for icon-only eye buttons. Keep eye hide/show in the native
        # egui_kittest workflow instead of guessing coordinates in this canvas.
        search(page, "deformable")
        click(page, "Demanded", side="tree")
        page.screenshot(path=str(output / "dm-demanded-display.png"))
        checks.append("select and capture the existing demanded DM display panel")

        click(page, "Shape control", side="tree")
        click(page, "Manual actuator offsets", side="settings")
        page.wait_for_function(
            "JSON.parse(document.getElementById('paint-evidence').textContent || '[]')"
            ".some(entry => entry.text === 'Select actuator')",
            timeout=5000,
        )
        page.screenshot(path=str(output / "dm-shape-control-options.png"))
        checks.append("inspect existing preview shape-control options without submitting")

        assert not errors, errors
        browser_version = browser.version
        browser.close()

    results = {
        "checks": checks,
        "deferred": [
            "Detachment, Dock/Undock and workspace eye hide/show are covered by native accessible-widget tests; "
            "the browser paint hook does not expose vector-icon geometry."
        ],
        "browser_errors": errors,
        "dpr": args.dpr,
        "chromium": browser_version,
        "scope": "fixture-only production preview renderers; no native or RTC connection",
    }
    (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps({"checks": len(checks), "browser_errors": errors, "output": str(output)}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", default="http://127.0.0.1:8080")
    parser.add_argument("--chromium", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--dpr", type=int, choices=[1, 2], default=1)
    run(parser.parse_args())
