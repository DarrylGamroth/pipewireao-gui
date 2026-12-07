"""Exercise layout placement and persistence through the browser canvas."""

from browser_fixture import Fixture, PIXELS
from review import click, text_at

STORAGE_KEY = "pipewireao-gui-arranged-layouts"


def slots(page):
    return page.wait_for_function(
        r"""() => {
            const labels = JSON.parse(document.getElementById('paint-evidence').textContent);
            const slots = labels.map(entry => entry.text.match(/^(?:Picked: )?(\d+)\. (.+)$/))
                .filter(Boolean).sort((a, b) => Number(a[1]) - Number(b[1]));
            return slots.length >= 2 && slots.map(([, , title]) => title);
        }"""
    ).json_value()


def arranged_layout(page, url, attach):
    Fixture(page, config=PIXELS)
    attach(page, url)
    click(page, "Arrange layout…", side="tree", settled=True)
    click(page, "Two columns")

    before = slots(page)
    click(page, f"1. {before[0]}")
    page.keyboard.press("ArrowRight")
    page.keyboard.press("Space")
    text_at(page, f"1. {before[1]}")
    text_at(page, f"2. {before[0]}")

    click(page, "Layout name")
    page.keyboard.type("Alignment")
    click(page, "Save named layout")
    named = page.wait_for_function(
        "key => JSON.parse(localStorage.getItem(key))?.named?.Alignment", arg=STORAGE_KEY
    ).json_value()
    assert named["template"] == "TwoColumns", named
    click(page, "Apply layout")
    page.wait_for_function(
        "key => JSON.parse(localStorage.getItem(key))?.current?.template === 'TwoColumns'",
        arg=STORAGE_KEY,
    )

    # Reload immediately, without advancing the periodic eframe save timer.
    attach(page, url)
    click(page, "Arrange layout…", side="tree", settled=True)
    after = slots(page)
    assert after == [before[1], before[0], *before[2:]], after
    click(page, "Three columns")
    click(page, "Load named layout")
    click(page, "Alignment")
    assert slots(page) == after
    click(page, "Apply layout")
    restored = page.wait_for_function(
        "key => JSON.parse(localStorage.getItem(key))?.current", arg=STORAGE_KEY
    ).json_value()
    assert restored == named, restored
    return {"panels": after, "template": restored["template"]}
