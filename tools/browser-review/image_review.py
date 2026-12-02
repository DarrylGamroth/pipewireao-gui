"""Region readout interactions in the disconnected FITS inspection fixture."""

import argparse
import json
from pathlib import Path

from playwright.sync_api import sync_playwright

from review import assert_settings_order, click, click_at, painted, search, text_at


def slice_button(page, index, label):
    anchor = text_at(page, "Slice", side="display")
    x, y = anchor["right"] + 20 + index * 32, anchor["y"]
    page.mouse.move(x, y)
    text_at(page, label)
    click_at(page, {"x": x, "y": y})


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
        text_at(page, "Workspace")
        search(page, "File inspection")
        click(page, "File inspection", side="tree")
        assert_settings_order(page, "Source", "Cube", "Viewport", "Colour scale", "Colormap",
                              "Query region", "Measurements", "Histogram", "Export", "Metadata",
                              "FITS header")
        checks.append("FITS Settings follow source, display, inspection, export and metadata order")
        text_at(page, "5", side="display")
        text_at(page, "2.0000e0")
        checks.append("FITS finite samples and population deviation")
        click(page, "FITS header", side="settings")
        for text in ("Keyword", "Value", "Comment", "OBJECT", "Cube fixture", "HISTORY"):
            text_at(page, text, side="settings")
        click(page, "FITS header", side="settings")
        click(page, "1 2 3", side="settings", settled=True)
        click(page, "3 2 1", side="settings")
        text_at(page, "/ 3", side="display")
        click(page, "3 2 1", side="settings", settled=True)
        click(page, "1 2 3", side="settings")
        text_at(page, "/ 2", side="display")
        checks.append("FITS header cards and cube axis order")
        click(page, "1 s", side="settings", settled=True)
        click(page, "2 s", side="settings")
        slice_button(page, 2, "Play")
        text_at(page, "4.0000e0", side="display")
        slice_button(page, 2, "Pause")
        page.wait_for_timeout(2200)
        text_at(page, "4.0000e0", side="display")
        slice_button(page, 0, "First slice")
        text_at(page, "2.0000e0", side="display")
        checks.append("Cube playback and first slice")
        click(page, "Measurements", side="settings")
        statistics = ["Finite samples", "Minimum", "Maximum", "Mean", "Std deviation", "Sum", "RMS"]
        for statistic in statistics:
            text_at(page, statistic, side="settings")
        assert not any("Add measurement" in entry["text"] or " · " in entry["text"]
            and entry["text"].startswith(("Whole image", "Query region")) for entry in painted(page))
        click(page, "RMS", side="settings", settled=True)
        click(page, "Sum", side="settings")
        settings_left = text_at(page, "Settings", side="settings")["left"]
        assert any(entry["text"] == "RMS" and entry["x"] < settings_left for entry in painted(page))
        checks.append("Settings exposes all seven checkboxes; selected RMS and Sum use shared cards")
        click(page, "Colour scale", side="settings")
        click(page, "Linear", side="settings", settled=True)
        click(page, "Symmetric log", side="settings")
        text_at(page, "2.0000e0")
        checks.append("Display scale leaves raw statistics unchanged")
        slice_button(page, 3, "Next slice")
        text_at(page, "4.0000e0")
        text_at(page, "5", side="display")
        checks.append("Higher-axis plane change invalidates cached statistics")
        page.screenshot(path=str(output / "fits-whole-image.png"))
        click(page, "Query region", side="settings")
        click(page, "Show region", side="settings", settled=True)
        scope = text_at(page, "Whole image", side="settings")
        click(page, "Whole image", side="settings", settled=True)
        # The tree header has the same caption as this menu choice. Wait for
        # the actual choice in the control column before clicking it.
        choice = page.wait_for_function("left => JSON.parse(document.getElementById('paint-evidence').textContent)"
            ".find(entry => entry.text === 'Query region' && entry.left >= left - 20"
            "&& entry.clip_top <= entry.y && entry.y <= entry.clip_bottom)",
            arg=scope["left"], timeout=5000).json_value()
        page.mouse.click(choice["x"], choice["y"])
        try:
            text_at(page, "-2.0000e0")
        except Exception:
            page.screenshot(path=str(output / "query-failure.png"))
            (output / "query-failure.json").write_text(json.dumps(painted(page), indent=2))
            raise
        checks.append("Rectangular query uses the selected plane")
        page.screenshot(path=str(output / "fits-query-region.png"))
        page.set_viewport_size({"width": 900, "height": 1000})
        page.wait_for_timeout(500)
        for statistic in statistics:
            entry = text_at(page, statistic, side="display")
            assert entry["clip_top"] <= entry["top"] <= entry["bottom"] <= entry["clip_bottom"]
            assert entry["clip_left"] <= entry["left"] <= entry["right"] <= entry["clip_right"]
        page.screenshot(path=str(output / "fits-narrow.png"))
        entry = text_at(page, "RMS", side="display")
        page.mouse.move(entry["x"], entry["y"])
        page.wait_for_timeout(500)
        page.screenshot(path=str(output / "fits-narrow-hover.png"))
        checks.append("All wrapped cards remain visible; hover screenshot covers removal of nested scrollbar")
        # Restrict absence checks to this image's display clip. Other visible
        # panels (including the DM) have independent measurement readouts.
        image_clip = text_at(page, "Finite samples", side="display")
        # Narrow workspaces place Settings below the display. Scroll its own
        # tree to the measurement rows before interacting with checkboxes.
        page.mouse.move(page.viewport_size["width"] - 100, page.viewport_size["height"] - 40)
        page.mouse.wheel(0, 800)
        page.wait_for_timeout(300)
        rms = text_at(page, "RMS", side="settings")
        # Leave the last checkbox near the bottom so the full list fits.
        page.mouse.wheel(0, rms["y"] - rms["clip_bottom"] + 20)
        text_at(page, "Finite samples", side="settings")
        page.screenshot(path=str(output / "fits-scrolled-settings.png"))
        for statistic in statistics:
            click(page, statistic, side="settings")
        assert not any(entry["text"] in statistics
            and image_clip["clip_left"] <= entry["x"] <= image_clip["clip_right"]
            and image_clip["clip_top"] <= entry["y"] <= image_clip["clip_bottom"]
            and entry["clip_left"] <= entry["x"] <= entry["clip_right"]
            and entry["clip_top"] <= entry["y"] <= entry["clip_bottom"]
            for entry in painted(page))
        for statistic in statistics:
            text_at(page, statistic, side="settings")
        page.screenshot(path=str(output / "fits-empty-selection.png"))
        click(page, "RMS", side="settings")
        text_at(page, "RMS", side="display")
        checks.append("Empty selection removes every card and the persistent checklist restores a card")
        page.set_viewport_size({"width": 1440, "height": 1000})
        click(page, "Search settings", side="settings", settled=True)
        page.keyboard.type("histogram")
        click(page, "Off", side="settings", settled=True)
        click(page, "Query region", side="settings")
        click(page, "Linear", side="settings", settled=True)
        click(page, "Log", side="settings")
        click(page, "64", side="settings", settled=True)
        click(page, "256", side="settings")
        text_at(page, "Samples", side="display")
        text_at(page, "-2", side="display")
        text_at(page, "256", side="settings")
        text_at(page, "Log", side="settings")
        page.screenshot(path=str(output / "fits-histogram.png"))
        slice_button(page, 0, "First slice")
        text_at(page, "-1", side="display")
        text_at(page, "Query region", side="settings")
        checks.append("FITS cube histogram uses the query region, Log and 256 bins across slices")
        click(page, "Query region", side="settings", settled=True)
        click(page, "Whole image", side="settings")
        text_at(page, "Value", side="display")
        checks.append("FITS cube histogram switches from the query region to the whole slice")
        assert not errors, errors
        (output / "checks.json").write_text(json.dumps({"checks": checks, "errors": errors}, indent=2))
        browser.close()
    print(f"{len(checks)} image inspection checks passed at DPR {args.dpr}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", default="http://127.0.0.1:8080")
    parser.add_argument("--chromium", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--dpr", type=int, default=1)
    run(parser.parse_args())
