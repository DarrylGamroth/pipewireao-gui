"""Exercise DM edit admission through the operational browser's RTC client."""

import hashlib
import json
import struct

from browser_fixture import Fixture, boolean, fields, long, pod, pod_id, record, registry, text
from live_review import state, wait_state, connect
from review import click, text_at
from rtc_ui_review import edit_numeric

OFFSET_SCHEMA = 'pipewireao/dm-offset-opd-um-f32/1'
EXPECTED_PISTON_VECTOR = (4, 6, struct.unpack('<f', struct.pack('<f', .001))[0])
DM_CONFIG = f'''schema_version: 11
session: {{label: fixture, instrument: owner, graphs: [dm]}}
view:
  - id: mirror
    kind: deformable_mirror_actuator_map
    title: Fixture mirror
    instrument: mirror
    native_demanded:
      expected_schema: fixture/command/1
      units: µm OPD
      source: {{node_name: fixture-queue, media_name: demanded}}
    native_engineering_offset:
      expected_schema: {OFFSET_SCHEMA}
      units: µm OPD
      source: {{node_name: fixture-queue, media_name: pixels}}
    native_shape_control:
      parameter:
        title: Offset
        graph: dm
        parameter: offset
        shape: [1]
        layout: column-major
        schema: {OFFSET_SCHEMA}
        units: µm OPD
'''


class DmFixture(Fixture):
    def __init__(self, page):
        self.session = dict(label='fixture', session_id='f01e93dc-89ab-4d72-a4c8-cb534bd70214',
                            owner_pid=123, incarnation=5, remote='fixture', node_name='fixture-rtc',
                            global_id=42, object_serial=420, query_token=9,
                            profile='pipewireao.rtc.session/1')
        self.enabled = False
        self.rtc_generation = 19
        self.held_status = None
        self.hold_attachment_status = False
        self.hold_selection = False
        self.selection = None
        self.offsets = []
        self.offset_replies = []
        definition = dict(
            schema_version=2, id='owner', calibration_identity='sha256:' + 64 * 'a',
            scientific_identity='sha256:' + 64 * 'b', wavefront_sensors={},
            deformable_mirrors={'mirror': dict(
                layout=dict(schema_version=1, name='Owner layout', command_order='Owner order',
                            axis_labels=['column', 'row'], grid_shape=[1, 1], command_positions=[[1, 1]]),
                units='µm OPD', command_scale_m=1e-6,
                limiter=dict(kind='amplitude', lower=[-1.0], upper=[1.0]),
                shape_control=dict(bases=[dict(
                    id='piston', name='Piston', units='µm OPD', coefficient_limit=0.05,
                    normalization='supplied', definition=dict(
                        kind='sampled', artifact_sha256=64 * 'a',
                        modes=[dict(name='Piston', values=[1.0])]))]))})
        self.instrument_json = json.dumps(definition)
        self.instrument_sha256 = hashlib.sha256(self.instrument_json.encode()).hexdigest()
        super().__init__(page, config=DM_CONFIG, instrument=json.dumps(dict(
            generation=1, session=self.session, json=self.instrument_json,
            sha256=self.instrument_sha256, error=None)))

    def graph_registry(self, extra_nodes=()):
        session = self.session
        info = {
            'node.name': session['node_name'],
            'object.serial': str(session['object_serial']),
            'pipewireao.rtc-control.protocol': 'pipewireao.rtc-control/1',
            'pipewireao.rtc-control.profile': session['profile'],
            'pipewireao.rtc-control.owner-pid': str(session['owner_pid']),
            'pipewireao.rtc-control.instance': str(session['incarnation']),
            'pipewireao.rtc.session.session-uuid': session['session_id'],
            'pipewireao.rtc.session.instrument': self.instrument_json,
            'pipewireao.rtc.session.instrument.sha256': self.instrument_sha256,
        }
        endpoint = record(
            pod_id(session['global_id']), long(session['object_serial']), text(session['node_name']),
            text('Application/Control'), text('running'), text(''), long(0), long(0),
            text(''), text(''), record(*(record(text(key), text(value)) for key, value in info.items())),
            pod(1), pod(1))
        return registry(extra_nodes=(endpoint, *extra_nodes))

    def initial_sample(self, route, selection):
        assert not selection, selection
        self.offset_source = route
        self.sample(route, 1, shape=(1,), schema=OFFSET_SCHEMA, value=0.0)

    def rtc_socket(self, route):
        session = self.session
        self.rtc_generation += 1
        generation = long(self.rtc_generation)
        # RTC adapter v1 is independent of the observation envelope.
        def event(correlation, opcode, *body):
            return record(generation, correlation, pod_id(opcode), *body)

        def reply(correlation, request_id, outcome, result):
            body = record(boolean(True), pod(*request_id), text(session['session_id']),
                          pod_id(4), record(pod_id(1), pod_id(outcome), result))
            return event(correlation, 3, record(pod_id(1), generation, body))

        identity = record(text(session['label']), text(session['session_id']),
                          pod_id(session['owner_pid']), long(session['incarnation']),
                          text(session['remote']), text(session['node_name']))
        selected = record(identity, pod_id(session['global_id']), long(session['object_serial']),
                          long(session['query_token']), pod_id(4))  # Running
        self.selection = (route, event(long(0), 1, selected))
        if not self.hold_selection:
            route.send(self.selection[1])
        self.selected_events(route, event)

        def request(data):
            supplied_generation, correlation, operation, *body = fields(data)
            assert pod(*supplied_generation) == generation
            opcode, = struct.unpack('<I', operation[1])
            correlation = pod(*correlation)
            if opcode == 1:  # Enable
                assert not self.enabled and body == [(2, struct.pack('<I', 1))], body
                self.enabled = True
                route.send(event(correlation, 2, boolean(True)))
                return
            if opcode == 3:  # DmOffset
                assert self.enabled and self.held_status
                _, view, source, vector = body
                assert pod(*view) == text('mirror')
                _, object_id, serial = fields(pod(*source))
                assert (pod(*object_id), pod(*serial)) == (long(10), long(100))
                assert vector[0] == 13  # Array of Float POD bodies
                self.offsets.append(struct.unpack('<IIf', vector[1]))
                request_id = fields(pod(*body[0]))[0]
                result = record(pod_id(7), text('dm'), text('offset'), pod(1), boolean(True))
                self.offset_replies.append(reply(correlation, request_id, 5, result))
                return
            assert opcode == 2, (opcode, body)
            request_id, _, _, command = fields(pod(*body[0]))
            tag, *arguments = fields(pod(*command))
            command_id, = struct.unpack('<I', tag[1])
            if command_id == 1:  # Status
                result = record(pod_id(1), pod_id(4), boolean(True), long(1), long(0), long(0))
            else:
                assert command_id == 3 and arguments == [(8, b'dm\0')], (command_id, arguments)
                result = record(pod_id(3), text('dm'), record())
            response = reply(correlation, request_id, 1, result)  # Observed
            if command_id == 1 and (self.hold_attachment_status or self.enabled) and self.held_status is None:
                self.held_status = (route, response)
            else:
                route.send(response)

        route.on_message(request)


    def selected_events(self, route, event):
        pass


def edit_fixture_piston(page):
    # The fixture's 0.05 µm coefficient limit yields a nanometre editor.
    # Enter 1 nm OPD and verify the resulting 0.001 µm OPD on the wire.
    text_at(page, 'Piston (nm OPD)', side='settings')
    edit_numeric(page, 'Piston', 1)


def dm_drag(page, url):
    """Keep the final slider position while the first edit awaits verification."""
    fixture = DmFixture(page)
    page.goto(url)
    page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60000)
    connect(page)
    wait_state(page, 'state.instrument_verified && state.rtc.graph_session_matches && !state.rtc.pending')
    click(page, 'Shape control', side='tree')
    wait_state(page, "state.rtc.dm_controls.some(c => c.observed.length === 1 && c.observed[0] === 0)")
    slider = page.get_by_role('slider').first
    rect = slider.bounding_box()
    y = rect['y'] + rect['height'] / 2
    page.mouse.move(rect['x'] + rect['width'] / 2, y)
    page.mouse.down()
    page.mouse.move(rect['x'] + rect['width'] * 0.64, y)
    wait_state(page, 'state.rtc.preflight_pending')
    first = state(page)['rtc']['dm_controls'][0]['draft'][0]
    assert slider.is_enabled(), 'RTC verification interrupted the active slider'
    page.mouse.move(rect['x'] + rect['width'] - 2, y, steps=4)
    page.mouse.up()
    wait_state(page, 'state.rtc.dm_controls[0].queued && state.rtc.dm_controls[0].draft[0] > 0.012')
    assert not fixture.offsets
    socket, reply = fixture.held_status
    socket.send(reply)
    wait_state(page, 'state.rtc.dm_issued && state.rtc.dm_controls[0].queued')
    assert fixture.offsets == [(4, 6, first)], fixture.offsets
    latest = state(page)['rtc']['dm_controls'][0]['draft'][0]
    socket.send(fixture.offset_replies[0])
    wait_state(page, '!state.rtc.pending && state.rtc.dm_controls[0].awaiting_observation')
    assert len(fixture.offsets) == 1
    fixture.sample(fixture.offset_source, 2, shape=(1,), schema=OFFSET_SCHEMA, value=first)
    wait_state(page, 'state.rtc.dm_issued.values[0] > 0.012')
    assert fixture.offsets == [(4, 6, first), (4, 6, latest)], fixture.offsets
    return dict(first=first, latest=latest)


def dm_deadline(page, url, elapsed_ms):
    page.add_init_script('''(() => {
        const now = performance.now.bind(performance);
        const raf = requestAnimationFrame.bind(window);
        const clock = window.dmDeadlineClock = {time: null, paused: false, rtcMessages: 0};
        Object.defineProperty(performance, 'now', {value: () => clock.time ?? now()});
        document.addEventListener('keydown', event => {
            if (event.ctrlKey && event.key === 'a' && clock.time === null) {
                // Fix the clock before the input changes, including live text edits before Enter.
                clock.time = (Math.ceil(now() / 1000) + 1) * 1000;
            }
        }, true);
        window.requestAnimationFrame = callback => {
            const run = time => { if (clock.paused) raf(run); else callback(time); };
            return raf(run);
        };
    })();''')
    fixture = DmFixture(page)
    page.goto(url)
    page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60000)
    # Count receipt in the page after Playwright installs its routed WebSocket.
    page.evaluate('''() => {
        const Socket = WebSocket;
        window.WebSocket = class extends Socket {
            constructor(url, ...args) {
                super(url, ...args);
                if (new URL(url).pathname === '/rtc') {
                    this.addEventListener('message', () => dmDeadlineClock.rtcMessages++);
                }
            }
        };
    }''')
    connect(page)
    wait_state(page, 'state.instrument_verified && state.rtc.graph_session_matches && !state.rtc.pending')
    click(page, 'Shape control', side='tree')
    wait_state(page, "state.rtc.dm_controls.some(c => c.observed.length === 1 && c.observed[0] === 0)")
    assert not fixture.enabled
    edit_fixture_piston(page)
    wait_state(page, 'state.rtc.preflight_pending')
    assert fixture.held_status and not fixture.offsets
    assert page.evaluate('dmDeadlineClock.time') is not None

    messages = page.evaluate('''() => {
        if (document.visibilityState !== 'visible') throw new Error('Expected the foreground service path');
        dmDeadlineClock.paused = true;
        return dmDeadlineClock.rtcMessages;
    }''')
    socket, reply = fixture.held_status
    socket.send(reply)
    page.wait_for_function('count => dmDeadlineClock.rtcMessages === count + 1',
                           arg=messages, polling=10, timeout=5000)
    before_resume = state(page)['rtc']
    assert before_resume['preflight_pending'] and before_resume['dm_controls'][0]['awaiting_observation']
    page.evaluate('''elapsed => {
        dmDeadlineClock.time += elapsed;
        dmDeadlineClock.paused = false;
    }''', elapsed_ms)
    wait_state(page, '!state.rtc.preflight_pending && (state.rtc.dm_issued || state.rtc.dm_controls.some(c => c.error))')
    result = state(page)['rtc']
    if elapsed_ms < 30000:
        assert fixture.offsets == [EXPECTED_PISTON_VECTOR], fixture.offsets
        assert result['dm_issued']['view'] == 'mirror', result
    else:
        assert not fixture.offsets, (elapsed_ms, fixture.offsets)
        assert result['dm_issued'] is None, result
        assert 'expired' in result['dm_controls'][0]['error'], result
    return dict(elapsed_ms=elapsed_ms, offset_messages=len(fixture.offsets))
