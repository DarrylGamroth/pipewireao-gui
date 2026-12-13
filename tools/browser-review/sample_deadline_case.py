"""Exercise sample verification and exact-route retry without touching the primary connection."""

import time

from browser_fixture import PIXELS, Fixture, envelope, long, pod, record, text
from live_review import connect, open_menu, state, wait_state
from review import click
from rtc_deadline_case import advance_clock, open_clocked_browser


class SampleFixture(Fixture):
    def observation_handshake(self, route, path, hello):
        if path == '/samples':
            attempt = self.sockets.count(path)
            if attempt == 1:  # Silent, even before Hello.
                return
            if attempt in (2, 3):
                route.send(envelope(1, hello))
                if attempt == 3:  # Connected, but the selected source is absent.
                    route.send(envelope(2, record(long(1), text('Connected'), pod(1),
                                                  record(), record(), record())))
                return
        super().observation_handshake(route, path, hello)

    def subscribed(self, route, request, selection):
        if len(self.sample_routes) == 1:  # Withhold the first Subscribe reply.
            return
        if len(self.sample_routes) == 2:  # A sample cannot stand in for an acknowledgement.
            self.sample(route, 90)
            return
        super().subscribed(route, request, selection)


def assert_open(page, attempt):
    # Let the browser poll at the simulated time without sending input or traffic.
    page.evaluate("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")
    assert page.evaluate("""n => {
        const samples = receiptClock.sockets.filter(s => new URL(s.url).pathname === '/samples');
        return samples.length === n && samples.at(-1).readyState === WebSocket.OPEN;
    }""", attempt), attempt


def sample_deadline(page, url, full):
    selection = dict(optical_classification='fringed', trigger_state='low')
    config = PIXELS.replace('media_name: pixels}',
                            'media_name: pixels, optical_classification: fringed, trigger_state: low}')
    fixture = SampleFixture(page, full=full, config=config)
    open_clocked_browser(page, url)
    connect(page)
    wait_state(page, "state.status === 'Connected' && state.configuration_ready")
    page.wait_for_function("""() => receiptClock.sockets.some(s =>
        new URL(s.url).pathname === '/samples' && s.readyState === WebSocket.OPEN)""", timeout=5000)
    page.evaluate('receiptClock.freeze()')
    events, generation = fixture.events, state(page)['generation']

    # No primary traffic or UI input should be needed to wake a stalled attempt.
    for attempt, retry_ms in enumerate((500, 1000, 2000, 4000), start=1):
        assert fixture.sockets.count('/samples') == attempt, fixture.sockets
        if attempt == 4:
            # Receiving Registry and sending Subscribe happen on different callbacks.
            deadline = time.monotonic() + 5
            while not fixture.selections and time.monotonic() < deadline:
                page.wait_for_timeout(20)
            assert fixture.selections == [selection], fixture.selections
        if attempt == 1:  # The clock was frozen after the first socket opened.
            advance_clock(page, 5000)
        else:
            advance_clock(page, 4999)
            assert_open(page, attempt)
            advance_clock(page, 1)
        page.wait_for_function("n => receiptClock.closes['/samples'] === n",
                               arg=attempt, timeout=5000)
        advance_clock(page, retry_ms)
        if attempt < 4:
            # Wait for Hello alone, then Hello + Registry on each subsequent socket.
            page.wait_for_function("n => receiptClock.messages['/samples'] === n",
                                   arg=2 * attempt - 1, timeout=5000)

    # The premature sample must cause immediate retirement, without advancing time.
    page.wait_for_function("receiptClock.closes['/samples'] === 5", timeout=5000)
    assert not state(page)['selected_frames']
    received = page.evaluate("receiptClock.messages['/samples']")
    advance_clock(page, 5000)  # Retry delay is now capped.
    page.wait_for_function("n => receiptClock.messages['/samples'] === n + 3",
                           arg=received, timeout=5000)
    assert fixture.selections == [selection] * 3, fixture.selections

    # The acknowledged socket can remain idle indefinitely and still deliver.
    advance_clock(page, 15000)
    assert_open(page, 6)
    fixture.sample(fixture.sample_routes[-1], 95)
    wait_state(page, 'state.selected_frames?.[0]?.sequence === 95')
    current = state(page)
    assert current['generation'] == generation and fixture.events == events, fixture.sockets
    assert current['status'] == 'Connected' and not current['frames']
    return dict(attempts=6, selected_sequence=95)


class RateFixture(Fixture):
    def __init__(self, page):
        super().__init__(page)
        self.updates = []

    def update_rate(self, route, request, period):
        self.updates.append(period)
        if len(self.updates) > 1:
            super().update_rate(route, request, period)


def rate_deadline(page, url):
    fixture = RateFixture(page)
    open_clocked_browser(page, url)
    connect(page)
    page.wait_for_function("receiptClock.messages['/samples'] === 3", timeout=5000)
    generation = state(page)['generation']

    def change_rate(current, target):
        open_menu(page, 'Preferences')
        click(page, current, settled=True)
        click(page, target, settled=True)
        page.keyboard.press('Escape')

    change_rate('10 Hz', '15 Hz')
    assert fixture.updates == [67], fixture.updates
    advance_clock(page, 5000)
    page.wait_for_function("receiptClock.closes['/samples'] === 1", timeout=5000)
    advance_clock(page, 500)
    page.wait_for_function("receiptClock.messages['/samples'] === 6", timeout=5000)
    assert fixture.subscriptions == [100, 67], fixture.subscriptions

    change_rate('15 Hz', '10 Hz')
    page.wait_for_function("receiptClock.messages['/samples'] === 7", timeout=5000)
    assert fixture.updates == [67, 100], fixture.updates
    advance_clock(page, 15000)
    assert_open(page, 2)
    assert state(page)['generation'] == generation
    return dict(updates=fixture.updates, subscriptions=fixture.subscriptions)
