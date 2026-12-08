"""Exercise browser resource cancellation with real HTTP headers and body reads."""

import json
import struct
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

from browser_fixture import Fixture, PIXELS, fields, install_browser_clock, response
from live_review import state, wait_state, open_connection, open_event_log, connect, disconnect
from review import click, click_at, painted


class StalledResponses:
    def __init__(self):
        self.gates = {}
        gates = self.gates

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                phase, released, body = gates[self.path]
                if phase == 'headers':
                    released.wait()
                try:
                    self.send_response(200)
                    self.send_header('Content-Length', str(len(body)))
                    self.send_header('Access-Control-Allow-Origin', '*')
                    self.end_headers()
                    if phase == 'body':
                        self.wfile.write(body[:1])
                        self.wfile.flush()
                        released.wait()
                        body = body[1:]
                    self.wfile.write(body)
                except ConnectionError:
                    pass

            def log_message(self, *_args):
                pass

        self.server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def stall(self, phase, body):
        endpoint = f'/stall/{len(self.gates)}'
        gate = threading.Event()
        self.gates[endpoint] = (phase, gate, body.encode())
        return f'http://127.0.0.1:{self.server.server_port}{endpoint}', gate

    def close(self):
        for _, gate, _ in self.gates.values():
            gate.set()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()


def prepare(page, url):
    install_browser_clock(page)
    page.add_init_script("""(() => {
        const fetch = window.fetch.bind(window);
        window.resourceTrace = [];
        window.resourcePlan = {};
        window.fetch = request => {
            const url = new URL(request.url, location.href);
            if (!['/backend-capabilities', '/view-config.yaml', '/instrument-definition']
                     .includes(url.pathname) && !url.pathname.startsWith('/view-colormap/')) {
                return fetch(request);
            }
            const {pathname: path, search: query} = url;
            const entry = {path, query, aborted: request.signal.aborted};
            request.signal.addEventListener('abort', () => { entry.aborted = true; }, {once: true});
            const index = resourceTrace.filter(item => item.path === path).length;
            resourceTrace.push(entry);
            const plan = resourcePlan[path]?.[index];
            const result = plan?.url ? fetch(plan.url, {signal: request.signal}) : fetch(request);
            return result.then(response => {
                entry.response = response;
                if (plan?.late) {
                    const text = response.text.bind(response);
                    response.text = async () => {
                        const value = await text();
                        await new Promise(resolve => { entry.release = resolve; });
                        entry.completed = true;
                        return value;
                    };
                }
                return response;
            });
        };
    })()""")
    page.goto(url)
    page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60000)
    open_event_log(page)


def trace(page, path, check, index=0):
    page.wait_for_function(
        f"([path, index]) => {{ const r = resourceTrace.filter(e => e.path === path)[index]; "
        f"return r && ({check}); }}", arg=[path, index], timeout=6000)


def paint_contains(page, text):
    page.wait_for_function("""text => JSON.parse(document.getElementById('paint-evidence').textContent)
        .some(entry => entry.text.includes(text))""", arg=text, timeout=6000)


def serve(page, plan):
    page.evaluate("plan => { window.resourcePlan = plan; }", plan)


def configure_headers(page, url, server):
    path = '/backend-capabilities'
    stalled, _ = server.stall('headers', '{"native_parity":false}')
    Fixture(page, full=False)
    prepare(page, url)
    serve(page, {path: [{'url': stalled}]})
    connect(page)
    trace(page, path, '!r.response && !r.aborted')
    page.clock.fast_forward(15001)
    trace(page, path, 'r.aborted && !r.response')
    paint_contains(page, 'Browser configuration load timed out')
    assert not state(page)['configuration_ready']
    return dict(endpoint=path, abort=True, configuration_ready=False)


def configure_palette_body(page, url, server):
    capabilities = '/backend-capabilities'
    palette = '/view-colormap/0.yaml'
    blocked, release_capabilities = server.stall('headers', '{"native_parity":false}')
    stalled, _ = server.stall('body', 'fixture palette bytes')
    Fixture(page, full=False, config=PIXELS.replace('view:', 'colormap_files: [a.yaml]\nview:', 1))
    prepare(page, url)
    serve(page, {capabilities: [{'url': blocked}], palette: [{'url': stalled}]})
    connect(page)
    trace(page, capabilities, '!r.response && !r.aborted')
    page.clock.fast_forward(10000)
    release_capabilities.set()
    trace(page, palette, 'r.response?.bodyUsed && !r.aborted')
    page.clock.fast_forward(6000)
    trace(page, palette, 'r.aborted')
    paint_contains(page, 'Browser configuration load timed out')
    assert not state(page)['configuration_ready']
    return dict(endpoint=palette, abort=True, shared_configuration_budget=True)


def instrument_body(page, url, server, instrument_config):
    path = '/instrument-definition'
    stalled, _ = server.stall('body', '{}')
    retry, _ = server.stall('headers', '{}')
    Fixture(page, full=False, config=instrument_config)
    prepare(page, url)
    serve(page, {path: [{'url': stalled}, {'url': retry}]})
    connect(page)
    wait_state(page, 'state.configuration_ready')
    trace(page, path, 'r.response?.bodyUsed && !r.aborted')
    page.clock.fast_forward(15001)
    trace(page, path, 'r.aborted')
    paint_contains(page, 'Browser instrument metadata load timed out')
    trace(page, path, '!r.response && !r.aborted', index=1)
    return dict(endpoint=path, abort=True, in_flight_slot_reused=True)


def resume_before_timer(page, url, server):
    path = '/view-config.yaml'
    stalled, release_body = server.stall('body', PIXELS)
    Fixture(page, full=False)
    prepare(page, url)
    # Model a resumed fetch callback running before the throttled timeout.
    page.evaluate("() => { window.deferResourceTimers = true; }")
    serve(page, {path: [{'url': stalled}]})
    connect(page)
    trace(page, path, 'r.response?.bodyUsed && !r.aborted')
    page.clock.fast_forward(15001)
    assert page.evaluate("() => !resourceTrace.find(r => r.path === '/view-config.yaml').aborted")
    release_body.set()
    trace(page, path, 'r.aborted')
    paint_contains(page, 'Browser configuration load timed out')
    assert not state(page)['configuration_ready']
    return dict(expired_completion_rejected=True)


def reconnect(page, url):
    path = '/view-config.yaml'
    fixture = Fixture(page, full=False)
    prepare(page, url)
    serve(page, {path: [{'late': True}]})
    connect(page)
    trace(page, path, 'r.release && !r.aborted')
    disconnect(page)
    trace(page, path, 'r.aborted')
    fixture.config = PIXELS.replace('id: pixels', 'id: fresh')
    connect(page)
    fresh = wait_state(page, "state.configuration_ready && state.views.some(v => v.id === 'fresh') && state")
    page.evaluate("path => { resourceTrace.find(r => r.path === path).release(); }", path)
    trace(page, path, 'r.completed')
    page.clock.fast_forward(16000)
    trace(page, path, 'r.response?.bodyUsed && !r.aborted', index=1)
    current = state(page)
    assert current['generation'] == fresh['generation'] and current['configuration_ready'], current
    assert [view['id'] for view in current['views']] == ['fresh'], current
    return dict(old_request_aborted=True, late_completion=True, new_load_timer_cleared=True,
                generation=current['generation'])


def observer_disconnect(page, url, server, before_registry=False):
    path = '/view-config.yaml'
    stalled, _ = server.stall('body', PIXELS)
    fixture = Fixture(page, full=False)
    observers = []

    def observer(route):
        observers.append(route)
        if not before_registry:
            fixture.socket(route)

    page.route_web_socket('**/events', observer)
    prepare(page, url)
    serve(page, {path: [{'url': stalled}]})
    connect(page)
    trace(page, path, 'r.response?.bodyUsed && !r.aborted')
    if not before_registry:
        wait_state(page, "state.status === 'Connected'")
    observers[0].close(code=1001, reason='Fixture observer closed')
    trace(page, path, 'r.aborted')
    wait_state(page, "state.status === 'Disconnected' && !state.configuration_ready")
    if before_registry:
        open_connection(page)
    else:
        paint_contains(page, 'Lost connection to the bridge')
        click(page, 'Show Event log', settled=True)
    paint_contains(page, 'Bridge WebSocket closed (code 1001): Fixture observer closed')
    return dict(observer_close_aborted_configuration=True, visible_diagnostic=True)


def initial_observer_disconnect(page, url, server):
    return observer_disconnect(page, url, server, before_registry=True)


class SessionFixture(Fixture):
    def socket(self, route):
        url = urlsplit(route.url)
        if url.path == '/events' and url.query:
            self.events = 1  # Every selected-attachment socket uses the full profile.
        if url.path != '/sessions':
            return super().socket(route)
        route.send(response(dict(event='Ready'), sessions=True))

        def request(data):
            values = fields(data)
            identity = struct.unpack('<Q', values[1][1])[0]
            action = json.loads(values[2][1][:-1])
            if action['operation'] == 'Refresh':
                event = dict(event='Choices', error=None,
                             choices=[dict(kind='Standalone', id=1, label='Deadline test')])
            else:
                assert action == dict(operation='Select', choice_id=1), action
                event = dict(event='Selected', selection=dict(choice_id=1,
                             attachment='c' * 48, session=None))
            route.send(response(event, identity, sessions=True))
        route.on_message(request)


def replace_attachment(page, url, server, instrument_config):
    path = '/instrument-definition'
    stalled, _ = server.stall('body', '{}')
    SessionFixture(page, config=instrument_config)
    for endpoint in ('**/backend-capabilities', '**/backend-capabilities?attachment=*'):
        page.route(endpoint, lambda route: Fixture.resource(
            route, '{"native_parity":true,"engineering_controls":false}'))
    page.route('**/view-config.yaml?attachment=*', lambda route: Fixture.resource(route, PIXELS))
    prepare(page, url)
    serve(page, {path: [{'url': stalled}]})
    connect(page)
    before = wait_state(page, 'state.configuration_ready && state.status === "Connected" && state')
    trace(page, path, 'r.response?.bodyUsed && !r.aborted')
    open_connection(page)
    paint_contains(page, 'PipeWire only · Deadline test')
    click_at(page, next(row for row in painted(page) if 'PipeWire only · Deadline test' in row['text']))
    trace(page, path, 'r.aborted')
    trace(page, '/view-config.yaml', "r.query.startsWith('?attachment=') && r.response?.bodyUsed", index=1)
    current = wait_state(page, f"state.generation > {before['generation']} && state.configuration_ready && state")
    assert [view['id'] for view in current['views']] == ['pixels'], current
    return dict(old_instrument_aborted=True, selected_generation=current['generation'])


def http_deadlines(new, url, instrument_config):
    server = StalledResponses()
    try:
        cases = [(configure_headers, (server,)), (configure_palette_body, (server,)),
                 (instrument_body, (server, instrument_config)), (resume_before_timer, (server,)),
                 (reconnect, ()), (observer_disconnect, (server,)),
                 (initial_observer_disconnect, (server,)),
                 (replace_attachment, (server, instrument_config))]
        results = {}
        for case, args in cases:
            context, page = new()
            try:
                results[case.__name__] = case(page, url, *args)
            finally:
                context.close()
        return results
    finally:
        server.close()
