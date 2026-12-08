"""Exercise browser layout placement and persistence with pointer and keyboard."""

from playwright.sync_api import expect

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
    Fixture(page, config=PIXELS + "\nlayout_preset: [{name: Observing, template: two_columns, views: [pixels]}]\n")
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
    click(page, "Arrange layout…", side="tree", settled=True)
    click(page, "Observing")
    text_at(page, "1. Fixture pixels")
    click(page, "Cancel")
    assert page.evaluate("key => JSON.parse(localStorage.getItem(key)).current", STORAGE_KEY) == named
    click(page, "Arrange layout…", side="tree", settled=True)
    click(page, "Observing")
    click(page, "Apply layout")
    applied = page.wait_for_function(
        "key => { const v = JSON.parse(localStorage.getItem(key)).current; return v.panels.length === 1 && v; }",
        arg=STORAGE_KEY,
    ).json_value()
    assert applied == {"template": "TwoColumns", "panels": [{"Tab": {"View": "pixels"}}]}
    attach(page, url)
    click(page, "Arrange layout…", side="tree", settled=True)
    text_at(page, "1. Fixture pixels")
    click(page, "Load named layout")
    click(page, "Alignment")
    click(page, "Apply layout")
    page.wait_for_function("key => {const v = JSON.parse(localStorage.getItem(key)); return JSON.stringify(v.current) === JSON.stringify(v.named.Alignment);}", arg=STORAGE_KEY)
    keyboard_arrange(page, after, restored)
    return {"panels": after, "template": restored["template"]}


def keyboard_arrange(page, before, saved):
    workspace = page.get_by_role("navigation", name="Workspace", exact=True)
    workspace.get_by_role("button", name="Arrange layout…", exact=True).press("Enter")
    dialog = page.get_by_role("dialog", name="Arrange layout", exact=True)
    arrange_slots = dialog.get_by_role("group", name="Layout slots", exact=True)
    expect(arrange_slots).to_be_focused()

    page.keyboard.press("Space")
    expect(arrange_slots.get_by_role("button", name=f"Picked: 1. {before[0]}")).to_have_count(1)
    page.keyboard.press("ArrowRight")
    expect(arrange_slots.get_by_role("button", name=f"2. {before[1]}", pressed=True)).to_have_count(1)
    page.keyboard.press("Enter")
    text_at(page, f"1. {before[1]}")
    text_at(page, f"2. {before[0]}")

    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    assert page.evaluate(
        "key => JSON.parse(localStorage.getItem(key))?.current", STORAGE_KEY
    ) == saved
