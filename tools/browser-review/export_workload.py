"""Read-only sample inputs for profiling live FITS export in either browser build."""

from collections import deque
import hashlib
import json
from pathlib import Path
import struct
from time import monotonic, time_ns
from urllib.parse import urlsplit
from weakref import WeakKeyDictionary

from browser_fixture import Fixture, boolean, envelope, fields, integer, long, pod, pod_id, record, text


IMAGE = 'export-image'
TELEMETRY = 'export-telemetry'
IMAGE_TITLE = 'Export image'
TELEMETRY_TITLE = 'Live telemetry'
SCHEMA = 'fixture/export-profile/1'
IMAGE_SEQUENCE = 101
TELEMETRY_SIDE = 16
CHUNK_BYTES = 32 * 1024
FITS_BLOCK = 2880
CONFIG = f'''schema_version: 11
view:
  - id: image
    kind: ndarray
    title: {IMAGE_TITLE}
    source: {{node_name: {IMAGE}, media_name: pixels}}
    egui: {{open_on_start: true}}
  - id: telemetry
    kind: ndarray
    title: {TELEMETRY_TITLE}
    source: {{node_name: {TELEMETRY}, media_name: pixels}}
    egui: {{open_on_start: true}}
'''

# The period does not divide either tested row width. Swapping rows and columns
# in a square image therefore changes the full-payload comparison.
PATTERN = tuple((index - 101) / 8 for index in range(251))
_workloads = WeakKeyDictionary()


def image_chunks(side, endian):
    period = struct.pack(f'{endian}{len(PATTERN)}f', *PATTERN)
    total = side * side * 4
    extended = period * (CHUNK_BYTES // len(period) + 2)
    for offset in range(0, total, CHUNK_BYTES):
        start = offset % len(period)
        yield extended[start:start + min(CHUNK_BYTES, total - offset)]


def sample_metadata(object_id, side, sequence):
    header = record(long(sequence), pod_id(0), pod_id(0), pod(1), boolean(False), boolean(False))
    return record(pod_id(object_id), long(object_id * 10), long(sequence), pod_id(1),
                  record(pod_id(side), pod_id(side)), pod_id(18), pod_id(1), text(SCHEMA),
                  header, boolean(False), pod(1), pod_id(2), pod_id(1), record())


def send_sample(route, object_id, side, sequence, chunks):
    metadata = sample_metadata(object_id, side, sequence)
    total = side * side * 4
    for index, chunk in enumerate(chunks):
        payload = record(long(index * CHUNK_BYTES), long(total), pod(9, metadata), pod(9, chunk))
        route.send(envelope(7, payload, sequence))


class ExportFixture(Fixture):
    def __init__(self, page, side):
        self.side = side
        self.image_route = None
        self.image_transfers = 0
        self.image_acked = False
        self.telemetry_route = None
        self.telemetry_sequence = 0
        self.telemetry_acked = 0
        self.telemetry_acks = deque(maxlen=512)
        self.running = False
        super().__init__(page, config=CONFIG)
        page.route('**/backend-capabilities', lambda route: self.resource(
            route, json.dumps(dict(full_observation=True, rtc_controls=False, engineering_controls=False))))

    def graph_registry(self):
        nodes = record(*(record(pod_id(object_id), long(object_id * 10), text(name),
                                text('Data/Source'), text('running'), text('fixture'), long(0),
                                long(0), text('pipewireao.queue'), text('pixels'))
                         for object_id, name in [(10, IMAGE), (11, TELEMETRY)]))
        return record(long(1), text('Connected'), pod(1), nodes, record(), record())

    def socket(self, route):
        if urlsplit(route.url).path != '/samples':
            super().socket(route)
            return
        hello = record(text('pipewireao-bridge.full.v5'), boolean(True), integer(128 * 1024 * 1024),
                       integer(CHUNK_BYTES), boolean(True))
        route.send(envelope(1, hello))
        route.send(envelope(2, self.graph_registry()))
        source = None

        def receive(data):
            nonlocal source
            kind, request = struct.unpack_from('<HQ', data, 6)
            if kind == 4:
                values = fields(data[32:])
                source, = struct.unpack('<I', values[0][1])
                route.send(envelope(kind, record(), request))
                if source == 10:
                    assert self.image_transfers == 0, 'image resubscribed after preload'
                    self.image_route = route
                    self.image_transfers += 1
                    send_sample(route, source, self.side, IMAGE_SEQUENCE, image_chunks(self.side, '<'))
                elif source == 11:
                    self.telemetry_route = route
                    self.telemetry_acked = self.telemetry_sequence
                    self.send_telemetry()
                else:
                    raise AssertionError(('unexpected sample source', source))
            elif kind == 6 and source == 10:
                assert request == IMAGE_SEQUENCE, request
                self.image_acked = True
            elif kind == 6 and source == 11:
                assert request == self.telemetry_sequence, request
                self.telemetry_acked = request
                self.telemetry_acks.append((request, time_ns() / 1e6))
                if self.running:
                    self.send_telemetry()
            elif kind == 10:
                route.send(envelope(kind, record(), request))
            else:
                raise AssertionError(('unexpected sample request', kind, source))

        def close(_code, _reason):
            if self.image_route is route:
                self.image_route = None
            if self.telemetry_route is route:
                self.telemetry_route = None

        route.on_message(receive)
        route.on_close(close)

    def send_telemetry(self):
        assert self.telemetry_route is not None
        assert self.telemetry_acked == self.telemetry_sequence
        self.telemetry_sequence += 1
        # Each accepted frame visibly reverses the stripes in this tile.
        polarity = 1 if self.telemetry_sequence % 2 else -1
        row = struct.pack('<16f', *(polarity * (-1)**index for index in range(TELEMETRY_SIDE)))
        send_sample(self.telemetry_route, 11, TELEMETRY_SIDE, self.telemetry_sequence,
                    (row * TELEMETRY_SIDE,))


def open_fixture(page, url, side):
    origin = urlsplit(url)
    assert origin.scheme == 'http' and origin.hostname == '127.0.0.1', url
    assert side in (512, 4096), side
    fixture = _workloads[page] = ExportFixture(page, side)
    page.goto(url)
    return fixture


def split_telemetry(page, start, end):
    page.mouse.move(*start)
    page.mouse.down()
    page.mouse.move(*end, steps=12)
    page.mouse.up()


def wait_for_ack(page, received, label, timeout):
    end = monotonic() + timeout
    while not received() and monotonic() < end:
        page.wait_for_timeout(50)
    assert received(), f'missing {label} acknowledgement'


def prepare(page, url, side):
    """Drive the same canvas controls using the reviewed 1800×1200 layout at DPR 1."""
    assert page.viewport_size == {'width': 1800, 'height': 1200}, page.viewport_size
    fixture = open_fixture(page, url, side)
    page.wait_for_function("() => !!window.wasmBindings", timeout=60000)
    assert page.evaluate("devicePixelRatio") == 1
    assert page.locator('#paint-evidence').count() == 0
    page.evaluate("() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))")

    page.mouse.click(176, 41)  # Connect
    wait_for_ack(page, lambda: fixture.image_acked, 'image', 120)
    split_telemetry(page, (720, 93), (1447, 660))
    wait_for_ack(page, lambda: fixture.telemetry_acked > 0, 'telemetry', 30)

    page.mouse.click(73, 234)  # Select Export image in Workspace.
    page.wait_for_timeout(300)
    page.mouse.click(1509, 343)  # Expand Export in Settings.
    page.wait_for_timeout(500)
    update_state(page)
    return 1537, 366


def start_updates(page):
    fixture = _workloads[page]
    fixture.running = True
    if fixture.telemetry_sequence == fixture.telemetry_acked:
        fixture.send_telemetry()


def stop_updates(page):
    _workloads[page].running = False


def update_state(page):
    """Read live observation credit at the fixture; timestamps are host epoch milliseconds."""
    fixture = _workloads[page]
    assert fixture.image_route is not None and fixture.image_acked and fixture.image_transfers == 1
    assert fixture.telemetry_route is not None and fixture.telemetry_acked > 0
    return dict(sequence=fixture.telemetry_acked, acknowledged=fixture.telemetry_acked,
                sent=fixture.telemetry_sequence, image_sequence=IMAGE_SEQUENCE,
                acks=list(fixture.telemetry_acks))


def fits_header(stream):
    cards = {}
    while (block := stream.read(FITS_BLOCK)):
        assert len(block) == FITS_BLOCK, 'truncated FITS header'
        for offset in range(0, FITS_BLOCK, 80):
            card = block[offset:offset + 80].decode('ascii')
            key = card[:8].strip()
            if key == 'END':
                return cards
            if card[8:10] == '= ':
                cards[key] = card[10:].split('/', 1)[0].strip().strip("'").strip()
    raise AssertionError('missing FITS END card')


def validate_download(path, side):
    """Verify every primary byte, FITS dimensions, and the original source metadata."""
    path = Path(path)
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        primary = fits_header(stream)
        expected = dict(SIMPLE='T', BITPIX='-32', NAXIS='2', NAXIS1=str(side), NAXIS2=str(side))
        assert {key: primary.get(key) for key in expected} == expected, primary
        for chunk in image_chunks(side, '>'):
            actual = stream.read(len(chunk))
            assert actual == chunk, ('primary payload mismatch', stream.tell() - len(actual))
            digest.update(actual)
        padding = -(side * side * 4) % FITS_BLOCK
        assert stream.read(padding) == bytes(padding)

        table = fits_header(stream)
        expected = dict(XTENSION='BINTABLE', EXTNAME='PROPERTIES', TTYPE1='JSON_UTF8',
                        NAXIS2='1', TFIELDS='1', ENCODING='UTF-8')
        assert {key: table.get(key) for key in expected} == expected, table
        size = int(table['NAXIS1'])
        assert table['TFORM1'] == f'{size}B', table
        document = json.loads(stream.read(size))
        assert stream.read(-size % FITS_BLOCK) == bytes(-size % FITS_BLOCK)
        assert stream.read(1) == b'', 'unexpected additional FITS data'
    assert document['format'] == 'pipewireao-gui-fits', document
    assert document['native_shape'] == [side, side], document
    assert document['native_dtype'] == 'F32Le' and document['native_layout'] == 'row_major', document
    properties = document['properties']
    assert properties['origin'] == 'owned_observation' and properties['schema'] == SCHEMA, properties
    assert properties['node_identity']['object_id'] == '10', properties
    assert properties['node_identity']['object_serial'] == '100', properties
    assert properties['publication_header']['sequence'] == str(IMAGE_SEQUENCE), properties
    assert properties['source_node_at_export']['name'] == IMAGE, properties
    assert int(properties['exported_at_unix_nanoseconds']) > 0, properties
    return dict(bytes=path.stat().st_size, primary_sha256=digest.hexdigest(), shape=[side, side],
                properties_bytes=size, source=IMAGE, sequence=IMAGE_SEQUENCE)
