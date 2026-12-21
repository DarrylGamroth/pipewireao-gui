"""Mock HTTP and WebSocket endpoints for the operational browser reviews."""

import json
import struct
from urllib.parse import urlsplit

PIXELS = '''schema_version: 11
view:
  - id: pixels
    kind: ndarray
    title: Fixture pixels
    source: {node_name: fixture-queue, media_name: pixels}
    egui: {open_on_start: true}
'''


def install_browser_clock(page):
    page.clock.install()
    page.add_init_script("""(() => {
        const schedule = window.setTimeout.bind(window);
        const clear = window.clearTimeout.bind(window);
        const resourceTimers = new Map();
        let nextTimer = -1;
        // Playwright's virtual timer IDs exceed the i32 IDs returned by web-sys.
        window.setTimeout = (callback, delay, ...args) => {
            if (delay !== 15000) return schedule(callback, delay, ...args);
            const id = nextTimer--;
            const timer = schedule(() => {
                resourceTimers.delete(id);
                callback(...args);
            }, window.deferResourceTimers ? 60000 : delay);
            resourceTimers.set(id, timer);
            return id;
        };
        window.clearTimeout = id => {
            if (id >= 0) return clear(id);
            if (resourceTimers.has(id)) clear(resourceTimers.get(id));
            resourceTimers.delete(id);
        };
    })()""")


def pod(kind, body=b''):
    data = struct.pack('<II', len(body), kind) + body
    return data + bytes(-len(data) % 8)


def integer(value):
    return pod(4, struct.pack('<i', value))


def pod_id(value):
    return pod(3, struct.pack('<I', value))


def boolean(value):
    return pod(2, struct.pack('<I', value))


def long(value):
    return pod(5, struct.pack('<Q', value))


def text(value):
    return pod(8, value.encode() + b'\0')


def record(*values):
    return pod(14, b''.join(values))


def fields(data):
    length, kind = struct.unpack_from('<II', data)
    if kind != 14:
        raise AssertionError(('expected Struct', kind))
    result, at = [], 8
    while at < length + 8:
        size, kind = struct.unpack_from('<II', data, at)
        result.append((kind, data[at + 8:at + 8 + size]))
        at += (size + 15) & ~7
    assert at == length + 8
    return result


def envelope(kind, payload, request=0):
    return struct.pack('<4sHHQIIQ', b'PWAO', 5, kind, request, len(payload), 0, 9) + payload


def registry(control_revision=0, extra_nodes=(), revision=1):
    # Public v5 Registry rows, with exact serial and queue identity.
    node = record(pod(3, struct.pack('<I', 10)), long(100), text('fixture-queue'),
                  text('Data/Source'), text('running'), text('fixture'), long(control_revision),
                  long(0), text('pipewireao.queue'), text('pixels'))
    return record(long(revision), text('Connected'), pod(1), record(node, *extra_nodes), record(), record())


def tooltip_property():
    fields = [
        (1, pod(3, struct.pack('<I', 0x100))),
        (2, text('Fixture property')),
        (3, integer(0)),
        (7, text('Description for the tooltip test')),
    ]
    return pod(15, struct.pack('<II', 0x40001, 1) + b''.join(
        struct.pack('<II', key, 1) + value for key, value in fields))


def response(metadata, request=0, sessions=False):
    return record(long(20), long(request), text(json.dumps(metadata, separators=(',', ':'))),
                  pod(1 if sessions else 9))


class Fixture:
    def __init__(self, page, full=True, config=PIXELS, transport='normal', instrument=None):
        self.full, self.config, self.transport = full, config, transport
        self.events = 0
        self.requests, self.subscriptions, self.sockets = [], [], []
        self.instrument_reads = 0
        self.selections = []
        self.sample_routes = []
        self.sample_sources = {}
        page.route('**/backend-capabilities', lambda route: self.resource(
            route, json.dumps(dict(native_parity=full))))
        page.route('**/view-config.yaml', lambda route: self.resource(route, self.config))
        def serve_instrument(route):
            self.instrument_reads += 1
            self.resource(route, instrument)
        page.route('**/instrument-definition', serve_instrument)
        page.route_web_socket('**/*', self.socket)

    @staticmethod
    def resource(route, body):
        if body is None:
            route.fulfill(status=404, body='')
        else:
            route.fulfill(status=200, body=body, headers={'Content-Length': str(len(body.encode()))})

    def graph_registry(self):
        return registry(control_revision=int(self.transport == 'tooltips'))

    def observation_handshake(self, route, path, hello):
        route.send(envelope(1, hello))
        route.send(envelope(2, self.graph_registry()))

    def subscribed(self, route, request, selection):
        route.send(envelope(4, record(), request))
        self.initial_sample(route, selection)

    def update_rate(self, route, request, period):
        route.send(envelope(10, record(), request))

    def initial_sample(self, route, selection):
        if self.transport == 'selected':
            assert selection == dict(optical_classification='fringed', trigger_state='low'), selection
            self.sample(route, 90)

    def rtc_socket(self, route):
        # An instrument reference may start attachment even without session proof.
        route.on_message(lambda data: (_ for _ in ()).throw(AssertionError('unexpected RTC send')))

    def socket(self, route):
        path = urlsplit(route.url).path
        self.sockets.append(path)
        if path in ('/events', '/samples'):
            full = self.full
            if path == '/events':
                self.events += 1
                full = self.full and self.events % 2 == 0
            protocol = 'pipewireao-bridge.full.v5' if full else 'pipewireao-bridge.v5'
            maximum = 128 * 1024 * 1024 if full else 8 * 1024 * 1024
            hello = record(text(protocol), pod(2, struct.pack('<I', 1)), integer(maximum),
                           integer(32768), pod(2, struct.pack('<I', 1)))
            self.observation_handshake(route, path, hello)
            def observation(data):
                assert isinstance(data, bytes)
                kind, request = struct.unpack_from('<HQ', data, 6)
                assert kind in (3, 4, 5, 6, 10), ('unexpected observation operation', kind)
                if kind == 3 and self.transport == 'tooltips':
                    source, serial, parameter = fields(data[32:])
                    is_info = struct.unpack('<I', parameter[1])[0] == 1
                    records = (
                        record(record(pod(3, struct.pack('<I', 0)), pod(9, tooltip_property())))
                        if is_info else record()
                    )
                    reply = record(pod(*source), pod(*serial), long(1), long(0),
                                   pod(*parameter), records)
                    route.send(envelope(3, reply, request))
                elif kind == 10:
                    assert path == '/samples' and full
                    (period,) = fields(data[32:])
                    self.update_rate(route, request, struct.unpack('<i', period[1])[0])
                elif kind == 4:
                    values = fields(data[32:])
                    period = struct.unpack('<i', values[3][1])[0]
                    self.subscriptions.append(period)
                    selection_at = 5 if full else 4
                    selection = {}
                    if len(values) > selection_at and values[selection_at][0] == 8:
                        selection = json.loads(values[selection_at][1][:-1])
                    self.selections.append(selection)
                    self.sample_sources[route] = struct.unpack('<I', values[0][1])[0]
                    self.sample_routes.append(route)
                    self.subscribed(route, request, selection)
            route.on_message(observation)
        elif path in ('/management', '/sessions'):
            sessions = path == '/sessions'
            if self.transport != 'hold_ready':
                ready = {'event': 'Ready'}
                if not sessions:
                    ready.update(catalog_available=True, simulator_available=False)
                route.send(response(ready, sessions=sessions))
            def request(data):
                values = fields(data)
                identity = struct.unpack('<Q', values[1][1])[0]
                metadata = json.loads(values[2][1][:-1])
                self.requests.append((path, metadata))
                operation = metadata['operation']
                assert operation in ('Refresh', 'Catalog'), ('fixture must remain read-only', metadata)
                if self.transport == 'hold_request':
                    return
                event = (dict(event='Choices', choices=[], error=None) if sessions else
                         dict(event='Catalog', page=dict(items=[], next_after_sequence=None)))
                route.send(response(event, identity, sessions=sessions))
            route.on_message(request)
        elif path == '/rtc':
            self.rtc_socket(route)
        else:
            raise AssertionError(('unexpected endpoint', path))

    @staticmethod
    def sample(route, sequence, *, shape=(1, 1), schema='fixture/1', value=None, f64_values=None,
               timestamp_ns=None, f32_values=None, source=10, acquisition=None, optical=2):
        if f32_values is not None:
            element, data = 18, struct.pack(f'<{len(f32_values)}f', *f32_values)
        elif f64_values is None:
            element, data = 18, struct.pack('<f', sequence if value is None else value)
        else:
            element, data = 19, struct.pack(f'<{len(f64_values)}d', *f64_values)
        identity = pod(1) if acquisition is None else record(
            pod(9, bytes(range(16))), long(1), long(acquisition))
        header = record(long(sequence), pod(3, struct.pack('<I', 0)), pod(3, struct.pack('<I', 0)),
                        pod(1) if timestamp_ns is None else long(timestamp_ns),
                        pod(2, struct.pack('<I', 0)), pod(2, struct.pack('<I', 0)))
        metadata = record(pod_id(source), long(10 * source), long(sequence),
            pod_id(1), record(*(pod_id(extent) for extent in shape)),
            pod_id(element), pod_id(1), text(schema), header,
            boolean(int(acquisition is not None)), identity, pod_id(optical),
            pod(3, struct.pack('<I', 1)), record())
        payload = record(long(0), long(len(data)), pod(9, metadata), pod(9, data))
        route.send(envelope(7, payload, sequence))
