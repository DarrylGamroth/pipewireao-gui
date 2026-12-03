"""Verify simulator receipts across a delayed paint, socket close, and session switch."""

import json
import struct
from urllib.parse import urlsplit

from browser_fixture import Fixture, fields, long, response, text
from dm_deadline_case import DM_CONFIG, DmFixture
from live_review import state, wait_state, open_connection, connect
from review import click
from rtc_deadline_case import advance_clock, open_clocked_browser, pause_frames, wait_message
from rtc_ui_review import edit_numeric

CONFIG = DM_CONFIG + """  - id: simulator
    kind: node_properties
    title: Fixture simulation
    source: {node_name: fixture-queue, media_name: pixels}
    properties: [{name: fixture.property, title: Fixture property}]
    simulator_settings: true
    egui: {open_on_start: true}
"""
CHOICE = 'PipeWire only · Receipt test'
REJECTED = 'Fixture declined the rebuild'
JOB_ID = 'fixture-rebuild'


class ManagementFixture(DmFixture):
    def __init__(self, page):
        super().__init__(page)
        self.config = CONFIG
        self.pending = {}
        self.operations = []
        for path in ('**/backend-capabilities', '**/backend-capabilities?attachment=*'):
            page.route(path, lambda route: Fixture.resource(
                route, '{"native_parity":true,"engineering_controls":false}'))
        page.route('**/view-config.yaml?attachment=*', lambda route: Fixture.resource(route, CONFIG))

    def selected_events(self, route, event):
        route.send(event(long(0), 6, long(self.rtc_generation), text(self.session['session_id']),
                         text('a' * 48)))

    def socket(self, route):
        url = urlsplit(route.url)
        if url.path == '/events' and url.query:
            self.events = 1
        if url.path not in ('/management', '/sessions'):
            return super().socket(route)
        sessions = url.path == '/sessions'
        ready = dict(event='Ready')
        if not sessions:
            ready.update(catalog_available=True, simulator_available=True)
        route.send(response(ready, sessions=sessions))

        def request(data):
            correlation, metadata = fields(data)[1:3]
            identity, = struct.unpack('<Q', correlation[1])
            action = json.loads(metadata[1][:-1])
            operation = action['operation']
            if operation == 'Simulator':
                operation = action['request']['operation']
            self.operations.append((url.query, operation, action))
            if operation == 'Refresh':
                event = dict(event='Choices', error=None,
                             choices=[dict(kind='Standalone', id=1, label='Receipt test')])
            elif operation == 'Select':
                event = dict(event='Selected', selection=dict(choice_id=1,
                             attachment='c' * 48, session=None))
            elif operation == 'Catalog':
                event = dict(event='Catalog', page=dict(items=[], next_after_sequence=None))
            elif operation == 'BindRtc':
                event = dict(event='RtcBound', fence=action['fence'])
            elif operation == 'Describe':
                description = dict(session_id=self.session['session_id'],
                                   configuration_sha256='b' * 64, package={},
                                   settings={'gain': 1.0},
                                   schema=dict(type='object', properties={
                                       'gain': dict(type='number', title='Fixture gain')}))
                event = dict(event='SimulatorDescription', description=description)
            elif operation in ('Rebuild', 'Job'):
                assert operation not in self.pending, self.operations
                assert not url.query, self.operations
                self.pending[operation] = (route, identity)
                return
            else:
                raise AssertionError(action)
            route.send(response(event, identity, sessions=sessions))
        route.on_message(request)

    def deliver(self, operation, event):
        route, identity = self.pending[operation]
        route.send(response(event, identity))
        return route


def job(state):
    return dict(event='SimulatorJob', job=dict(id=JOB_ID, state=state, error=None, locator=None,
                                             session_id=None, stage=None))


def simulator(page):
    return state(page)['simulators'][0]


def wait_request(page, fixture, operation):
    for _ in range(100):
        if operation in fixture.pending:
            return
        page.wait_for_timeout(40)
    raise AssertionError((operation, fixture.operations, simulator(page)))


def management_receipt(page, url, mode):
    fixture = ManagementFixture(page)
    open_clocked_browser(page, url)
    connect(page)
    wait_state(page, 'state.backend?.bound && state.rtc.graph_session_matches')
    click(page, 'Fixture simulation', side='tree', settled=True)
    click(page, 'Startup settings', side='settings', settled=True)
    wait_state(page, "state.simulators[0]?.status === 'Startup settings loaded'")
    edit_numeric(page, 'Fixture gain', 2.0)
    click(page, 'Apply and restart', side='settings', settled=True)
    wait_request(page, fixture, 'Rebuild')
    before = state(page)['generation']

    if mode in ('completed', 'late-paint'):
        fixture.deliver('Rebuild', job('queued'))
        wait_state(page, "state.simulators[0]?.job?.state === 'queued'")
        wait_request(page, fixture, 'Job')
        count = pause_frames(page, '/management')
        route = fixture.deliver('Job', job('complete'))
        wait_message(page, '/management', count)
        assert simulator(page)['job']['state'] == 'queued'
        if mode == 'completed':
            route.close()
            page.wait_for_function("receiptClock.closes['/management'] === 1", polling=10)
            # The background timer must apply the queued completion before close
            # while the paint evidence still shows the old foreground frame.
            page.evaluate("""() => {
                receiptClock.hidden = true;
                document.dispatchEvent(new Event('visibilitychange'));
            }""")
            page.wait_for_function("""() => !receiptClock.sockets
                .find(socket => new URL(socket.url).pathname === '/management').onmessage""",
                                   polling=10, timeout=5000)
            assert simulator(page)['job']['state'] == 'queued'
            page.evaluate("""() => {
                receiptClock.hidden = false;
                document.dispatchEvent(new Event('visibilitychange'));
            }""")
        advance_clock(page, 151000 if mode == 'late-paint' else 0)
        wait_state(page, "state.simulators[0]?.job?.state === 'complete'")
    elif mode == 'rejected':
        count = pause_frames(page, '/management')
        route = fixture.deliver('Rebuild', dict(event='Error', kind='Rejected', detail=REJECTED))
        wait_message(page, '/management', count)
        route.close()
        page.wait_for_function("receiptClock.closes['/management'] === 1", polling=10)
        advance_clock(page, 0)
        wait_state(page, f"state.simulators[0]?.status === {json.dumps(REJECTED)}")
    elif mode == 'mismatched':
        fixture.deliver('Rebuild', dict(event='Catalog', page=dict(items=[], next_after_sequence=None)))
        wait_state(page, "state.simulators[0]?.status.includes('Unexpected management response kind')")
    else:
        assert mode == 'missing'

    open_connection(page)
    click(page, CHOICE, settled=True)
    wait_state(page, f"state.generation > {before} && state.configuration_ready && state.status === 'Connected'")
    result = simulator(page)
    if mode in ('completed', 'late-paint'):
        assert result['job']['id'] == JOB_ID and result['job']['state'] == 'complete', result
    elif mode == 'rejected':
        assert result['status'] == REJECTED and result['job'] is None, result
    else:
        assert 'Unknown rebuild outcome' in result['status'] and result['job'] is None, result
    rebuilds = [(query, action) for query, operation, action in fixture.operations if operation == 'Rebuild']
    assert len(rebuilds) == 1 and rebuilds[0][0] == '', fixture.operations
    assert rebuilds[0][1]['request']['arguments']['settings'] == {'gain': 2.0}, rebuilds
    assert not fixture.offsets
    return dict(status=result['status'], job=result['job'], rebuilds=len(rebuilds))


def management_receipts(new, url):
    results = {}
    for mode in ('completed', 'late-paint', 'rejected', 'missing', 'mismatched'):
        context, page = new()
        try:
            results[mode] = management_receipt(page, url, mode)
        finally:
            context.close()
    return results
