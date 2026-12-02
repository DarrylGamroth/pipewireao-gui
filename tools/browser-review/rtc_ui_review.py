"""Real painted-control interactions shared by the RTC browser workflows."""
from review import click_at, text_at
from live_review import wait_state


FIND_NUMERIC_FIELD = """({labelText, proposal, width, height}) => {
        const entries=JSON.parse(document.getElementById('paint-evidence').textContent);
        const visible=e=>e.y>0 && e.y<height && e.x>=e.clip_left
            && e.x<=e.clip_right && e.y>=e.clip_top && e.y<=e.clip_bottom;
        const settings=entries.filter(e=>e.text==='Settings' && e.y>40 && visible(e)).at(-1);
        if(!proposal && !settings) return false;
        const inArea=e=>proposal ? (!settings || e.x<settings.left) : e.x>=settings.left;
        const labels=entries.filter(e=>e.text===labelText && inArea(e) && visible(e));
        const label=labels.at(-1);
        if(!label) return false;
        const fields=entries.filter(e=>visible(e) && inArea(e)
            && (!proposal || (e.x>=label.clip_left && e.x<=label.clip_right))
            && e.text.trim()!=='' && Number.isFinite(Number(e.text))
            && ((Math.abs(e.y-label.y)<15 && e.left>label.right)
                || (proposal && e.y>label.y+3 && e.x>label.left
                    && e.clip_left===label.clip_left && e.clip_right===label.clip_right)));
        // The composer follows all staged rows. Choose its last numeric value
        // in the actual Proposed column, including mixed artifact tables.
        fields.sort((a,b)=>(proposal ? b.y-a.y : Math.abs(a.y-label.y)-Math.abs(b.y-label.y))
            || Math.abs(a.x-label.right)-Math.abs(b.x-label.right));
        return fields[0] || false;
    }"""


def edit_numeric(page, label_text, value, *, proposal=False):
    """Choose the numeric glyph beside/below its real painted label, then edit."""
    arguments = {'labelText': label_text, 'proposal': proposal, **page.viewport_size}
    field = page.wait_for_function(FIND_NUMERIC_FIELD, arg=arguments, timeout=10000).json_value()
    stable = 0
    for _ in range(30):
        page.wait_for_timeout(100)
        current = page.wait_for_function(FIND_NUMERIC_FIELD, arg=arguments, timeout=10000).json_value()
        stable = stable + 1 if all(abs(current[axis] - field[axis]) < .5
                                 for axis in ('x', 'y')) else 0
        field = current
        if stable >= 3:
            break
    else:
        raise AssertionError(f'Numeric field did not settle: {label_text}')
    # Use a settled idle slot for this baseline interaction. The separate
    # observation workflow exercises completion during an in-flight read.
    page.mouse.move(field['x'], field['y'])
    page.wait_for_timeout(100)
    wait_state(page, '!state.rtc.pending')
    # An awaited reply can change status/history rows above the table. Resolve
    # the field again after that wait rather than clicking its earlier position.
    current = page.wait_for_function(FIND_NUMERIC_FIELD, arg=arguments, timeout=10000).json_value()
    page.evaluate("value => { window.__review_numeric = value; }", {'before_idle': field, 'after_idle': current})
    field = current
    # DragValue enters text mode on one click. Hold across a rendered frame so
    # software rendering observes both press and release.
    click_at(page, field, delay=100)
    # eframe accepts desktop text events on the focused canvas as well as its
    # hidden IME input. Verify the rendered value rather than requiring IME focus.
    page.wait_for_function("document.hasFocus() && ['INPUT','CANVAS'].includes(document.activeElement?.tagName)")
    wait_state(page, 'state.text_edit_focused')
    page.keyboard.press('Control+a')
    page.keyboard.type(str(value))
    page.keyboard.press('Enter')
    page.wait_for_function("({args,value}) => { const field=("+FIND_NUMERIC_FIELD+")(args);"
        "return field && Math.abs(Number(field.text)-value)<1e-6; }",
        arg={'args': arguments, 'value': value}, timeout=10000)


def submit_transaction(page):
    # Settle the layout before seeking an idle slot for this deliberate gesture.
    button = text_at(page, 'Submit transaction', side='display')
    stable = 0
    for _ in range(30):
        page.wait_for_timeout(100)
        current = text_at(page, 'Submit transaction', side='display')
        stable = stable + 1 if all(abs(current[axis] - button[axis]) < .5
                                 for axis in ('x', 'y')) else 0
        button = current
        if stable >= 3:
            break
    else:
        raise AssertionError('Submit transaction did not settle')
    # Move before the idle wait: pointer movement can paint a due background read.
    page.mouse.move(button['x'], button['y'])
    page.wait_for_timeout(100)
    wait_state(page, '!state.rtc.pending')
    # Completion can move the table after the earlier position settled. Resolve
    # the actual button again, then observe the frame that processes its release.
    # Deliver one gesture only; an unknown mutation must never be clicked again.
    button = text_at(page, 'Submit transaction', side='display')
    click_at(page, button, delay=100)
