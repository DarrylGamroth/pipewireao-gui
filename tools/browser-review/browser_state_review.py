"""Canvas regressions against mocked browser endpoints; no native RTC is contacted.

Requires the operational browser built with --features review and served at --url.
All HTTP resources and WebSockets are intercepted. Clock coverage deliberately
suppresses RAF and dispatches a simulated hidden-page transition; this is a
scheduler regression, not qualification of real browser visibility or suspension.
"""
import argparse
import json
import struct
import time
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from review import click, painted, text_at
from live_review import state, wait_state, connect, disconnect, open_menu, open_event_log
from browser_fixture import PIXELS, Fixture, install_browser_clock
from dm_deadline_case import dm_deadline, dm_drag

CONFIGURED_KEY = 'pipewireao-gui-workspace'
GRAPH_ONLY_KEY = CONFIGURED_KEY + '-graph-only'
NAVIGATION_KEY = 'pipewireao-gui-navigation-layout'
INSTRUMENT = '''schema_version: 11
session: {label: fixture}
view:
  - id: mirror
    kind: deformable_mirror_actuator_map
    title: Fixture mirror
    instrument: mirror
    native_demanded:
      expected_schema: fixture/command/1
      units: m OPD
      source: {node_name: fixture-queue, media_name: pixels}
    egui: {open_on_start: true}
'''

def workspace(period, tooltips=True):
    return dict(schema_version=8, view_kinds={}, view_presentations={},
                update_rate_millis=period, show_source_control_tooltips=tooltips,
                settings_layout=dict(preferred_width=410.0, collapsed=False))


def seed(page, configured=777, graph_only=67, tooltips=True):
    records = {CONFIGURED_KEY: workspace(configured), GRAPH_ONLY_KEY: workspace(graph_only, tooltips),
               NAVIGATION_KEY: dict(preferred_width=305.0, collapsed=False)}
    page.add_init_script('for (const [key,value] of Object.entries(' + json.dumps(records) +
                         ')) { if (localStorage.getItem(key) === null) localStorage.setItem(key, JSON.stringify(value)); }')


def attach(page, url):
    page.goto(url)
    page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60000)
    connect(page)
    wait_state(page, 'state.configuration_ready', timeout=15000)


def display_rate_settings(page):
    open_menu(page, 'Preferences')
    text_at(page, 'Display rate')


def saved_workspace(page, key):
    page.evaluate("key => localStorage.removeItem(key)", key)
    page.clock.fast_forward(31000)
    return page.wait_for_function(
        "key => JSON.parse(localStorage.getItem(key))?.tiles", arg=key
    ).json_value()


def panel(tiles, tab):
    return next(panel for panel in tiles['panels'] if panel['tab'] == tab)


def reconnect(page):
    disconnect(page)
    wait_state(page, "state.status === 'Disconnected' && !state.configuration_ready")
    connect(page)
    wait_state(page, "state.status === 'Connected' && state.configuration_ready")


def restore_without_tiles(page, url, tooltips):
    Fixture(page, config=None, transport='tooltips')
    seed(page, tooltips=tooltips)
    attach(page, url)
    open_event_log(page)
    page.wait_for_function("""JSON.parse(document.getElementById('paint-evidence').textContent)
        .some(entry => entry.text.includes('Using the default panel layout'))""")
    page.keyboard.press('Escape')
    click(page, 'Graph', side='tree', settled=True)
    click(page, 'fixture-queue', side='display', settled=True)
    page.mouse.click(1000, 270, button='right')
    if not any(entry['text'] == 'Direct node properties' for entry in painted(page)):
        click(page, 'Advanced', side='settings', settled=True)
    click(page, 'General', side='settings', settled=True)
    property_label = text_at(page, 'Fixture property', side='settings')
    page.mouse.move(property_label['x'], property_label['y'])
    tooltip = """JSON.parse(document.getElementById('paint-evidence').textContent)
        .some(entry => entry.text.includes('Description for the tooltip test'))"""
    if tooltips:
        page.wait_for_function(tooltip, timeout=5000)
    else:
        page.wait_for_timeout(1000)
        assert not page.evaluate(tooltip)


def workspace_reconnect(page, url, configured):
    install_browser_clock(page)
    if not configured:
        seed(page, configured=100)
    config = PIXELS.replace(
        '  - id: pixels',
        '''  - id: closed
    kind: ndarray
    title: Closed pixels
    source: {node_name: fixture-queue, media_name: pixels}
    egui: {open_on_start: false}
  - id: pixels'''
    ).replace('media_name: pixels}\n    egui: {open_on_start: true}',
               'media_name: pixels, optical_classification: fringed, trigger_state: low}\n'
               '    egui: {open_on_start: true}')
    fixture = Fixture(page, config=config if configured else None,
                      transport='selected' if configured else 'normal')
    attach(page, url)
    key = CONFIGURED_KEY if configured else GRAPH_ONLY_KEY
    if configured:
        wait_state(page, 'state.selected_frames[0]?.sequence === 90')
        tiles = saved_workspace(page, key)
        assert not panel(tiles, {'View': 'closed'})['visible'], tiles
        assert panel(tiles, {'View': 'pixels'})['visible'], tiles
        assert fixture.selections == [{'optical_classification': 'fringed', 'trigger_state': 'low'}]
    else:
        assert not fixture.subscriptions

    # Narrow tiles expose named actions for the same toolbar as the wide layout.
    page.set_viewport_size(dict(width=470, height=850))
    # Resizing can collapse panels into one tab stack with RTC Session active.
    # Select the panel the test is about to hide before opening its toolbar.
    text_at(page, '...')
    click(page, 'Fixture pixels' if configured else 'Graph', side='tree')
    selected = 'Fixture pixels' if configured else 'PipeWire graph'
    expect(page.get_by_role('tab', name=selected, exact=True)).to_have_attribute('aria-selected', 'true')
    click(page, '...')
    click(page, 'Hide panel')
    click(page, 'File inspection', side='tree')
    click(page, '...')
    click(page, 'Undock')
    title = text_at(page, 'File inspection')
    page.mouse.move(title['x'], title['y'])
    page.mouse.down()
    page.mouse.move(title['x'], title['y'] + 150, steps=10)
    page.mouse.up()
    page.wait_for_timeout(300)
    hidden = {'View': 'pixels'} if configured else 'Graph'
    before = saved_workspace(page, key)
    assert not panel(before, hidden)['visible'], before
    detached = panel(before, 'FitsInspection')
    assert detached['visible'] and detached['detached'] and detached['window_rect'], before

    subscriptions = fixture.subscriptions.copy()
    reconnect(page)
    page.wait_for_timeout(300)
    after = saved_workspace(page, key)
    assert panel(after, 'FitsInspection') == detached, (detached, after)
    assert not panel(after, hidden)['visible'], after
    assert fixture.subscriptions == subscriptions

    page.reload()
    page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60000)
    connect(page)
    wait_state(page, "state.status === 'Connected' && state.configuration_ready")
    page.wait_for_timeout(300)
    restored = saved_workspace(page, key)
    assert panel(restored, 'FitsInspection') == detached, (detached, restored)
    assert not panel(restored, hidden)['visible'], restored
    assert fixture.subscriptions == subscriptions
    if not configured:
        fixture.config = PIXELS
        reconnect(page)
        assert any(view['id'] == 'pixels' for view in state(page)['views'])
        display_rate_settings(page)
        text_at(page, '10 Hz')
        page.keyboard.press('Escape')
        changed = saved_workspace(page, CONFIGURED_KEY)
        assert panel(changed, {'View': 'pixels'})['visible'], changed
        assert not panel(changed, 'FitsInspection')['detached'], changed
    return dict(hidden=hidden, detached=detached['tab'], subscriptions=fixture.selections)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', required=True)
    parser.add_argument('--chromium', required=True)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--case', choices=('all', 'rate', 'persistence', 'clock', 'deadlines',
                                           'dm-deadline', 'sample-deadline', 'selection', 'workspace',
                                           'artifact-hdus', 'inspection-hdus', 'rtc-deadline',
                                           'http-deadlines', 'management-receipts',
                                           'batch-disconnect', 'connection', 'spectrum', 'focal-plane', 'chart-analysis', 'arrange-layout'), default='all')
    args = parser.parse_args()
    if not args.url.startswith('http://127.0.0.1:'):
        parser.error('serve a task-owned browser review build on loopback')
    args.output.mkdir(parents=True, exist_ok=True)
    errors, report = [], {}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True,
            args=['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--disable-dev-shm-usage'])
        def new():
            context = browser.new_context(viewport=dict(width=1700, height=1100))
            page = context.new_page()
            page.on('pageerror', lambda error: errors.append(str(error)))
            return context, page
        if args.case in ('all', 'rtc-deadline'):
            from rtc_deadline_case import rtc_deadlines
            report['rtc_deadlines'] = rtc_deadlines(new, args.url)
        if args.case in ('all', 'http-deadlines'):
            from http_deadline_case import http_deadlines
            report['http_deadlines'] = http_deadlines(new, args.url, INSTRUMENT)
        if args.case in ('all', 'batch-disconnect'):
            from batch_disconnect_case import batch_disconnects
            report['batch_disconnect'] = batch_disconnects(new, args.url)
        if args.case in ('all', 'connection'):
            from batch_disconnect_case import connection_workflow
            context, page = new()
            report['connection'] = connection_workflow(page, args.url)
            context.close()
        if args.case in ('all', 'management-receipts'):
            from management_receipts_case import management_receipts
            report['management_receipts'] = management_receipts(new, args.url)
        if args.case in ('all', 'artifact-hdus'):
            from artifact_hdus_case import artifact_hdus
            context, page = new()
            report['artifact_hdus'] = artifact_hdus(page, args.url, attach)
            context.close()
        if args.case in ('all', 'inspection-hdus'):
            from inspection_hdus_case import inspection_hdus
            context, page = new()
            report['inspection_hdus'] = inspection_hdus(page, args.url, attach)
            context.close()
        if args.case in ('all', 'chart-analysis'):
            from chart_analysis_case import chart_analysis
            context, page = new()
            report['chart_analysis'] = chart_analysis(page, args.url, attach)
            context.close()
        if args.case in ('all', 'focal-plane'):
            from focal_plane_case import focal_plane
            context, page = new()
            report['focal_plane'] = focal_plane(page, args.url, attach)
            context.close()
        if args.case in ('all', 'spectrum'):
            from spectrum_case import spectrum
            context, page = new()
            report['spectrum'] = spectrum(page, args.url, attach)
            context.close()
        if args.case in ('all', 'arrange-layout'):
            from arrange_layout_case import arranged_layout, workspace_controls
            context, page = new()
            workspace_controls(page, args.url, attach)
            context.close()
            context, page = new()
            report['arrange_layout'] = arranged_layout(page, args.url, attach, reconnect)
            context.close()
        if args.case in ('all', 'dm-deadline'):
            context, page = new()
            report['dm_drag'] = dm_drag(page, args.url)
            context.close()
            report['dm_deadline'] = []
            for elapsed_ms in (29999, 30000, 30001):
                context, page = new()
                report['dm_deadline'].append(dm_deadline(page, args.url, elapsed_ms))
                context.close()
        if args.case in ('all', 'rate'):
            for full in (False, True):
                context, page = new()
                fixture = Fixture(page, full=full)
                seed(page, configured=100)
                attach(page, args.url)
                deadline = time.monotonic() + 10
                while not fixture.subscriptions and time.monotonic() < deadline:
                    page.wait_for_timeout(100)
                assert fixture.subscriptions and set(fixture.subscriptions) == {100}, fixture.subscriptions
                display_rate_settings(page)
                text_at(page, '10 Hz')
                report['full_rate' if full else 'restricted_rate'] = fixture.subscriptions
                context.close()
        if args.case in ('all', 'sample-deadline'):
            from sample_deadline_case import rate_deadline, sample_deadline
            for full in (False, True):
                context, page = new()
                report['full_sample' if full else 'restricted_sample'] = sample_deadline(page, args.url, full)
                context.close()
            context, page = new()
            seed(page, configured=100)
            report['rate_deadline'] = rate_deadline(page, args.url)
            context.close()
        if args.case in ('all', 'selection'):
            for full in (False, True):
                context, page = new()
                config = PIXELS.replace('media_name: pixels}', 'media_name: pixels, optical_classification: fringed, trigger_state: low}')
                fixture = Fixture(page, full=full, config=config, transport='selected')
                attach(page, args.url)
                wait_state(page, 'state.selected_frames?.length === 1 && state.selected_frames[0].sequence === 90')
                first = state(page)
                assert not first['frames'], first
                assert struct.unpack('<f', bytes(first['selected_frames'][0]['first_bytes']))[0] == 90
                assert len(fixture.sample_routes) == 1, fixture.selections
                fixture.sample(fixture.sample_routes[0], 95)
                wait_state(page, 'state.selected_frames?.[0]?.sequence === 95')
                current = state(page)
                assert len(current['selected_frames']) == 1 and not current['frames'], current
                assert struct.unpack('<f', bytes(current['selected_frames'][0]['first_bytes']))[0] == 95
                fixture.sample_routes[0].close(code=1001, reason='Fixture sample socket closed')
                wait_state(page, 'state.selected_frames?.[0]?.sequence === 90')
                assert len(fixture.sample_routes) == 2, fixture.selections
                fixture.sample(fixture.sample_routes[1], 96)
                wait_state(page, 'state.selected_frames?.[0]?.sequence === 96')
                disconnect(page)
                wait_state(page, 'state.status === "Disconnected" && !state.frames.length && !state.selected_frames.length')
                report['full_selection' if full else 'restricted_selection'] = dict(selections=fixture.selections, sequences=[90,95,90,96], raw_retained=False)
                context.close()
        if args.case in ('all', 'persistence'):
            context, page = new()
            install_browser_clock(page)
            fixture = Fixture(page, config=None)
            seed(page)
            attach(page, args.url)
            display_rate_settings(page)
            text_at(page, '15 Hz')
            click(page, '15 Hz')
            click(page, '10 Hz')
            page.keyboard.press('Escape')
            page.clock.fast_forward(31000)
            page.wait_for_timeout(300)
            saved = page.evaluate('JSON.parse(localStorage.getItem(' + json.dumps(GRAPH_ONLY_KEY) + '))')
            configured = page.evaluate('JSON.parse(localStorage.getItem(' + json.dumps(CONFIGURED_KEY) + '))')
            assert saved['update_rate_millis'] == 100, saved
            assert saved['settings_layout']['preferred_width'] == 410.0, saved
            assert configured['update_rate_millis'] == 777, configured
            # Presentation persistence is independent of a live observation connection.
            disconnect(page)
            display_rate_settings(page)
            click(page, '10 Hz', settled=True)
            click(page, '15 Hz', settled=True)
            page.keyboard.press('Escape')
            page.clock.fast_forward(31000)
            page.wait_for_timeout(300)
            saved = page.evaluate('JSON.parse(localStorage.getItem(' + json.dumps(GRAPH_ONLY_KEY) + '))')
            assert saved['update_rate_millis'] == 67, saved
            page.reload()
            page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60000)
            connect(page)
            wait_state(page, 'state.configuration_ready')
            display_rate_settings(page)
            text_at(page, '15 Hz')
            report['graph_only_save_reload'] = dict(period=saved['update_rate_millis'], configured_preserved=True)
            context.close()
            for tooltips in (False, True):
                context, page = new()
                restore_without_tiles(page, args.url, tooltips)
                context.close()
            report['missing_layout_notice_and_tooltip_preference'] = True
        if args.case in ('all', 'workspace'):
            for configured in (False, True):
                context, page = new()
                report['configured_reconnect' if configured else 'graph_only_reconnect'] = (
                    workspace_reconnect(page, args.url, configured)
                )
                context.close()
        if args.case in ('all', 'clock'):
            context, page = new()
            # Suppress painting independently of timers after a synthetic visibility event.
            page.add_init_script('''(() => {
                const raf = window.requestAnimationFrame.bind(window);
                window.requestAnimationFrame = callback => raf(time => { if (!window.pauseFrames) callback(time); });
                Object.defineProperty(document, 'visibilityState', {get: () => window.pauseFrames ? 'hidden' : 'visible'});
            })();''')
            fixture = Fixture(page, config=INSTRUMENT)
            attach(page, args.url)
            page.wait_for_timeout(1500)
            before = fixture.instrument_reads
            assert before >= 1
            page.evaluate("window.pauseFrames = true; document.dispatchEvent(new Event('visibilitychange'))")
            page.wait_for_timeout(3300)
            assert fixture.instrument_reads >= before + 2, (before, fixture.instrument_reads)
            report['paused_frame_polling'] = dict(before=before, after=fixture.instrument_reads,
                boundary='simulated hidden event and suppressed RAF; real production timer and HTTP polling')
            context.close()
        if args.case in ('all', 'deadlines'):
            for mode, elapsed, detail in [('hold_ready', 16000, 'before Ready'),
                                         ('hold_request', 151000, 'outcome unknown')]:
                context, page = new()
                install_browser_clock(page)
                fixture = Fixture(page, config=None, transport=mode)
                attach(page, args.url)
                page.wait_for_timeout(300)
                count = len(fixture.requests)
                assert count == (0 if mode == 'hold_ready' else 1), fixture.requests
                assert all(path == '/sessions' for path, _ in fixture.requests), fixture.requests
                page.clock.fast_forward(elapsed)
                page.wait_for_timeout(300)
                assert any(detail in row['text'] for row in painted(page)), (detail, state(page).get('backend'))
                assert len(fixture.requests) == count, fixture.requests
                assert fixture.sockets.count('/management') == 1 and fixture.sockets.count('/sessions') == 1
                report[mode] = dict(requests=fixture.requests, diagnostic=detail, no_replay=True)
                context.close()
        assert not errors, errors
        report['page_errors'] = errors
        (args.output / 'results.json').write_text(json.dumps(report, indent=2) + '\n')
        browser.close()
    print(json.dumps(report))


if __name__ == '__main__':
    main()
