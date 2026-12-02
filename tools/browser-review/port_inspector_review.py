"""Graph-port inspector lifecycle in the operational browser with mocked queues."""

import argparse
import json
import struct
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

from browser_fixture import Fixture, envelope, long, pod, record, text
from browser_state_review import attach, reconnect
from live_review import state, wait_state
from review import click, text_at


class PortFixture(Fixture):
    def __init__(self, page):
        self.revision = 1
        self.serial = 2020
        self.events_socket = None
        super().__init__(page, config=None)

    def graph_registry(self):
        queue = record(pod(3, struct.pack('<I', 10)), long(1010), text('Inspector queue'),
                       text('Data/Source'), text('running'), text('inspector-queue'),
                       long(0), long(0), text('pipewireao.queue'), text('pixels'),
                       record(record(text('queue.storage'), text('copy')),
                              record(text('queue.overflow'), text('drop-oldest')),
                              record(text('queue.max-buffers'), text('1'))))
        port = record(pod(3, struct.pack('<I', 20)), pod(3, struct.pack('<I', 10)),
                      text('inspector-output'), text('Output'), long(self.serial))
        return record(long(self.revision), text('Connected'), pod(1), record(queue),
                      record(port), record())

    def socket(self, route):
        if urlsplit(route.url).path == '/events':
            self.events_socket = route
        super().socket(route)

    def replace_port(self):
        self.revision += 1
        self.serial += 1
        self.events_socket.send(envelope(2, self.graph_registry()))


def open_inspector(page):
    click(page, 'Graph', side='tree', settled=True)
    port = text_at(page, 'inspector-output')
    page.mouse.click(port['x'], port['y'], button='right')
    click(page, 'View ndarray')
    view = wait_state(page, "state.views.find(view => view.id.startsWith('graph-port-'))")
    wait_state(page, f"state.observations.some(o => o.view === {json.dumps(view['id'])})")
    return view['id']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', required=True)
    parser.add_argument('--chromium', required=True)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    if not args.url.startswith('http://127.0.0.1:'):
        parser.error('serve a task-owned browser build on loopback')
    args.output.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            executable_path=args.chromium, headless=True,
            args=['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--disable-dev-shm-usage'],
        )
        page = browser.new_page(viewport={'width': 1700, 'height': 1000})
        errors = []
        page.on('pageerror', lambda error: errors.append(str(error)))
        fixture = PortFixture(page)
        attach(page, args.url)
        wait_state(page, "state.full_profile && state.status === 'Connected' && state.nodes === 1")

        first = open_inspector(page)
        page.set_viewport_size({'width': 470, 'height': 850})
        click(page, '...')
        click(page, 'Hide panel')
        wait_state(page, f"state.views.some(v => v.id === {json.dumps(first)}) && !state.observations.length")

        page.set_viewport_size({'width': 1700, 'height': 1000})
        assert open_inspector(page) == first
        fixture.replace_port()
        wait_state(page, '!state.views.length && !state.observations.length')
        assert not any(view['id'] == first for view in state(page)['views'])
        second = open_inspector(page)
        assert second != first

        reconnect(page)
        wait_state(page, 'state.full_profile && state.nodes === 1 && !state.views.length && !state.observations.length')
        third = open_inspector(page)
        assert third not in (first, second)
        assert len(state(page)['views']) == 1
        assert not errors, errors
        result = dict(hidden=first, reused=first, replacement=second, reconnected=third)
        (args.output / 'results.json').write_text(json.dumps(result, indent=2) + '\n')
        print(json.dumps(result))


if __name__ == '__main__':
    main()
