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


def load_alignment(page, dialog):
    # Loading can leave the slot order unchanged. Wait for the editor to reflect
    # the selection before clicking Apply under the closing menu.
    click(page, "Load named layout")
    click(page, "Alignment", settled=True)
    expect(dialog.get_by_role("textbox", name="Name", exact=True)).to_have_value("Alignment")
    expect(dialog.get_by_role("button", name="Two columns", pressed=True)).to_have_count(1)


def workspace_controls(page, url, attach):
    Fixture(page)
    attach(page, url)
    workspace = page.get_by_role("navigation", name="Workspace", exact=True)

    def button(label):
        return workspace.get_by_role("button", name=label, exact=True)

    original = button("Fixture pixels")
    remove = button("Remove view Fixture pixels 2")
    expect(original).to_be_visible()
    button("Add").press("Enter")
    page.get_by_role("button", name="Another view · Fixture pixels", exact=True).press("Enter")
    expect(remove).to_be_visible()
    visibility = workspace.get_by_role("checkbox", name="Show Fixture pixels 2", exact=True)
    expect(visibility).to_be_checked()
    visibility.press("Space")
    expect(visibility).not_to_be_checked()
    # When storage rejects writes, keep the error visible until a retry succeeds.
    page.evaluate("""() => {
        window.saveStorageItem = Storage.prototype.setItem;
        Storage.prototype.setItem = () => {};
    }""")
    button("Save workspace").press("Enter")
    error = workspace.get_by_text("Browser storage did not retain workspace preferences", exact=True)
    expect(error).to_be_visible()
    expect(button("Workspace saved")).to_have_count(0)
    page.evaluate("() => { Storage.prototype.setItem = window.saveStorageItem }")
    button("Save workspace").press("Enter")
    expect(button("Workspace saved")).to_be_visible()
    expect(error).to_have_count(0)

    # Reload immediately. A hidden copy must remain removable without opening it.
    attach(page, url)
    expect(visibility).not_to_be_checked()
    remove.press("Enter")
    expect(remove).to_have_count(0)
    expect(button("Fixture pixels 2")).to_have_count(0)
    expect(original).to_be_visible()
    expect(button("Remove view Fixture pixels")).to_have_count(0)


def arranged_layout(page, url, attach, reconnect):
    dialog = page.get_by_role("dialog", name="Arrange layout", exact=True)
    extra = "".join(
        f"  - {{kind: ndarray, id: panel-{i}, title: Panel {i}, "
        f"source: {{node_name: queue-{i}, media_name: pixels}}, egui: {{open_on_start: false}}}}\n"
        for i in range(1, 12)
    )
    ids = ", ".join(f"panel-{i}" for i in range(1, 12))
    fixture = Fixture(page, config=PIXELS + extra + "layout_preset:\n"
            "  - {name: Observing, template: two_columns, views: [pixels]}\n"
            f"  - {{name: Full workspace, template: four_columns, views: [{ids}]}}\n")
    attach(page, url)
    open_arrange(page)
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
    # Storage updates before the save notice moves Apply and the dialog recenters.
    text_at(page, "Named layout saved")
    click(page, "Apply layout", settled=True)
    expect(dialog).to_have_count(0)
    page.wait_for_function(
        "key => JSON.parse(localStorage.getItem(key))?.current?.template === 'TwoColumns'",
        arg=STORAGE_KEY,
    )

    # Reload immediately, without advancing the periodic eframe save timer.
    attach(page, url)
    open_arrange(page)
    after = slots(page)
    assert after == [before[1], before[0], *before[2:]], after
    click(page, "Three columns")
    expect(dialog.get_by_role("button", name="Three columns", pressed=True)).to_have_count(1)
    load_alignment(page, dialog)
    assert slots(page) == after
    click(page, "Apply layout")
    expect(dialog).to_have_count(0)
    restored = page.wait_for_function(
        "key => JSON.parse(localStorage.getItem(key))?.current", arg=STORAGE_KEY
    ).json_value()
    assert restored == named, restored
    open_arrange(page)
    click(page, "Observing")
    text_at(page, "1. Fixture pixels")
    click(page, "Cancel")
    expect(dialog).to_have_count(0)
    assert page.evaluate("key => JSON.parse(localStorage.getItem(key)).current", STORAGE_KEY) == named
    open_arrange(page)
    click(page, "Observing")
    text_at(page, "1. Fixture pixels")
    click(page, "Apply layout")
    applied = page.wait_for_function(
        "key => { const v = JSON.parse(localStorage.getItem(key)).current; return v.panels.length === 1 && v; }",
        arg=STORAGE_KEY,
    ).json_value()
    assert applied == {"template": "TwoColumns", "panels": [{"Tab": {"View": "pixels"}}]}
    attach(page, url)
    open_arrange(page)
    text_at(page, "1. Fixture pixels")
    load_alignment(page, dialog)
    text_at(page, f"1. {after[0]}")
    click(page, "Apply layout", settled=True)
    expect(dialog).to_have_count(0)
    page.wait_for_function("key => {const v = JSON.parse(localStorage.getItem(key)); return JSON.stringify(v.current) === JSON.stringify(v.named.Alignment);}", arg=STORAGE_KEY)
    keyboard_arrange(page, after, restored)
    drag_wide_layout(page, restored)
    panel = page.get_by_role("tab", name="Panel 11", exact=True)
    before_reconnect = panel.bounding_box()
    fixture.config = fixture.config.replace("Full workspace", "Wide workspace")
    reconnect(page)
    open_arrange(page)
    expect(dialog.get_by_role("button", name="Wide workspace", exact=True)).to_be_visible()
    expect(dialog.get_by_role("button", name="Full workspace", exact=True)).to_have_count(0)
    click(page, "Cancel", settled=True)
    expect(dialog).to_have_count(0)
    expect(panel).to_be_visible()
    assert panel.bounding_box() == before_reconnect
    return {"panels": after, "template": restored["template"], "preset_reconnect": True}


def resize_workspace(page, width, height):
    # Playwright updates the viewport before eframe resizes the canvas. Until
    # then the painted control positions can still belong to the old layout.
    page.set_viewport_size({"width": width, "height": height})
    page.wait_for_function(
        """({width, height}) => {
            const canvas = document.getElementById('gui');
            return canvas.width === width && canvas.height === height;
        }""",
        arg=page.viewport_size,
    )


def drag_wide_layout(page, saved):
    dialog = page.get_by_role("dialog", name="Arrange layout", exact=True)
    resize_workspace(page, 3840, 2160)
    open_arrange(page)
    click(page, "Full workspace", settled=True)
    first = text_at(page, "1. Panel 1")
    fourth = text_at(page, "4. Panel 4")
    last = text_at(page, "11. Panel 11")
    assert fourth["x"] - first["x"] > 1500 and abs(first["y"] - fourth["y"]) < 3
    assert last["y"] - first["y"] > 450
    page.mouse.move(first["x"], first["y"])
    page.mouse.down()
    # Wait for egui to paint the dragged title beside the target before
    # releasing. Sending many intermediate moves can queue slow 4K frames.
    page.mouse.move(last["x"], last["y"], steps=2)
    page.wait_for_function(
        """({x, y}) => JSON.parse(document.getElementById('paint-evidence').textContent)
            .some(t => t.text === 'Panel 1' && t.left >= x && t.top >= y)""",
        arg=last,
    )
    page.mouse.up()
    text_at(page, "1. Panel 11")
    text_at(page, "11. Panel 1")
    resize_workspace(page, 470, 720)
    click(page, "Cancel", settled=True)
    expect(dialog).to_have_count(0)
    assert page.evaluate("k => JSON.parse(localStorage.getItem(k)).current", STORAGE_KEY) == saved

    resize_workspace(page, 3840, 2160)
    open_arrange(page)
    expect(dialog).to_have_count(1)
    click(page, "Full workspace", settled=True)
    text_at(page, "11. Panel 11")
    click(page, "Apply layout", settled=True)
    expect(dialog).to_have_count(0)
    # Workspace and Settings can repeat titles. Measure the actual dock tabs.
    first, fourth, last = (
        page.get_by_role("tab", name=f"Panel {i}", exact=True).bounding_box()
        for i in (1, 4, 11)
    )
    assert abs(fourth["y"] - first["y"]) < 3 and fourth["x"] - first["x"] > 2000
    assert last["y"] - first["y"] > 900


def open_arrange(page):
    workspace = page.get_by_role("navigation", name="Workspace", exact=True)
    workspace.get_by_role("button", name="Arrange layout…", exact=True).press("Enter")
    expect(page.get_by_role("dialog", name="Arrange layout", exact=True)).to_be_visible()


def keyboard_arrange(page, before, saved):
    open_arrange(page)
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
