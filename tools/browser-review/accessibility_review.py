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
    connect.press('Enter')
    dialog = page.get_by_role('dialog', name='Connection', exact=True)
    expect(dialog).to_have_count(1)
    assert ax_property(ax_node(cdp, 'dialog', 'Connection'), 'modal') is True
    expect(connect).to_have_count(0)
    expect(page.get_by_role('navigation', name='Workspace')).to_have_count(0)
    expect(dialog.get_by_role('button', name='Connect', exact=True)).to_be_focused()
    token_details = dialog.get_by_role('button', name='Bridge token (if required)', exact=True)
    assert ax_property(ax_node(cdp, 'button', 'Bridge token (if required)'), 'expanded') is False
    token_details.press('Space')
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

    # An Enter intended for the text edit must never activate the next button
    # if a browser frame is delayed while the user tabs away.
    page.evaluate('window.deferUiFrame = true')
    page.keyboard.press('Enter')
    page.keyboard.press('Tab')
    expect(dialog.get_by_role('button', name='Cancel', exact=True)).to_be_focused()
    page.evaluate('''async () => {
        window.deferUiFrame = false;
        await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    }''')
    expect(dialog).to_have_count(1)
    page.keyboard.press('Escape')
    expect(dialog).to_have_count(0)
    expect(connect).to_be_focused()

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
    tab.press('ArrowLeft')
    expect(graph_tab).to_be_focused()
    expect(tab).to_have_attribute('aria-selected', 'true')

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
    close.press('Enter')
    expect(help_dialog).to_have_count(0, timeout=15000)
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
        run(page, args.url)
        assert not errors, errors
        print('Chromium accessibility tree and keyboard flow passed')


if __name__ == '__main__':
    main()
