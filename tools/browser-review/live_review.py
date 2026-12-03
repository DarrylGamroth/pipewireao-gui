"""Read rendered client evidence from the browser review build."""


def state(page):
    return page.evaluate("JSON.parse(document.getElementById('client-evidence')?.textContent || '{}')")


def wait_state(page, expression, timeout=20000):
    return page.wait_for_function("() => { const state = JSON.parse(document.getElementById('client-evidence')?.textContent || '{}'); return " + expression + "; }", timeout=timeout).json_value()

def open_menu(page, label):
    from review import click_at
    entry = page.wait_for_function("""label => JSON.parse(document.getElementById('paint-evidence').textContent)
        .find(row => row.text === label && row.y < 40)""", arg=label, timeout=5000).json_value()
    click_at(page, entry)


def open_connection(page):
    from review import click_at, painted

    if any(row['text'] == 'Connection' for row in painted(page)):
        return
    entry = page.wait_for_function("""() => {
        const rows = JSON.parse(document.getElementById('paint-evidence').textContent || '[]');
        return rows.find(row => ['Connect…', 'Connection…', 'Reconnect…'].includes(row.text)
            && row.y < 40 && row.clip_left <= row.x && row.x <= row.clip_right);
    }""", timeout=5000).json_value()
    click_at(page, entry)
    page.wait_for_function("""() => JSON.parse(document.getElementById('paint-evidence').textContent)
        .some(row => row.text === 'Connection')""", timeout=5000)


def wait_connection_closed(page):
    page.wait_for_function("""() => !JSON.parse(document.getElementById('paint-evidence').textContent)
        .some(row => row.text === 'Connection')""", timeout=5000)


def connect(page):
    from review import click
    open_connection(page)
    click(page, 'Connect', settled=True)
    wait_connection_closed(page)


def disconnect(page):
    from review import click
    open_connection(page)
    click(page, 'Disconnect', settled=True)
    wait_connection_closed(page)


def open_event_log(page):
    from review import click_at

    button = page.wait_for_function("""JSON.parse(document.getElementById('paint-evidence').textContent)
        .find(entry => entry.y < 65 && /^Messages(?: [(][0-9]+[)])?$/.test(entry.text))""").json_value()
    click_at(page, button)
