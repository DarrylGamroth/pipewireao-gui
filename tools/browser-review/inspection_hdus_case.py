"""Exercise recovery between FITS HDUs and export through the browser worker."""

import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from browser_fixture import Fixture, fields, long, pod, record, text
from export_workload import FITS_BLOCK, fits_header, wait_for_ack
from live_review import wait_state
from review import click, text_at

FILE_ID = 1
CHUNK_BYTES = 256 * 1024
VALUE_COUNT = CHUNK_BYTES // 8
OVERSIZED = 256 * 1024 * 1024 // 8 + 1
LIMIT_ERROR = 'FITS image exceeds the 256 MiB decoded inspection limit'
READ_ERROR = 'Fixture value transfer interrupted'
LOST_ERROR = 'FITS upload is no longer available; choose the file again'
DATASETS = [
    dict(index=0, name='Primary HDU', shape=[OVERSIZED], units=None,
         source_type='U8', attributes={}),
    dict(index=1, name='Interrupted image', shape=[VALUE_COUNT + 1], units=None,
         source_type='U8', attributes={}),
    dict(index=2, name='Small image', shape=[1], units='adu',
         source_type='U8', attributes={}),
]


def write_source(path):
    with path.open('wb') as stream:
        for dataset in DATASETS:
            index, (count,) = dataset['index'], dataset['shape']
            cards = ["XTENSION= 'IMAGE   '" if index else 'SIMPLE  =                    T',
                     'BITPIX  =                    8', 'NAXIS   =                    1',
                     f'NAXIS1  = {count:>20}']
            if index:
                cards.extend(['PCOUNT  =                    0', 'GCOUNT  =                    1',
                              f"EXTNAME = '{dataset['name']}'"])
            else:
                cards.append('EXTEND  =                    T')
            if index == 2:
                cards.extend(["BUNIT   = 'adu'", "OBJECT  = 'Fixture target'",
                              'CRVAL1  =                  123',
                              'HISTORY First entry', 'HISTORY Second entry'])
            stream.write(''.join(card.ljust(80) for card in [*cards, 'END'])
                         .ljust(FITS_BLOCK).encode('ascii'))
            if index == 2:
                stream.write(bytes([42]).ljust(FITS_BLOCK, b'\0'))
                return cards
            stream.seek(count + (-count % FITS_BLOCK), 1)


class InspectionFixture(Fixture):
    def __init__(self, page, source, cards):
        self.source = source
        self.size = Path(source.name).stat().st_size
        self.small = dict(DATASETS[2], header=cards)
        self.available = True
        self.decoded = None
        self.released = []
        self.selected = []
        self.closed = []
        super().__init__(page, config='schema_version: 11\nview: []\n')
        page.route('**/backend-capabilities', lambda route: self.resource(route, json.dumps(dict(
            full_observation=True, rtc_controls=False, engineering_controls=False))))

    def graph_registry(self):
        return record(long(1), text('Connected'), pod(1), record(), record(), record())

    def socket(self, route):
        if urlsplit(route.url).path != '/management':
            return super().socket(route)
        route.send(record(long(20), long(0), text(json.dumps(dict(
            event='Ready', catalog_available=False, simulator_available=False))), pod(9)))

        def receive(data):
            generation, identity, metadata, body = fields(data)
            assert metadata == (8, b'\0') and body[0] == 9
            metadata, (kind, payload) = fields(body[1])
            assert metadata[0] == 8 and kind == 9
            reply, payload = self.file_request(json.loads(metadata[1][:-1]), payload)
            if reply.get('event') == 'Error':
                route.send(record(pod(*generation), pod(*identity), text(json.dumps(reply)), pod(9)))
            else:
                body = record(text(json.dumps(dict(file_id=FILE_ID, **reply))), pod(9, payload))
                route.send(record(pod(*generation), pod(*identity), text(''), pod(9, body)))

        route.on_message(receive)

    def file_request(self, request, payload):
        def rejected(detail):
            return dict(event='Error', kind='Rejected', detail=detail), b''

        kind = request['type']
        if kind != 'Begin':
            assert request['file_id'] == FILE_ID, request
        if kind == 'Begin':
            assert request['display_name'] == Path(self.source.name).name, request
            assert request['bytes'] == self.size and self.source.tell() == 0
            reply = dict(type='Begun')
        elif kind == 'Chunk':
            assert request['offset'] == self.source.tell() and 0 < len(payload) <= CHUNK_BYTES
            assert payload == self.source.read(len(payload))
            reply = dict(type='Uploaded', bytes=self.source.tell())
        elif kind == 'Finish':
            assert self.source.tell() == self.size
            reply = dict(type='Finished')
        elif kind == 'Inspect':
            reply = dict(type='Inspected', display_name=Path(self.source.name).name, datasets=DATASETS)
        elif kind == 'ReadDataset':
            index = request['dataset']
            self.selected.append(index)
            assert self.available and self.decoded is None
            if index == 0:
                if len(self.selected) == 1:
                    return rejected(LIMIT_ERROR)
                self.available = False
                return rejected('Unknown file identity')
            self.decoded = self.small if index == 2 else DATASETS[index]
            reply = dict(type='Dataset', dataset=self.decoded, count=self.decoded['shape'][0])
        elif kind == 'ReadValues':
            offset, count = request['offset'], request['count']
            assert self.decoded is not None
            if self.decoded['index'] == 1:
                if offset == VALUE_COUNT:
                    assert count == 1
                    return rejected(READ_ERROR)
                assert (offset, count) == (0, VALUE_COUNT)
                return dict(type='Values', offset=0), bytes(CHUNK_BYTES)
            assert (offset, count) == (0, 1)
            self.decoded = None
            return dict(type='Values', offset=0), struct.pack('<d', 42)
        elif kind == 'ReleaseDataset':
            self.released.append((self.decoded and self.decoded['index'], self.available))
            self.decoded = None
            reply = dict(type='ReleasedDataset', file_available=self.available)
        else:
            assert kind == 'Close', request
            self.closed.append(FILE_ID)
            self.available = False
            reply = dict(type='Closed')
        return reply, b''


def inspection_hdus(page, url, attach):
    with TemporaryDirectory() as directory:
        path = Path(directory) / 'mixed.fits'
        cards = write_source(path)
        with path.open('rb') as stream:
            fixture = InspectionFixture(page, stream, cards)
            return check_workflow(page, url, attach, path, fixture)


def check_workflow(page, url, attach, path, fixture):
    attach(page, url)
    click(page, 'File inspection', side='tree')
    with page.expect_file_chooser() as chooser:
        click(page, 'Open FITS…', side='settings', settled=True)
    chooser.value.set_files(str(path))
    wait_for_ack(page, lambda: fixture.released or fixture.closed, 'initial HDU cleanup', 60)
    text_at(page, LIMIT_ERROR, side='display')
    wait_state(page, '!state.backend.file_busy')
    assert fixture.released == [(None, True)] and not fixture.closed
    text_at(page, path.name, side='settings')

    click(page, 'Primary HDU', side='settings', settled=True)
    click(page, '1 · Interrupted image', settled=True)
    text_at(page, READ_ERROR, side='display')
    wait_state(page, '!state.backend.file_busy')
    assert fixture.released == [(None, True), (1, True)] and not fixture.closed

    click(page, 'Interrupted image', side='settings', settled=True)
    click(page, '2 · Small image', settled=True)
    wait_state(page, '!state.backend.file_busy')
    assert fixture.selected == [0, 1, 2] and not fixture.closed
    click(page, 'Export', side='settings', settled=True)
    # Drop the first pixel payload and let the real encoder reject the short image.
    # The next export uses the original transport and the same selected HDU.
    page.evaluate("""() => {
        const send = Worker.prototype.postMessage;
        Worker.prototype.postMessage = function(message, transfer) {
            if (message instanceof Uint8Array) {
                Worker.prototype.postMessage = send;
                message = message.subarray(0, 0);
            }
            return send.call(this, message, transfer);
        };
    }""")
    downloads = []
    page.on('download', lambda download: downloads.append(download))
    click(page, 'Export FITS…', side='settings', settled=True)
    text_at(page, 'Export failed: FITS source contains fewer bytes than declared', side='settings')
    assert not downloads
    with page.expect_download() as event:
        click(page, 'Export FITS…', side='settings', settled=True)
    download = event.value
    assert download.failure() is None and download.suggested_filename == 'image.fits'
    with download.path().open('rb') as stream:
        primary = fits_header(stream)
        assert [primary[key] for key in ['NAXIS', 'NAXIS1', 'BUNIT']] == ['1', '1', 'adu'], primary
        assert 'CRVAL1' not in primary
        pixel, = struct.unpack('>d', stream.read(8))
        assert pixel == 42
        stream.seek(2 * FITS_BLOCK)
        table = fits_header(stream)
        assert table['EXTNAME'] == 'PROPERTIES'
        properties = json.loads(stream.read(int(table['NAXIS1'])))['properties']
    download.delete()
    assert properties['dataset'] == fixture.small, properties
    assert properties['axis_order'] == [1] and properties['selected_coordinates'] == [], properties

    click(page, 'Small image', side='settings', settled=True)
    click(page, '0 · Primary HDU', settled=True)
    text_at(page, LOST_ERROR, side='display')
    wait_state(page, '!state.backend.file_busy')
    assert fixture.released[-1] == (None, False) and not fixture.closed
    return dict(selected=fixture.selected, released=fixture.released, worker_retry=True, exported_pixel=pixel,
                exported_cards=len(properties['dataset']['header']))
