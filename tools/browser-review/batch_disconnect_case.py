"""Verify terminal transaction receipts through browser teardown and RTC selection."""

import json
import struct
from urllib.parse import urlsplit

from playwright.sync_api import TimeoutError, expect

from browser_fixture import Fixture, boolean, fields, long, pod, pod_id, record, response, text
from dm_deadline_case import DmFixture
from live_review import state, wait_state, open_connection, connect, open_event_log, open_menu, wait_connection_closed
from review import click, painted, text_at
from rtc_deadline_case import advance_clock, open_clocked_browser, pause_frames, wait_message
from rtc_ui_review import submit_transaction

PARAMETERS = ('first', 'second')
CONFIG = 'schema_version: 11\nsession: {label: fixture, graphs: [dm]}\nview: []\nparameter:\n' + ''.join(
    f"""  - title: Fixture {name}
    graph: dm
    parameter: {name}
    shape: [1]
    layout: column-major
    schema: fixture/array/1
""" for name in PARAMETERS
)
REPLACEMENT = 'b9d170e2-e1e7-4cdd-a15e-f994dc4b2455'


class BatchFixture(DmFixture):
    def __init__(self, page):
        super().__init__(page)
        self.config = CONFIG
        self.transport = 'tooltips'
        self.writes = []
        self.prepared = []
        self.selection_error = None
        self.lifecycle = 4
        self.observers = {}
        self.attachment = 'c' * 48
        self.selected_from = []
        self.configurations = []
        self.released = []
        self.replacement = dict(self.session, session_id=REPLACEMENT, owner_pid=124, incarnation=6)
        self.hint = {key: self.replacement[key] for key in (
            'label', 'session_id', 'owner_pid', 'incarnation', 'node_name'
        )}
        self.catalog = [
            dict(id=name, content_oid='a' * 40, commit_oid='b' * 40, object_format='sha1',
                 sequence=index, manifest=dict(
                     label=f'Catalog {name}', scope=dict(graph='dm', parameter=name),
                     schema='fixture/array/1',
                     preparation=dict(target_type='Float32', target_shape=[1])))
            for index, name in enumerate(PARAMETERS, 1)
        ]
        for path in ('**/backend-capabilities', '**/backend-capabilities?attachment=*'):
            page.route(path, lambda route: Fixture.resource(
                route, '{"native_parity":true,"engineering_controls":false}'))
        page.route('**/view-config.yaml?attachment=*', lambda route: Fixture.resource(route, CONFIG))

    def graph_registry(self):
        graph = record(pod_id(11), long(110), text('dm'), text('Data/Filter'), text('running'),
                       text('fixture'), long(1), long(0), text(''), text(''))
        return super().graph_registry(extra_nodes=(graph,))

    def socket(self, route):
        url = urlsplit(route.url)
        if url.path == '/events':
            self.observers[url.query] = route
            if url.query:
                if url.query != 'attachment=' + self.attachment:
                    return
                self.events = 1
        if url.path not in ('/sessions', '/management'):
            return super().socket(route)
        sessions = url.path == '/sessions'
        ready = dict(event='Ready')
        if not sessions:
            ready.update(catalog_available=True, simulator_available=False)
        route.send(response(ready, sessions=sessions))

        def request(data):
            envelope = fields(data)
            correlation, metadata = envelope[1:3]
            identity, = struct.unpack('<Q', correlation[1])
            action = json.loads(metadata[1][:-1])
            operation = action['operation']
            if operation == 'Refresh':
                event = dict(event='Choices', error=None, choices=[
                    dict(kind='Session', id=1, hint=self.hint, detail='Replacement fixture RTC')])
            elif operation == 'Select':
                assert action['choice_id'] == 1, action
                self.selected_from.append(action.get('current_attachment'))
                if self.selection_error:
                    event = dict(event='Error', detail=self.selection_error)
                else:
                    self.session = self.replacement
                    event = dict(event='Selected', selection=dict(
                        choice_id=1, attachment=self.attachment, session=self.hint))
            elif operation == 'Configure':
                source, catalogs = fields(pod(*envelope[3]))
                assert source == (8, CONFIG.encode() + b'\0'), source
                assert fields(pod(*catalogs)) == []
                self.configurations.append((action['attachment'], route, identity))
                return
            elif operation == 'Release':
                attachment = action['attachment']
                self.released.append(attachment)
                event = dict(event='Released', attachment=attachment)
            elif operation == 'Catalog':
                event = dict(event='Catalog', page=dict(items=self.catalog, next_after_sequence=None))
            elif operation == 'BindRtc':
                event = dict(event='RtcBound', fence=action['fence'])
            elif operation == 'Prepare':
                selection = action['selection']
                assert selection['id'] in PARAMETERS, action
                self.prepared.append(selection['id'])
                event = dict(event='Prepared', token=len(self.prepared), selection=selection,
                             preview=dict(file='fixture.fits', dataset='Image', source_type='F32',
                                          shape=[1], units=None, attributes={}))
            else:
                raise AssertionError(action)
            route.send(response(event, identity, sessions=sessions))
        route.on_message(request)

    def complete_configuration(self, attachment):
        _, route, identity = self.configurations[-1]
        route.send(response(dict(event='Selected', selection=dict(
            choice_id=1, attachment=attachment, session=self.hint)), identity, sessions=True))

    def rtc_socket(self, route):
        session = self.session
        session_id = session['session_id']
        self.rtc_generation += 1
        generation = long(self.rtc_generation)

        def event(correlation, opcode, *body):
            return record(generation, correlation, pod_id(opcode), *body)

        def reply(correlation, request_id, result, accepted=True):
            body = record(boolean(accepted), request_id, text(session_id), pod_id(self.lifecycle), result)
            return event(correlation, 3, record(pod_id(1), generation, body))

        identity = record(text(session['label']), text(session_id), pod_id(session['owner_pid']),
                          long(session['incarnation']), text(session['remote']), text(session['node_name']))
        selected = record(identity, pod_id(session['global_id']), long(session['object_serial']),
                          long(session['query_token']), pod_id(4))
        route.send(event(long(0), 1, selected))
        route.send(event(long(0), 6, generation, text(session_id), text('a' * 48)))

        def request(data):
            supplied, correlation, operation, *body = fields(data)
            assert pod(*supplied) == generation
            opcode, = struct.unpack('<I', operation[1])
            correlation = pod(*correlation)
            if opcode == 1:
                route.send(event(correlation, 2, boolean(True)))
                return
            request_id, _, _, command = fields(pod(*body[0]))
            tag, *arguments = fields(pod(*command))
            command_id, = struct.unpack('<I', tag[1])
            request_id = pod(*request_id)
            if opcode == 5:
                assert command_id == 7
                graph, parameter = arguments[:2]
                assert graph[1] == b'dm\0'
                name = parameter[1][:-1].decode()
                receipt = record(pod_id(7), text('dm'), text(name), pod(1), boolean(False))
                accepted = reply(correlation, request_id, record(pod_id(1), pod_id(4), receipt))
                rejected = reply(correlation, request_id,
                                 record(pod_id(2), text('parameter'), text('Fixture rejected update')),
                                 accepted=False)
                failed = reply(correlation, request_id,
                               record(pod_id(2), text('parameter'), text('Readback failed')),
                               accepted=True)
                self.writes.append((session_id, name, route, accepted, rejected, failed))
                return
            assert opcode == 2, (opcode, body)
            if command_id == 1:
                result = record(pod_id(1), pod_id(self.lifecycle), boolean(self.lifecycle == 4), long(1), long(0), long(0))
            elif command_id == 2:
                result = record(pod_id(2), record())
            else:
                assert command_id == 3 and arguments == [(8, b'dm\0')], (command_id, arguments)
                result = record(pod_id(3), text('dm'), record())
            route.send(reply(correlation, request_id, record(pod_id(1), pod_id(1), result)))
        route.on_message(request)


def wait_writes(page, fixture, count):
    for _ in range(100):
        if len(fixture.writes) >= count:
            return fixture.writes[count - 1]
        page.wait_for_timeout(40)
    raise AssertionError((count, fixture.writes, state(page)))


def switch_session(page):
    before = state(page)['generation']
    open_connection(page)
    text_at(page, 'Replacement fixture RTC')
    click(page, 'Connect', settled=True)
    try:
        return wait_state(page, f'state.generation > {before} && state.configuration_ready'
                          f' && state.rtc.fresh_status && state.rtc.selected_uuid === {json.dumps(REPLACEMENT)}'
                          ' && state')
    except TimeoutError as error:
        raise AssertionError(state(page)) from error


def batch_disconnect(page, url, mode):
    fixture = BatchFixture(page)
    original = fixture.session['session_id']
    open_clocked_browser(page, url)
    connect(page)
    wait_state(page, 'state.backend.bound && state.rtc.graph_session_matches && state.rtc.fresh_status')
    click(page, 'Transaction', side='tree', settled=True)
    for index, name in enumerate(PARAMETERS, 1):
        click(page, 'Select target', side='display', settled=True)
        click(page, f'Fixture {name}', settled=True)
        click(page, 'Select artifact', side='display', settled=True)
        click(page, f'Catalog {name}', settled=True)
        wait_state(page, f'state.backend.prepared.length === {index} && !state.backend.busy')
        click(page, '+ Add', side='display', settled=True)
    submit_transaction(page)
    _, _, route, accepted, rejected, failed = wait_writes(page, fixture, 1)
    if mode == 'final':
        route.send(accepted)
        _, _, route, accepted, *_ = wait_writes(page, fixture, 2)
    expected = {
        'accepted': '1 of 2 operations acknowledged; 1 not sent',
        'final': 'All 2 operations acknowledged.',
        'rejected': 'Update 1 — Rejected by owner: Fixture rejected update. 0 of 2 operations acknowledged; 1 not sent',
        'failed': ('Update 1 — Accepted operation failed: Readback failed. '
                   'Read back the current value before resubmitting. 0 of 2 operations acknowledged; 1 not sent'),
        'missing': 'Update 1 has an unknown outcome:',
    }[mode]
    if mode != 'missing':
        count = pause_frames(page, '/rtc')
        route.send({'rejected': rejected, 'failed': failed}.get(mode, accepted))
        wait_message(page, '/rtc', count)
        route.close()
        page.wait_for_function("receiptClock.closes['/rtc'] === 1", polling=10)
        advance_clock(page, 0)
        wait_state(page, 'state.backend.disconnected_batch_status')
    replacement = switch_session(page)
    summary = replacement['backend']['disconnected_batch_status']
    assert original in summary and REPLACEMENT not in summary and expected in summary, summary
    if mode == 'missing':
        assert '0 of 2 operations acknowledged; 1 not sent' in summary, summary
    assert replacement['backend']['batch'] is None
    mutations = [(session, name) for session, name, *_ in fixture.writes]
    assert mutations == [(original, name) for name in PARAMETERS[:2 if mode == 'final' else 1]], mutations
    history = [entry for entry in replacement['rtc']['history'] if 'command: Parameter {' in entry]
    assert len(history) == len(mutations), history
    for outcome in history:
        assert original in outcome and REPLACEMENT not in outcome, outcome
    assert history[-1].startswith(dict(accepted='Accepted', final='Accepted',
                                       rejected='Rejected', failed='Rejected', missing='Unknown')[mode]), history
    click(page, 'Transaction', side='tree', settled=True)
    text_at(page, summary, side='display')
    return dict(status=summary, writes=mutations)


def batch_disconnects(new, url):
    results = {}
    for mode in ('accepted', 'rejected', 'failed', 'final', 'missing'):
        context, page = new()
        try:
            results[mode] = batch_disconnect(page, url, mode)
        finally:
            context.close()
    return results


def open_view_configuration(page):
    open_menu(page, 'File')
    menu_item = page.get_by_role('button', name='Open view configuration…', exact=True)
    expect(menu_item).to_be_enabled()
    with page.expect_file_chooser(timeout=5000) as chooser:
        click(page, 'Open view configuration…', settled=True)
    chooser.value.set_files(dict(name='fixture.yaml', mimeType='text/yaml', buffer=CONFIG.encode()))


def wait_configuration(page, fixture, count):
    for _ in range(100):
        if len(fixture.configurations) == count:
            return fixture.configurations[-1][0]
        page.wait_for_timeout(40)
    raise AssertionError((count, fixture.configurations, state(page)))


def cancel_late_configuration(page, fixture, connected):
    open_view_configuration(page)
    open_connection(page)
    text_at(page, 'Select a session or Standalone to load these operator views')
    previous_attachment = fixture.attachment
    fixture.attachment = 'b' * 48
    click(page, 'Connect', settled=True)
    assert wait_configuration(page, fixture, 1) == fixture.attachment
    picker = page.get_by_role('dialog', name='Connection', exact=True)
    picker.get_by_role('button', name='Cancel', exact=True).press('Enter')
    wait_connection_closed(page)
    rtc_generation = fixture.rtc_generation
    cancelled_attachment = 'e' * 48
    cancelled_query = 'attachment=' + cancelled_attachment
    fixture.complete_configuration(cancelled_attachment)
    for _ in range(100):
        if cancelled_attachment in fixture.released or cancelled_query in fixture.observers:
            break
        page.wait_for_timeout(40)
    assert cancelled_query not in fixture.observers, 'Cancelled Configure opened a new connection'
    assert fixture.attachment in fixture.released and cancelled_attachment in fixture.released, fixture.released
    assert fixture.rtc_generation == rtc_generation
    current = state(page)
    assert current['generation'] == connected['generation']
    assert current['rtc']['selected_uuid'] == connected['rtc']['selected_uuid']
    assert current['rtc']['fresh_status']
    fixture.attachment = previous_attachment


def connection_workflow(page, url):
    fixture = BatchFixture(page)
    original = fixture.session['session_id']
    page.goto(url)
    page.wait_for_function("document.getElementById('paint-evidence')?.textContent")
    page.wait_for_timeout(500)
    idle_paints = page.evaluate("""() => new Promise(resolve => {
        let paints = 0;
        const observer = new MutationObserver(() => paints++);
        observer.observe(document.getElementById('paint-evidence'), { childList: true });
        setTimeout(() => {
            observer.disconnect();
            resolve(paints);
        }, 500);
    })""")
    assert idle_paints <= 2, f'Disconnected workspace repainted {idle_paints} times in 500 ms'
    open_event_log(page)
    text_at(page, 'No events recorded')
    connect(page)
    before = wait_state(page, "state.status === 'Connected' && state.rtc.fresh_status && state")
    cancel_late_configuration(page, fixture, before)
    fixture.selection_error = 'Fixture session disappeared'
    open_connection(page)
    click(page, 'Connect', settled=True)
    text_at(page, fixture.selection_error)
    current = state(page)
    assert current['generation'] == before['generation']
    assert current['rtc']['selected_uuid'] == original and current['rtc']['fresh_status']

    page.keyboard.press('Escape')
    wait_connection_closed(page)
    open_event_log(page)
    columns = [text_at(page, heading) for heading in ('Time (UTC)', 'Source', 'Message')]
    assert columns[0]['x'] < columns[1]['x'] < columns[2]['x'], columns
    text_at(page, 'fixture · Running')
    text_at(page, fixture.selection_error)
    viewport = page.viewport_size
    page.set_viewport_size(dict(width=470, height=850))
    click(page, '...')
    click(page, 'Undock')
    text_at(page, fixture.selection_error)
    page.set_viewport_size(viewport)
    title = text_at(page, 'Event log')
    page.mouse.move(title['x'], title['y'])
    page.mouse.down()
    page.mouse.move(title['x'] + 250, title['y'] + 160, steps=10)
    page.mouse.up()

    fixture.selection_error = None
    open_connection(page)
    click(page, 'Connect', settled=True)
    replacement = wait_state(page, f"state.generation > {before['generation']}"
                             f" && state.rtc.selected_uuid === {json.dumps(REPLACEMENT)}"
                             " && state.rtc.fresh_status && state.status === 'Connected' && state")
    attachment = fixture.observers['attachment=' + 'c' * 48]
    assert replacement['rtc']['state'] == 'Running'
    live_events = fixture.events
    attachment.close(code=1001, reason='Fixture observer stopped')
    wait_state(page, "state.status === 'Disconnected' && !state.rtc.connected && !state.rtc.fresh_status && state.rtc.state === null")
    text_at(page, 'Reconnect…')
    headline = 'Lost connection to the bridge'
    text_at(page, headline)
    assert sum(row['text'] == headline for row in painted(page)) == 1
    text_at(page, 'RTC state unknown')
    page.wait_for_timeout(500)
    assert fixture.events == live_events and fixture.lifecycle == 4
    click(page, 'Show Event log', settled=True)
    close_detail = 'Bridge WebSocket closed (code 1001): Fixture observer stopped'
    text_at(page, close_detail)
    click(page, 'Reconnect', settled=True)
    recovered = wait_state(page, f"state.generation > {replacement['generation']}"
                                 f" && state.rtc.selected_uuid === {json.dumps(REPLACEMENT)}"
                                 " && state.rtc.fresh_status && state.status === 'Connected' && state")
    assert recovered['rtc']['state'] == 'Running'
    assert not any(row['text'] == headline for row in painted(page))
    fixture.lifecycle = 5
    wait_state(page, "state.rtc.fresh_status && state.rtc.state === 'Fault'")
    open_event_log(page)
    fault = 'fixture · Running → Fault'
    latest = text_at(page, fault)
    text_at(page, 'fixture disconnected')
    page.mouse.move(latest['x'], latest['y'])
    page.mouse.wheel(0, -1200)
    text_at(page, 'Fixture session disappeared')
    page.wait_for_function("""JSON.parse(document.getElementById('paint-evidence').textContent)
        .some(entry => /^[0-9]{4}-[0-9]{2}-[0-9]{2}T.*Z$/.test(entry.text))""")
    with page.expect_download() as pending:
        click(page, 'Export log…')
    download = pending.value
    assert download.suggested_filename == 'event-log.txt'
    history = download.path().read_text(encoding='utf-8')
    assert history.index('Fixture session disappeared') < history.index(f'ERROR [RTC] {fault}')
    assert f'ERROR [Bridge] {close_detail}' in history
    assert 'INFO [PipeWire] Disconnected' in history
    assert 'INFO [RTC] fixture disconnected' in history

    # A restarted broker has lost its attachment registry. Require a new selection
    # before opening an RTC channel, even if the same RTC is still advertised.
    previous = 'attachment=' + fixture.attachment
    observer = fixture.observers[previous]
    fixture.attachment = 'd' * 48
    rtc_generation = fixture.rtc_generation
    observer.close(code=1001, reason='Fixture bridge restarted')
    click(page, 'Reconnect', settled=True)
    for _ in range(100):
        if fixture.observers[previous] != observer:
            break
        page.wait_for_timeout(50)
    retry = fixture.observers[previous]
    assert retry != observer
    retry.close(code=1008, reason='Unknown or retired session attachment')
    picker = page.get_by_role('dialog', name='Connection', exact=True)
    choice = picker.get_by_role('button', name='Connect to fixture', exact=True)
    choice.wait_for(state='visible', timeout=15000)
    picker.get_by_role('button', name='Cancel', exact=True).press('Enter')
    page.get_by_role('button', name='File', exact=True).press('Enter')
    expect(page.get_by_role('button', name='Open view configuration…', exact=True)).to_be_disabled()
    page.keyboard.press('Escape')
    click(page, 'Reconnect', settled=True)
    choice.wait_for(state='visible')
    assert fixture.rtc_generation == rtc_generation
    choice.press('Enter')
    restarted = wait_state(page, f"state.generation > {recovered['generation']}"
                           f" && state.rtc.selected_uuid === {json.dumps(REPLACEMENT)}"
                           " && state.rtc.fresh_status && state")
    assert 'attachment=' + fixture.attachment in fixture.observers
    assert fixture.selected_from[-1] is None

    open_view_configuration(page)
    assert wait_configuration(page, fixture, 2) == fixture.attachment
    fixture.attachment = 'f' * 48
    fixture.complete_configuration(fixture.attachment)
    wait_state(page, f"state.generation > {restarted['generation']}"
               f" && state.rtc.selected_uuid === {json.dumps(REPLACEMENT)} && state.rtc.fresh_status")
    assert 'attachment=' + fixture.attachment in fixture.observers
    assert not fixture.writes
    return dict(retained=original, recovered=recovered['rtc']['selected_uuid'], log_history=True,
                recovery_headline=headline, rtc_remained_running=True,
                cancelled_configuration_released=True, configuration_installed=True)
