"""Exercise chart naming and time-window export through the production browser."""
import csv
import struct

from browser_fixture import Fixture, envelope, pod
from live_review import disconnect
from review import click, painted, text_at

CONFIG = """schema_version: 11
view:
  - id: motion
    title: Motion
    kind: time_series
    source: {node_name: fixture-queue, media_name: pixels}
    expected_schema: fixture/1
    units: pixel
    channels: [{index: 0, title: X}]
    egui: {open_on_start: true}
"""


class MotionFixture(Fixture):
    def initial_sample(self, route, selection):
        route.send(envelope(11, pod(9, struct.pack('<QqBf', 1, 23456789, 0, 0.5)), 2))
        self.sample(route, 2, value=-0.25, timestamp_ns=123456789)


def chart_analysis(page, url, attach):
    fixture = MotionFixture(page, config=CONFIG)
    attach(page, url)
    click(page, 'Motion', side='tree', settled=True)
    text_at(page, 'Observed measurements', side='display')
    page.keyboard.press('F3')
    text_at(page, 'Rename chart')
    page.keyboard.press('ControlOrMeta+a')
    page.keyboard.type('Lenslet motion')
    page.keyboard.press('Enter')
    text_at(page, 'Lenslet motion', side='tree')
    click(page, 'Inspect', side='display', settled=True)
    with page.expect_download(timeout=10000) as event:
        click(page, 'Export window CSV…', settled=True)
    download = event.value
    assert download.failure() is None and download.suggested_filename == 'measurements.csv'
    with download.path().open(encoding='utf-8', newline='') as stream:
        header, old, row = csv.reader(stream)
    download.delete()
    assert header == ['timestamp_ns', 'elapsed_s', 'X (pixel)'], header
    assert old == ['23456789', '0', '0.5'], old
    assert row == ['123456789', '0.1', '-0.25'], row
    assert len(fixture.sample_routes) == 1
    disconnect(page)
    text_at(page, 'Disconnected', side='display')
    labels = [e['text'] for e in painted(page) if e['y'] > 75]
    assert labels.count('Disconnected') == 1, labels
    assert not {'Observed measurements', 'Observed span', 'Measurement source unavailable',
                'Source channel descriptions unavailable'}.intersection(labels), labels
    return dict(chart='Lenslet motion', samples=2)
