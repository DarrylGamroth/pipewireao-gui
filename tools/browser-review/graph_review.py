"""Chromium runtime layout checks for the disconnected production graph fixture."""

import argparse
import json
from pathlib import Path

from playwright.sync_api import sync_playwright

from review import assert_settings_order, click, painted, search, text_at


def require_text(page, text):
    entries = painted(page)
    assert any(entry["text"] == text for entry in entries), (text, [x["text"] for x in entries])
    assert not any(entry["text"] == "Graph layout unavailable" for entry in entries)


def run(args):
    output = Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    errors = []
    checks = []
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            executable_path=args.chromium,
            headless=True,
            args=["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader",
                  f"--force-device-scale-factor={args.dpr}"],
        )
        page = browser.new_page(
            viewport={"width": 1440, "height": 1000}, device_scale_factor=args.dpr
        )
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.on("console", lambda message: errors.append(message.text)
                if message.type == "error" else None)
        page.goto(args.url)
        page.wait_for_function(
            "document.getElementById('paint-evidence')?.textContent?.includes('Workspace')"
        )
        page.wait_for_timeout(500)
        assert page.evaluate("document.querySelector('canvas').width") == round(1440 * args.dpr)

        click(page, "Graph fixture")
        search(page, "Graph")
        click(page, "Graph", side="tree")
        assert_settings_order(page, "Display", "Node details")
        for label in ["fixture-wavefront", "fixture-estimator", "fixture-controller",
                      "wavefront_out", "feedback_in", "command_out", "unused_in",
                      "5 of 5 nodes · 5 of 5 links"]:
            require_text(page, label)
        page.screenshot(path=str(output / "scientific-flow.png"))
        checks.append("open Graph and render fixture flow labels, feedback ports, unused port and counts")

        click(page, "Connected ports only", side="settings")
        assert not any(entry["text"] == "unused_in" for entry in painted(page))
        require_text(page, "5 of 5 nodes · 5 of 5 links")
        page.screenshot(path=str(output / "connected-ports-only.png"))
        click(page, "Connected ports only", side="settings")
        checks.append("filter the unused input while retaining the connected feedback topology")

        entries = painted(page)
        anchor = next(entry for entry in entries if entry["text"] == "fixture-controller")
        counts = next(entry for entry in entries
                      if entry["text"] == "5 of 5 nodes · 5 of 5 links")
        graph_title = min(
            (entry for entry in entries if entry["text"] == "PipeWire graph"),
            key=lambda entry: abs(entry["y"] - counts["y"]),
        )
        node_labels = [entry for entry in entries
                       if entry["text"].startswith("fixture-")
                       or entry["text"] in {"wavefront_out", "feedback_in", "unused_in",
                                            "estimate_out", "estimate_in", "command_out",
                                            "command_in", "actuation_out", "actuation_in",
                                            "measurement_out"}]
        drag_x = graph_title["clip_right"] - 40
        drag_y = max(entry["bottom"] for entry in node_labels) + 32
        assert drag_y < graph_title["clip_bottom"] - 16, (
            "fixture has no clear canvas area below its painted nodes", drag_y, graph_title
        )
        drag_distance = (graph_title["clip_right"] - graph_title["clip_left"]) * 0.75
        page.mouse.move(drag_x, drag_y)
        page.mouse.down()
        page.mouse.move(drag_x - drag_distance, drag_y, steps=12)
        page.mouse.up()
        page.wait_for_function(
            "({text, x}) => JSON.parse(document.getElementById('paint-evidence').textContent || '[]')"
            ".some(entry => entry.text === text && Math.abs(entry.x - x) > 8)",
            arg={"text": "fixture-controller", "x": anchor["x"]},
            timeout=5000,
        )
        for label in ["fixture-plant-group", "actuation_in",
                      "command_in",
                      "actuation_out",
                      "measurement_out",
                      "5 of 5 nodes · 5 of 5 links"]:
            require_text(page, label)
        page.screenshot(path=str(output / "canvas-panned.png"))
        checks.append("pan the canvas to the grouped plant nodes and preserve node/link counts")

        click(page, "Processing flow", side="settings")
        click(page, "All nodes", side="settings")
        # Each view owns its scroll position; reveal the retained group here too.
        page.mouse.move(drag_x, drag_y)
        page.mouse.wheel(drag_distance, 0)
        text_at(page, "fixture-plant-group", side="display")
        for label in ["fixture-plant-group", "Published fixture class", "4 / 5", "actuation_in"]:
            require_text(page, label)
        assert not any(entry["text"] == "Description for fixture-plant-actuator" for entry in painted(page))
        page.screenshot(path=str(output / "all-nodes.png"))
        checks.append("switch to All nodes and retain the explicit group with exact IDs, class and port names")

        click(page, "All nodes", side="settings")
        click(page, "Processing flow", side="settings")
        require_text(page, "fixture-plant-group")

        assert not errors, errors
        browser_version = browser.version
        browser.close()
    (output / "results.json").write_text(json.dumps({
        "checks": checks,
        "browser_errors": errors,
        "dpr": args.dpr,
        "chromium": browser_version,
        "scope": "explicit disconnected GraphSnapshot fixture; no native or RTC connection",
    }, indent=2) + "\n")
    print(json.dumps({"checks": len(checks), "browser_errors": errors, "output": str(output)}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", default="http://127.0.0.1:8080")
    parser.add_argument("--chromium", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--dpr", type=float, default=1)
    run(parser.parse_args())
