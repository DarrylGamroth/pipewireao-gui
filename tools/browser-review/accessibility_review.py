"""Exercise the production browser through Chromium's accessibility tree and keyboard."""

import argparse
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from batch_disconnect_case import BatchFixture


def ax_tree(cdp):
    return [node for node in cdp.send('Accessibility.getFullAXTree')['nodes']
            if not node['ignored']]


def ax_node(cdp, role, name):
    return next(node for node in ax_tree(cdp)
                if node.get('role', {}).get('value') == role
                and node.get('name', {}).get('value') == name)


def ax_property(node, name):
    return next(item['value']['value'] for item in node.get('properties', [])
                if item['name'] == name)


def run(page, url):
    fixture = BatchFixture(page)
    authorization = []
    page.on('request', lambda request: authorization.append(request.header_value('authorization'))
            if urlsplit(request.url).path == '/backend-capabilities' else None)
    page.add_init_script('''
        const frame = window.requestAnimationFrame.bind(window);
        window.requestAnimationFrame = callback => frame(function defer(time) {
            if (window.deferUiFrame) frame(defer);
            else callback(time);
        });
    ''')
    cdp = page.context.new_cdp_session(page)
    cdp.send('Accessibility.enable')
    page.goto(url)
    button = lambda label: page.get_by_role('button', name=label, exact=True)
    connect = button('Connect…')
    expect(connect).to_be_visible(timeout=60000)
    assert ax_node(cdp, 'button', 'Connect…')
    assert ax_node(cdp, 'navigation', 'Workspace')
    assert ax_node(cdp, 'textbox', 'Search panels and bindings')
    assert not any(node.get('role', {}).get('value') == 'Canvas' for node in ax_tree(cdp))

    page.keyboard.press('Tab')
    expect(button('File')).to_be_focused()
    # Activate the disclosure on its first accessible frame. A second render
    # used to mask a dropped click immediately after the dialog's sizing pass.
    token_label = 'Bridge token (if required)'
    page.evaluate('''label => {
        const observer = new MutationObserver(() => {
            if (document.querySelector(`button[aria-label="${label}"][aria-expanded="false"]`)) {
                observer.disconnect();
                window.deferUiFrame = true;
            }
        });
        observer.observe(document.body, {childList: true, subtree: true});
    }''', token_label)
    connect.press('Enter')
    dialog = page.get_by_role('dialog', name='Connection', exact=True)
    expect(dialog).to_have_count(1)
    assert ax_property(ax_node(cdp, 'dialog', 'Connection'), 'modal') is True
    expect(connect).to_have_count(0)
    expect(page.get_by_role('navigation', name='Workspace')).to_have_count(0)
    confirm = dialog.get_by_role('button', name='Connect', exact=True)
    cancel = dialog.get_by_role('button', name='Cancel', exact=True)
    expect(confirm).to_be_focused()
    page.keyboard.press('Shift+Tab')
    expect(cancel).to_be_focused()
    page.keyboard.press('Tab')
    expect(confirm).to_be_focused()
    token_details = dialog.get_by_role('button', name=token_label, exact=True)
    assert ax_property(ax_node(cdp, 'button', token_label), 'expanded') is False
    assert page.evaluate('window.deferUiFrame')
    token_details.press('Space')
    page.evaluate('window.deferUiFrame = false')
    expect(token_details).to_have_attribute('aria-expanded', 'true')
    token = dialog.get_by_label('Bridge token', exact=True)
    expect(token).to_have_attribute('type', 'password')
    page.keyboard.press('Tab')
    expect(token).to_be_focused()
    fixture_token = 'b' * 63
    page.keyboard.insert_text(fixture_token)
    expect(token).to_have_value(fixture_token)
    assert fixture_token not in str(ax_tree(cdp))
    page.keyboard.press('Home')
    page.keyboard.type('a')
    fixture_token = 'a' + fixture_token
    expect(token).to_have_value(fixture_token)

    clear_token = dialog.get_by_role('button', name='Clear token', exact=True)
    expect(clear_token).to_be_visible()
    # An Enter intended for the text edit must never activate the next button
    # if a browser frame is delayed while the user tabs away.
    page.evaluate('window.deferUiFrame = true')
    page.keyboard.press('Enter')
    page.keyboard.press('Tab')
    expect(clear_token).to_be_focused()
    page.evaluate('''async () => {
        window.deferUiFrame = false;
        await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    }''')
    expect(dialog).to_have_count(1)
    page.keyboard.press('Escape')
    expect(dialog).to_have_count(0)
    expect(connect).to_be_focused()

    # This local setting exercises native numeric commits without sending any writes.
    preferences = button('Preferences')
    preferences.press('Enter')
    rate = button('30 Hz')
    expect(rate).to_be_visible()
    page.evaluate('new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))')
    rate.press('Enter')
    number = page.get_by_role('spinbutton', name='ms', exact=True)
    expect(number).to_be_visible()
    number.press('ControlOrMeta+a')
    page.keyboard.type('80')
    expect(number).to_have_value('80')
    # Click the workstation canvas outside the popup, without choosing a preset.
    viewport = page.viewport_size
    assert viewport is not None
    page.mouse.click(viewport['width'] / 2, viewport['height'] - 40)
    expect(number).to_have_count(0)
    preferences.press('Enter')
    custom_rate = button('80 ms')
    expect(custom_rate).to_be_visible()
    page.evaluate('new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))')
    custom_rate.press('Enter')

    number.press('ControlOrMeta+a')
    page.keyboard.type('90')
    expect(number).to_have_value('90')
    page.evaluate('window.deferUiFrame = true')
    page.keyboard.press('Escape')
    page.keyboard.press('Tab')
    expect(number).not_to_be_focused()
    page.evaluate('''async () => {
        window.deferUiFrame = false;
        await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    }''')
    expect(button('80 ms')).to_be_visible()
    expect(button('90 ms')).to_have_count(0)
    page.keyboard.press('Escape')

    connect.press('Enter')
    dialog.get_by_role('button', name='Connect', exact=True).press('Enter')
    connection = button('Connection…')
    expect(connection).to_be_visible(timeout=15000)
    connection.press('Enter')
    select = dialog.get_by_role('button', name='Connect to fixture', exact=True)
    expect(select).to_be_enabled(timeout=15000)
    assert f'Bearer {fixture_token}' in authorization, authorization
    assert ax_node(cdp, 'button', 'Connect to fixture')
    select.press('Space')
    expect(dialog).to_have_count(0, timeout=15000)
    assert sum('attachment=' in key for key in fixture.observers) == 1, fixture.observers
    assert fixture.writes == [], fixture.writes

    workspace = page.get_by_role('navigation', name='Workspace', exact=True)
    search = workspace.get_by_role('textbox', name='Search panels and bindings', exact=True)
    search.press('ControlOrMeta+a')
    page.keyboard.type('file inspection')
    expect(search).to_have_value('file inspection')
    expect(workspace.get_by_role('button', name='RTC session', exact=True)).to_have_count(0)
    search.press('ControlOrMeta+a')
    page.keyboard.press('Backspace')
    graph = workspace.get_by_role('button', name='PipeWire graph', exact=True)
    graph.press('Enter')
    graph_tab = page.get_by_role('tab', name='PipeWire graph', exact=True)
    expect(graph_tab).to_have_attribute('aria-selected', 'true')
    session = workspace.get_by_role('button', name='RTC session', exact=True)
    expect(session).to_be_visible()
    session.press('Enter')
    tab = page.get_by_role('tab', name='RTC session', exact=True)
    expect(tab).to_have_attribute('aria-selected', 'true')
    assert ax_property(ax_node(cdp, 'tab', 'RTC session'), 'selected') is True
    assert any(node.get('role', {}).get('value') == 'tablist' for node in ax_tree(cdp))
    # Removing the roving tab must leave a keyboard entry point even if the
    # surviving tab's name, selection and bounds are unchanged.
    for removed, direction in [('File inspection', 'ArrowRight'), ('PipeWire graph', 'ArrowLeft')]:
        tab.press(direction)
        other = page.get_by_role('tab', name=removed, exact=True)
        expect(other).to_be_focused()
        expect(other).to_have_attribute('tabindex', '0')
        expect(tab).to_have_attribute('tabindex', '-1')
        expect(tab).to_have_attribute('aria-selected', 'true')
        visibility = workspace.get_by_role('checkbox', name=f'Show {removed}', exact=True)
        expect(visibility).to_be_checked()
        visibility.press('Space')
        expect(visibility).not_to_be_checked()
        expect(other).to_have_count(0)
        expect(tab).to_have_attribute('tabindex', '0')
        expect(page.locator('[role="tab"][tabindex="0"]')).to_have_count(1)
        tab.press('Tab')
        expect(tab).not_to_be_focused()
        page.keyboard.press('Shift+Tab')
        expect(tab).to_be_focused()
        page.keyboard.press('Shift+Tab')
        expect(tab).not_to_be_focused()
        page.keyboard.press('Tab')
        expect(tab).to_be_focused()

    help_button = page.get_by_role('group', name='Workstation controls').get_by_role('button', name='Help', exact=True)
    help_button.press('Enter')
    item = page.get_by_role('button', name='Panel help…', exact=True)
    expect(item).to_be_visible()
    # The popup's first pass sizes the area before egui settles its interaction layer.
    page.evaluate('new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))')
    item.press('Enter')
    help_dialog = page.get_by_role('dialog', name='Panel help', exact=True)
    expect(help_dialog).to_have_count(1, timeout=15000)
    assert ax_property(ax_node(cdp, 'dialog', 'Panel help'), 'modal') is True
    close = help_dialog.get_by_role('button', name='Close', exact=True)
    expect(close).to_be_focused()
    # The modal can receive DOM focus during its sizing pass.
    page.evaluate('new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))')
    close.press('Enter')
    expect(help_dialog).to_have_count(0, timeout=15000)
    connection.press('Enter')
    dialog.get_by_role('button', name='Disconnect', exact=True).press('Enter')
    connect.press('Enter')
    if token_details.get_attribute('aria-expanded') != 'true':
        token_details.press('Space')
    clear = dialog.get_by_role('button', name='Clear token', exact=True)
    expect(clear).to_be_visible()
    clear.press('Enter')
    expect(clear).to_have_count(0)
    expect(token).to_have_value('')
    authorization.clear()
    confirm.press('Enter')
    expect(connection).to_be_visible(timeout=15000)
    connection.press('Enter')
    expect(select).to_be_enabled(timeout=15000)
    assert authorization and all(value is None for value in authorization)

    # A denied capabilities request should expose the masked input directly.
    dialog.get_by_role('button', name='Disconnect', exact=True).press('Enter')
    page.route('**/backend-capabilities', lambda route: route.fulfill(status=403), times=1)
    connect.press('Enter')
    if token_details.get_attribute('aria-expanded') == 'true':
        token_details.press('Space')
    expect(token).to_have_count(0)
    confirm.press('Enter')
    button('Reconnect…').press('Enter')
    expect(token).to_be_visible()
    expect(token).to_have_attribute('type', 'password')
    assert 'Bridge access denied' in dialog.aria_snapshot()
    token.focus()
    page.keyboard.insert_text(f'  {fixture_token}  ')
    expect(token).to_have_value(f'  {fixture_token}  ')
    assert fixture_token not in str(ax_tree(cdp))
    authorization.clear()
    # The denied attempt opened only the first socket of the fixture's
    # restricted/full pair. Reconnect starts a fresh pair.
    fixture.events = 0
    dialog.get_by_role('button', name='Reconnect', exact=True).press('Enter')
    expect(connection).to_be_visible(timeout=15000)
    connection.press('Enter')
    expect(select).to_be_enabled(timeout=15000)
    assert f'Bearer {fixture_token}' in authorization
    assert fixture.writes == [], fixture.writes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', required=True)
    parser.add_argument('--chromium', required=True)
    args = parser.parse_args()
    if urlsplit(args.url).hostname != '127.0.0.1':
        parser.error('serve a task-owned browser build on loopback')
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=args.chromium, headless=True,
            args=['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--disable-dev-shm-usage'])
        page = browser.new_page(viewport={'width': 1280, 'height': 850})
        errors = []
        page.on('pageerror', lambda error: errors.append(str(error)))
        try:
            run(page, args.url)
            assert not errors, errors
        finally:
            page.close()
            browser.close()
        print('Chromium accessibility tree and keyboard flow passed')


if __name__ == '__main__':
    main()
