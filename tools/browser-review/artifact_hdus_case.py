"""Exercise FITS artifact upload and HDU selection through the browser UI."""

import json
import struct
import time
from urllib.parse import urlsplit

from playwright.sync_api import TimeoutError

from browser_fixture import fields, long, pod, pod_id, record, response, text
from dm_deadline_case import DmFixture
from live_review import wait_state
from review import click, painted, text_at

NO_MATCH = 'File has no image matching the declared shape and units'
TARGET = 'Fixture artifact'
PARAMETER = f'''parameter:
  - title: {TARGET}
    graph: dm
    parameter: fixture-array
    shape: [2, 3]
    layout: column-major
    schema: fixture/array/1
    units: m
'''


def image(name, index, shape, units):
    return dict(index=index, name=name, shape=shape, units=units, source_type='F32',
                attributes={}, header=[])


def fits(datasets):
    def header(**cards):
        encoded = b''.join(f'{key:8}= {value:>20}'.encode().ljust(80)
                           for key, value in cards.items()) + b'END'.ljust(80)
        return encoded + b' ' * (-len(encoded) % 2880)

    result = header(SIMPLE='T', BITPIX=8, NAXIS=0, EXTEND='T')
    for dataset in datasets:
        axis1, axis2 = dataset['shape']
        result += header(XTENSION="'IMAGE   '", BITPIX=-32, NAXIS=2,
                         NAXIS1=axis1, NAXIS2=axis2, PCOUNT=0, GCOUNT=1,
                         EXTNAME=repr(dataset['name']), BUNIT=repr(dataset['units']))
        result += bytes(2880)  # Six zero-valued Float32 samples and FITS padding.
    return result


WRONG_SHAPE = image('Wrong shape', 1, [3, 2], 'm')
WRONG_UNITS = image('Wrong units', 2, [2, 3], 'V')
VALID = image('Valid image', 3, [2, 3], 'm')
UPLOADS = {
    'wrong-shape.fits': [WRONG_SHAPE],
    'wrong-units.fits': [image('Wrong units', 1, [2, 3], 'V')],
    'mixed.fits': [WRONG_SHAPE, WRONG_UNITS, VALID],
}


class ArtifactFixture(DmFixture):
    def __init__(self, page):
        super().__init__(page)
        self.config += PARAMETER
        self.transport = 'tooltips'  # Serve PropInfo for the declared graph node.
        self.files = {}
        self.inspected = []
        self.closed = []
        self.imports = []
        self.import_reply = None
        self.next_file = 0

    def graph_registry(self):
        graph = record(pod_id(11), long(110), text('dm'), text('Data/Filter'),
                       text('running'), text('fixture'), long(1), long(0), text(''), text(''))
        return super().graph_registry(extra_nodes=(graph,))

    def socket(self, route):
        if urlsplit(route.url).path != '/management':
            return super().socket(route)
        route.send(response(dict(event='Ready', catalog_available=True, simulator_available=False)))

        def request(data):
            generation, identity, metadata, payload = fields(data)
            assert generation == (5, struct.pack('<Q', 20)), generation
            request_id, = struct.unpack('<Q', identity[1])
            if metadata[1] != b'\0':
                action = json.loads(metadata[1][:-1])
                operation = action['operation']
                if operation == 'Import':
                    assert action['file'] in self.files, action
                    self.imports.append(action)
                    self.import_reply = (route, request_id)
                    return
                assert operation == 'Catalog', action
                route.send(response(dict(event='Catalog',
                                         page=dict(items=[], next_after_sequence=None)), request_id))
                return
            file_metadata, chunk = fields(payload[1])
            reply = self.file_request(json.loads(file_metadata[1][:-1]), chunk[1])
            body = record(text(json.dumps(reply)), pod(9))
            route.send(record(pod(*generation), pod(*identity), text(''), pod(9, body)))

        route.on_message(request)

    def file_request(self, request, chunk):
        operation = request['type']
        if operation == 'Begin':
            self.next_file += 1
            name = request['display_name']
            expected = fits(UPLOADS[name])
            assert request['bytes'] == len(expected), request
            self.files[self.next_file] = (name, bytearray())
            return dict(type='Begun', file_id=self.next_file)
        file_id = request['file_id']
        if operation == 'Close':
            self.files.pop(file_id, None)
            self.closed.append(file_id)
            return dict(type='Closed', file_id=file_id)
        name, uploaded = self.files[file_id]
        if operation == 'Chunk':
            assert request['offset'] == len(uploaded), request
            uploaded.extend(chunk)
            return dict(type='Uploaded', file_id=file_id, bytes=len(uploaded))
        if operation == 'Finish':
            assert uploaded == fits(UPLOADS[name]), name
            return dict(type='Finished', file_id=file_id)
        assert operation == 'Inspect', request
        self.inspected.append(file_id)
        return dict(type='Inspected', file_id=file_id, display_name=name, datasets=UPLOADS[name])


def wait_for_request(page, predicate):
    deadline = time.monotonic() + 5
    while not predicate() and time.monotonic() < deadline:
        page.wait_for_timeout(50)
    return predicate()


def artifact_hdus(page, url, attach):
    fixture = ArtifactFixture(page)
    attach(page, url)
    wait_state(page, 'state.rtc.graph_session_matches && state.rtc.fresh_status && state.backend.available')
    click(page, 'Transaction', side='tree', settled=True)
    click(page, 'Select target', side='display', settled=True)
    click(page, TARGET, settled=True)

    def upload(name):
        file_id = fixture.next_file + 1
        with page.expect_file_chooser() as chooser:
            click(page, 'Import file…', side='display', settled=True)
        chooser.value.set_files(dict(name=name, mimeType='application/fits', buffer=fits(UPLOADS[name])))
        assert wait_for_request(page, lambda: file_id in fixture.inspected), fixture.inspected
        wait_state(page, '!state.backend.file_busy')
        return file_id

    rejected = {}
    for name in ('wrong-shape.fits', 'wrong-units.fits'):
        file_id = upload(name)
        try:
            text_at(page, NO_MATCH)
            visible = True
        except TimeoutError:
            visible = False
        released = wait_for_request(page, lambda: file_id in fixture.closed)
        rejected[name] = dict(visible=visible, released=released)
        assert not any(row['text'] == 'Register image' for row in painted(page))
        assert not fixture.imports
        if visible:
            click(page, 'Close', settled=True)
    assert all(all(result.values()) for result in rejected.values()), rejected

    valid_label = 'Valid image · [2, 3] · F32'
    file_id = upload('mixed.fits')
    text_at(page, valid_label)
    text_at(page, 'Register image')
    click(page, valid_label, settled=True)
    # Wait for the popup to paint before inspecting its choices.
    visible_choices = page.wait_for_function("""label => {
        const entries = JSON.parse(document.getElementById('paint-evidence').textContent || '[]');
        const visible = entries.filter(e => e.clip_left <= e.x && e.x <= e.clip_right
            && e.clip_top <= e.y && e.y <= e.clip_bottom).map(e => e.text);
        return visible.filter(text => text === label).length === 2 && visible;
    }""", arg=valid_label, timeout=5000).json_value()
    assert not any(choice.startswith(('Wrong shape ·', 'Wrong units ·'))
                   for choice in visible_choices), visible_choices
    click(page, valid_label, settled=True)
    assert file_id in fixture.files and file_id not in fixture.closed
    click(page, 'Cancel', settled=True)
    assert wait_for_request(page, lambda: file_id in fixture.closed), fixture.closed
    assert not fixture.imports

    file_id = upload('mixed.fits')
    click(page, 'Register image', settled=True)
    assert wait_for_request(page, lambda: bool(fixture.imports))
    assert len(fixture.imports) == 1, fixture.imports
    imported = fixture.imports[0]
    assert (imported['file'], imported['dataset']) == (file_id, VALID['index']), imported
    assert fixture.closed == [1, 2, 3] and list(fixture.files) == [file_id], fixture.closed
    route, request_id = fixture.import_reply
    route.send(response(dict(event='Error', kind='Rejected', detail='Fixture registration rejected'),
                        request_id))
    assert wait_for_request(page, lambda: file_id in fixture.closed), fixture.closed
    assert fixture.closed == [1, 2, 3, 4] and not fixture.files
    return dict(rejected=rejected, closed=fixture.closed, imported_dataset=imported['dataset'])
