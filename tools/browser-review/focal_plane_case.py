"""Display an SCC pair result only on its own detector acquisition."""
from pathlib import Path

from browser_fixture import Fixture, long, pod_id, record, registry, text
from review import click, painted, text_at

CONFIG = (Path(__file__).resolve().parents[2] / 'config/focal-plane.example.yaml').read_text()
ORDERS = 'pipewireao/satellite-orders-f64/1'
POINTS = [(68.5, 32.5), (48.5, 52.5), (28.5, 32.5), (48.5, 12.5)]
VALUES = [v for x, y in POINTS for v in [0, x, y, 42, 1, 2, 1, 0, 0, -0.5]]


class DetectorFixture(Fixture):
    def graph_registry(self):
        def node(n, name, media):
            return record(pod_id(n), long(n * 10), text(name), text('Data/Source'),
                          text('running'), text('fixture'), long(0), long(0),
                          text('pipewireao.queue'), text(media))
        return registry(extra_nodes=[node(11, 'scc-camera', 'pixels'),
                                     node(12, 'scc-orders', 'orders'),
                                     node(13, 'scc-grid', 'grid')])

    def initial_sample(self, route, selection):
        source = self.sample_sources[route]
        if source == 11:
            pixels = [sum(1 / (1 + (x - i)**2 + (y - j)**2) for x, y in POINTS)
                      for j in range(1, 65) for i in range(1, 97)]
            self.sample(route, 1, shape=(64, 96), schema='example/scc/1',
                        source=source, f32_values=pixels, optical=1, acquisition=29)
        elif source == 12:
            self.sample(route, 1, shape=(40,), schema=ORDERS, source=source,
                        f64_values=VALUES, acquisition=29, optical=1)
        else:
            self.sample(route, 1, shape=(9,), schema='pipewireao/satellite-grid-f64/1',
                        source=source, f64_values=[0, 48.5, 32.5, 2, 0, 0, 42, 0, 0],
                        acquisition=29, optical=1)


def focal_plane(page, url, attach):
    fixture = DetectorFixture(page, config=CONFIG)
    attach(page, url)
    click(page, 'SCC detector', side='tree', settled=True)
    text_at(page, '4 of 4 spots valid', side='settings')
    assert not any(' rad' in item['text'] for item in painted(page))
    click(page, 'SCC detector analysis', side='tree', settled=True)
    text_at(page, '-1.571', side='display')
    route = next(r for r, n in fixture.sample_sources.items() if n == 12)
    fixture.sample(route, 2, shape=(40,), schema=ORDERS, source=12,
                   f64_values=VALUES, acquisition=30, optical=1)
    text_at(page, 'No spot measurements for this exposure', side='display')
    assert not any('-1.571' in item['text'] for item in painted(page))
    return dict(spots=4, stale_removed=True)
