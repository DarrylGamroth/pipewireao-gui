"""Check spectral display and the production CSV download on a mock bridge."""
import csv

from browser_fixture import Fixture
from review import click, painted, text_at

SCHEMA = 'pipewireao/welch-psd-f64/1'
CONFIG = f"""schema_version: 11
view:
  - id: vibration
    title: Vibration
    kind: time_series
    source: {{node_name: fixture-queue, media_name: pixels}}
    expected_schema: {SCHEMA}
    units: m OPD
    channels: [{{index: 0, title: X}}]
    egui: {{open_on_start: true}}
"""


class SpectrumFixture(Fixture):
    def initial_sample(self, route, selection):
        # A four-sample window at 1 kHz, with a 250 Hz peak.
        words = [1000, 4, 2, 8, 1, 4, 0, 1, 0, 4e-18, 1e-18]
        self.sample(route, 1, shape=(len(words),), schema=SCHEMA, f64_values=words)


def spectrum(page, url, attach):
    page.clock.install()
    fixture = SpectrumFixture(page, config=CONFIG)
    attach(page, url)
    click(page, 'Vibration', side='tree', settled=True)
    text_at(page, 'X · 35.355 nm OPD RMS · Peak 250.00 Hz', side='display')
    click(page, 'Amplitude density', side='settings', settled=True)
    text_at(page, 'ASD (nm OPD/√Hz)', side='display')
    # Leave the bridge and subscription intact but stop publishing.
    route = fixture.sample_routes[-1]
    page.clock.fast_forward(3100)
    text_at(page, 'Data stale', side='display')
    assert not any('Peak 250.00 Hz' in entry['text'] for entry in painted(page))

    # The new producer starts by filling its window, without the old peak.
    fixture.sample(route, 2, shape=(11,), schema=SCHEMA,
                   f64_values=[1000, 4, 2, 8, 0, 1, 0, 1, 0, 0, 0])
    text_at(page, 'Collecting 1/4 samples · Δf 250.000 Hz · 0 gaps', side='display')
    assert not any('Peak 250.00 Hz' in entry['text'] for entry in painted(page))
    fixture.sample(route, 3, shape=(11,), schema=SCHEMA,
                   f64_values=[1000, 4, 2, 8, 1, 4, 0, 1, 0, 4e-18, 1e-18])
    text_at(page, 'X · 35.355 nm OPD RMS · Peak 250.00 Hz', side='display')
    click(page, 'Freeze spectrum', side='settings', settled=True)
    text_at(page, 'Frozen · 1/8 averages · Δf 250.000 Hz · 0 gaps', side='display')
    click(page, 'Export', side='settings', settled=True)
    with page.expect_download(timeout=10000) as event:
        click(page, 'Export spectrum CSV…', side='settings', settled=True)
    download = event.value
    assert download.failure() is None and download.suggested_filename == 'spectrum.csv'
    with download.path().open(encoding='utf-8', newline='') as stream:
        header, *rows = csv.reader(stream)
    download.delete()
    assert header == ['frequency_hz', 'X PSD (m OPD)²/Hz'], header
    assert [tuple(map(float, row)) for row in rows] == [(0, 0), (250, 4e-18), (500, 1e-18)], rows
    return dict(peak_hz=250, exported_bins=len(rows))
