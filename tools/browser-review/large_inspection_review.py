"""Open and export a 96 MiB decoded plane using the browser's ordinary File inspection UI.

Serve a release build on loopback. The review feature locates the canvas
controls, or an ordinary build can replay recorded coordinates with --controls.
The private fixture implements the file-service replies for one synthetic FITS image.
"""

import argparse
from contextlib import suppress
from functools import partial
import hashlib
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import struct
from tempfile import TemporaryDirectory
import threading
from time import monotonic
from urllib.parse import urlsplit

from playwright.sync_api import Error, sync_playwright

from browser_fixture import Fixture, fields, long, pod, record, text
from export_profile import Assets, memory_sample, memory_trace, process_tree, renderer_rss, summary
from export_workload import FITS_BLOCK, fits_header, wait_for_ack
from live_review import wait_state
from review import click, painted, text_at

HERE = Path(__file__).resolve().parent
WIDTH, HEIGHT = 4096, 3072
COUNT = WIDTH * HEIGHT
DECODED_BYTES = COUNT * 8
CHUNK_BYTES = 256 * 1024
FILE_ID = 1
EXPORT_MS = 1704164645123
# The period does not divide the width or height, so an axis swap changes the payload.
STORAGE_VALUES = tuple(range(-254, 255))
SOURCE_ATTRIBUTES = dict(BITPIX='16', NAXIS='2', NAXIS1=str(WIDTH), NAXIS2=str(HEIGHT),
                         BUNIT='adu', CTYPE1='DETX', CTYPE2='DETY', CUNIT1='pixel', CUNIT2='pixel',
                         BSCALE='0.25', BZERO='-2.125')
DATASET = dict(index=0, name='Primary HDU', shape=[WIDTH, HEIGHT], units='adu',
               source_type='I16', attributes=SOURCE_ATTRIBUTES)


def repeated_chunks(period, size):
    repeated = period * (CHUNK_BYTES // len(period) + 2)
    for offset in range(0, size, CHUNK_BYTES):
        start = offset % len(period)
        yield repeated[start:start + min(CHUNK_BYTES, size - offset)]


def write_source(path):
    quoted = {'BUNIT', 'CTYPE1', 'CTYPE2', 'CUNIT1', 'CUNIT2'}
    cards = ['SIMPLE  =                    T']
    for key, value in SOURCE_ATTRIBUTES.items():
        field = f"'{value}'" if key in quoted else f'{value:>20}'
        cards.append(f'{key:8}= {field}')
    header = ''.join(card.ljust(80) for card in [*cards, 'END']).ljust(FITS_BLOCK)
    with path.open('wb') as stream:
        stream.write(header.encode('ascii'))
        for chunk in repeated_chunks(struct.pack(f'>{len(STORAGE_VALUES)}h', *STORAGE_VALUES), COUNT * 2):
            stream.write(chunk)
        stream.write(bytes(-(COUNT * 2) % FITS_BLOCK))
    return cards


class InspectionFixture(Fixture):
    def __init__(self, page, source, cards):
        self.source = source
        self.expected_size = Path(source.name).stat().st_size
        self.dataset = dict(DATASET, header=cards)
        self.uploaded = 0
        self.values_sent = 0
        self.stage = 'Begin'
        self.management_ready = False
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
        self.management_ready = True

        def receive(data):
            generation, request, metadata, body = fields(data)
            assert metadata == (8, b'\0') and body[0] == 9, 'unexpected non-file management request'
            metadata, (kind, payload) = fields(body[1])
            assert metadata[0] == 8 and kind == 9
            response, payload = self.file_request(json.loads(metadata[1][:-1]), payload)
            file_message = record(text(json.dumps(response)), pod(9, payload))
            route.send(record(pod(*generation), pod(*request), text(''), pod(9, file_message)))

        route.on_message(receive)

    def file_request(self, request, payload):
        kind = request['type']
        filename = Path(self.source.name).name
        assert kind == self.stage, (self.stage, request)
        if kind != 'Begin':
            assert request['file_id'] == FILE_ID, request
        if kind != 'Chunk':
            assert not payload, request

        reply = {'file_id': FILE_ID}
        output = b''
        if kind == 'Begin':
            assert request['bytes'] == self.expected_size and request['display_name'] == filename
            self.stage = 'Chunk'
            reply.update(type='Begun')
        elif kind == 'Chunk':
            assert request['offset'] == self.uploaded and len(payload) <= CHUNK_BYTES
            assert payload and payload == self.source.read(len(payload)), request
            self.uploaded += len(payload)
            if self.uploaded == self.expected_size:
                self.stage = 'Finish'
            reply.update(type='Uploaded', bytes=self.uploaded)
        elif kind == 'Finish':
            self.stage = 'Inspect'
            reply.update(type='Finished')
        elif kind == 'Inspect':
            self.stage = 'ReadDataset'
            reply.update(type='Inspected', display_name=filename, datasets=[DATASET])
        elif kind == 'ReadDataset':
            assert request['dataset'] == 0
            self.source.seek(FITS_BLOCK)
            self.stage = 'ReadValues'
            reply.update(type='Dataset', dataset=self.dataset, count=COUNT)
        elif kind == 'ReadValues':
            offset, count = request['offset'], request['count']
            assert offset == self.values_sent and 0 < count <= min(CHUNK_BYTES // 8, COUNT - offset)
            values = struct.unpack(f'>{count}h', self.source.read(2 * count))
            output = struct.pack(f'<{count}d', *(value * 0.25 - 2.125 for value in values))
            self.values_sent += count
            if self.values_sent == COUNT:
                self.stage = 'Done'
            reply.update(type='Values', offset=offset)
        return reply, output


def validate_download(path, cards):
    """Check every pixel, both HDUs, and the typed provenance independently of the encoder."""
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        primary = fits_header(stream)
        assert primary.pop('CREATOR').startswith('PipeWireAO GUI '), primary
        assert primary == dict(SIMPLE='T', BITPIX='-64', NAXIS='2', NAXIS1=str(WIDTH), NAXIS2=str(HEIGHT),
                               EXTEND='T', BUNIT='adu', DATE='2024-01-02T03:04:05.123000000'), primary
        # For period index i, the stored value is i - 254 and the scaled value is (2i - 525) / 8.
        period = b''.join(struct.pack('>d', (2 * index - 525) / 8) for index in range(509))
        for expected in repeated_chunks(period, DECODED_BYTES):
            offset = stream.tell()
            actual = stream.read(len(expected))
            assert actual == expected, ('primary payload mismatch at chunk', offset)
            digest.update(actual)
        assert stream.read(-DECODED_BYTES % FITS_BLOCK) == bytes(-DECODED_BYTES % FITS_BLOCK)

        table = fits_header(stream)
        size = int(table['NAXIS1'])
        assert table == dict(XTENSION='BINTABLE', BITPIX='8', NAXIS='2', NAXIS1=str(size), NAXIS2='1',
                             PCOUNT='0', GCOUNT='1', TFIELDS='1', TTYPE1='JSON_UTF8', TFORM1=f'{size}B',
                             EXTNAME='PROPERTIES', ENCODING='UTF-8'), table
        document = json.loads(stream.read(size))
        assert stream.read(-size % FITS_BLOCK) == bytes(-size % FITS_BLOCK)
        assert not stream.read(1), 'unexpected extra FITS data'

    properties = document['properties']
    assert document == dict(format='pipewireao-gui-fits', native_shape=[HEIGHT, WIDTH], native_dtype='F64Le',
                            native_layout='row_major', fits_axis_order='NAXIS1 is the last native shape axis',
                            properties=properties, displayed=None), document
    presentation = properties['presentation']
    black, white = presentation['black'], presentation['white']
    assert -65.625 <= black < white <= 61.375, presentation
    assert presentation == dict(colormap='grayscale', scale='linear', linear_threshold=None, power_exponent=0.5,
                                black=black, white=white, query_region=None,
                                viewport=dict(min_x=0, min_y=0, max_x=1, max_y=1)), presentation
    assert properties == dict(origin='local_fits_inspection', representation='decoded inspection values',
                              dataset=dict(DATASET, header=cards), axis_order=[1, 2],
                              selected_coordinates=[], units='adu',
                              exported_at_unix_nanoseconds=str(EXPORT_MS * 1_000_000),
                              presentation=presentation), properties
    return dict(file_bytes=path.stat().st_size, primary_bytes=DECODED_BYTES, primary_sha256=digest.hexdigest(),
                properties_bytes=size, metadata=document)


def run(page, browser, url, source, cards, report, controls):
    positions = dict(controls or {})

    def locate(name, side):
        entry = text_at(page, name, side=side)
        positions[name] = [entry['x'], entry['y']]

    def activate(name, side=None):
        if controls is None:
            locate(name, side)
            click(page, name, side=side, settled=True)
        else:
            page.mouse.click(*positions[name])
            page.wait_for_timeout(350)

    started = monotonic()
    with source.open('rb') as stream:
        fixture = InspectionFixture(page, stream, cards)
        page.goto(url)
        if controls is None:
            page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60000)
        else:
            page.wait_for_function('() => !!window.wasmBindings', timeout=60000)
            assert page.locator('#paint-evidence').count() == 0, 'expected the ordinary release build'
            page.evaluate('() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))')
        activate('Connect…')
        activate('Connect')
        wait_for_ack(page, lambda: fixture.management_ready, 'file service readiness', 30)
        if controls is None:
            wait_state(page, "state.status === 'Connected' && state.configuration_ready "
                             "&& state.backend?.status === 'Configuration store unavailable'")
        activate('File inspection', 'tree')
        with page.expect_file_chooser() as chooser:
            activate('Open FITS…', 'settings')
        chooser.value.set_files(str(source))
        wait_for_ack(page, lambda: fixture.stage == 'Done', 'complete inspection plane', 180)
        assert fixture.stage == 'Done' and fixture.values_sent == COUNT
        if controls is None:
            page.wait_for_function("name => JSON.parse(document.getElementById('paint-evidence').textContent)"
                                   ".some(e => e.text === name)", arg=source.name)
            page.wait_for_function("() => !JSON.parse(document.getElementById('paint-evidence').textContent)"
                                   ".some(e => e.text === 'Reading local FITS file…')")
        else:
            page.wait_for_timeout(800)
        activate('Export', 'settings')
        if controls is None:
            locate('Export FITS…', 'settings')
        report.update(upload_bytes=fixture.uploaded, decoded_values=fixture.values_sent,
                      prep_seconds=monotonic() - started, controls=positions, review_build=controls is None)

    page.evaluate('(stamp) => { Date.now = () => stamp; }', EXPORT_MS)
    page.evaluate((HERE / 'export_timing.js').read_text())
    cdp = browser.new_browser_cdp_session()
    processes = cdp.send('SystemInfo.getProcessInfo')['processInfo']
    cdp.detach()
    pid = next(proc['id'] for proc in processes if proc['type'] == 'browser')
    renderer = max((proc['id'] for proc in processes if proc['type'] == 'renderer'),
                   key=lambda candidate: renderer_rss(candidate)[1])
    pids = process_tree(pid)
    report['load_average_at_export'] = os.getloadavg()
    with (memory_trace(lambda: memory_sample(pids), 0.100) as samples,
          memory_trace(lambda: renderer_rss(renderer), 0.010) as rss):
        page.wait_for_timeout(1600)
        with page.expect_download(timeout=60000) as event:
            page.mouse.click(*positions['Export FITS…'])
        download = event.value
        page.wait_for_function('window.exportTiming.revoked !== null', timeout=60000)
        page.wait_for_timeout(900)
        timing = page.evaluate('window.exportTiming')
    assert process_tree(pid) == pids, 'Chromium process set changed in the sampling window'
    report.update(chromium=browser.version, kernel=platform.release(), process_count=len(pids),
                  summary=summary(timing, samples, rss, idle_canvas=True), timing=timing, pss=samples, renderer_rss=rss)
    assert download.suggested_filename == 'image.fits' and download.failure() is None
    report['fits'] = validate_download(download.path(), cards)
    download.delete()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--chromium', required=True)
    parser.add_argument('--dist', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--controls', type=Path, help='Reuse coordinates from a review-feature run report')
    args = parser.parse_args()
    if not (args.dist / 'index.html').is_file():
        parser.error('build the operational release browser before running')
    controls = None
    if args.controls:
        recorded = json.loads(args.controls.read_text())
        controls = recorded.get('controls', recorded)
    args.output.mkdir(parents=True, exist_ok=True)
    handler = partial(Assets, directory=str(args.dist))
    with (TemporaryDirectory(dir=args.output) as scratch,
          ThreadingHTTPServer(('127.0.0.1', 0), handler) as server, sync_playwright() as playwright):
        source = Path(scratch) / 'large-scaled-image.fits'
        cards = write_source(source)
        report, errors = dict(result='fail'), []
        browser = playwright.chromium.launch(executable_path=args.chromium, headless=True,
            args=['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--disable-dev-shm-usage'])
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        page = None
        try:
            page = browser.new_page(accept_downloads=True, viewport=dict(width=1800, height=1200))
            page.on('pageerror', lambda error: errors.append(str(error)))
            run(page, browser, f'http://127.0.0.1:{server.server_port}', source, cards, report, controls)
            assert not errors, errors
            report['result'] = 'pass'
        except Exception as error:
            report['error'] = str(error)
            with suppress(Error):
                if page and page.locator('#paint-evidence').count():
                    report['painted'] = painted(page)
            raise
        finally:
            report['page_errors'] = errors
            (args.output / 'large-inspection.json').write_text(json.dumps(report) + '\n')
            browser.close()
            server.shutdown()
            thread.join()
    print(json.dumps(dict(result=report['result'], summary=report['summary'], fits=report['fits'])))


if __name__ == '__main__':
    main()
