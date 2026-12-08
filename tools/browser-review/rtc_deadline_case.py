"""Check RTC deadlines using real WebSocket callbacks and deferred UI polling."""

from dm_deadline_case import DmFixture, EXPECTED_PISTON_VECTOR, edit_fixture_piston
from live_review import state, wait_state, connect, disconnect, open_event_log
from review import click, text_at


def open_clocked_browser(page, url, *, freeze_status=False):
    page.add_init_script("""(() => {
        const now = performance.now.bind(performance);
        const raf = requestAnimationFrame.bind(window);
        const cancelRaf = cancelAnimationFrame.bind(window);
        const scheduled = new Map();
        const clock = window.receiptClock = {
            time: null, shift: 0, paused: false, hidden: false, sockets: [], messages: {}, closes: {},
            freeze: () => { clock.time = Math.ceil((now() + clock.shift) / 1000) * 1000; },
        };
        Object.defineProperty(performance, 'now', {value: () => clock.time ?? now() + clock.shift});
        Object.defineProperty(document, 'visibilityState', {get: () => clock.hidden ? 'hidden' : 'visible'});
        window.requestAnimationFrame = callback => {
            const run = time => {
                if (clock.paused) {
                    scheduled.set(id, raf(run));
                } else {
                    scheduled.delete(id);
                    callback(time);
                }
            };
            const id = raf(run);
            scheduled.set(id, id);
            return id;
        };
        window.cancelAnimationFrame = id => {
            cancelRaf(scheduled.get(id) ?? id);
            scheduled.delete(id);
        };
    })()""")
    page.goto(url)
    page.wait_for_function("document.getElementById('paint-evidence')?.textContent", timeout=60000)
    page.evaluate("""freezeStatus => {
        const Socket = WebSocket;
        const clock = receiptClock;
        window.WebSocket = class extends Socket {
            constructor(url, ...args) {
                super(url, ...args);
                const path = new URL(url).pathname;
                clock.sockets.push(this);
                this.addEventListener('message', () => clock.messages[path] = (clock.messages[path] || 0) + 1);
                this.addEventListener('close', () => clock.closes[path] = (clock.closes[path] || 0) + 1);
            }
            send(data) {
                if (freezeStatus && clock.time === null && new URL(this.url).pathname === '/rtc') {
                    clock.freeze();
                }
                super.send(data);
            }
        };
    }""", freeze_status)


def pause_frames(page, path):
    return page.evaluate("""path => {
        receiptClock.paused = true;
        return receiptClock.messages[path] || 0;
    }""", path)


def advance_clock(page, elapsed_ms, *, resume=True):
    page.evaluate("""([elapsed, resume]) => {
        if (receiptClock.time === null) receiptClock.shift += elapsed;
        else receiptClock.time += elapsed;
        if (resume) receiptClock.paused = false;
    }""", [elapsed_ms, resume])


def wait_message(page, path, count):
    page.wait_for_function("([path, count]) => receiptClock.messages[path] === count + 1",
                           arg=[path, count], polling=10, timeout=5000)


def silent_selection(page, url):
    fixture = DmFixture(page)
    fixture.hold_selection = True
    open_clocked_browser(page, url)
    connect(page)
    text_at(page, 'Verifying…')
    assert state(page)['rtc']['diagnostic'] is None
    advance_clock(page, 45001)
    expired = wait_state(page, "state.rtc.diagnostic?.includes('before verified selection') && state.rtc")
    open_event_log(page)
    text_at(page, expired['diagnostic'])
    assert not expired['connected'] and not expired['pending'] and not fixture.offsets
    assert fixture.sockets.count('/rtc') == 1
    return dict(closed=True, offset_messages=0)


def silent_status(page, url):
    fixture = DmFixture(page)
    fixture.hold_attachment_status = True
    open_clocked_browser(page, url, freeze_status=True)
    connect(page)
    sent = wait_state(page, 'state.rtc.connected && state.rtc.pending && state.rtc')
    assert fixture.held_status and not sent['enabled'], sent
    advance_clock(page, 44999)
    assert state(page)['rtc']['pending'] == sent['pending']
    advance_clock(page, 1)
    wait_state(page, "!state.rtc.connected && !state.rtc.pending && state.rtc.diagnostic?.includes('RTC read timed out')")
    assert fixture.sockets.count('/rtc') == 1 and not fixture.offsets
    return dict(deadline_ms=45000, offset_messages=0)


def deferred_status(page, url, on_time):
    fixture = DmFixture(page)
    fixture.hold_attachment_status = True
    open_clocked_browser(page, url, freeze_status=True)
    connect(page)
    sent = wait_state(page, 'state.rtc.connected && state.rtc.pending && state.rtc')
    count = pause_frames(page, '/rtc')
    advance_clock(page, 44999 if on_time else 45000, resume=False)
    route, reply = fixture.held_status
    route.send(reply)
    wait_message(page, '/rtc', count)
    assert state(page)['rtc']['pending'] == sent['pending']
    advance_clock(page, 15000)
    if on_time:
        wait_state(page, 'state.rtc.connected && state.rtc.fresh_status && !state.rtc.pending')
    else:
        wait_state(page, "!state.rtc.connected && state.rtc.diagnostic?.includes('RTC read timed out')")
        fixture.held_status = None
        disconnect(page)
        connect(page)
        replacement = wait_state(page, f"state.rtc.generation > {sent['generation']} && state.rtc.pending && state.rtc")
        page.evaluate("""reply => {
            const old = receiptClock.sockets.find(socket => new URL(socket.url).pathname === '/rtc');
            old.dispatchEvent(new MessageEvent('message', {data: Uint8Array.from(reply).buffer}));
        }""", list(reply))
        assert state(page)['rtc']['pending'] == replacement['pending']
        fresh_route, fresh_reply = fixture.held_status
        fresh_route.send(fresh_reply)
        wait_state(page, 'state.rtc.connected && state.rtc.fresh_status && !state.rtc.pending')
    assert not fixture.offsets
    return dict(on_time=on_time, admitted=on_time, replacement_verified=not on_time)


def edit_timeout(page, url, submit):
    fixture = DmFixture(page)
    open_clocked_browser(page, url)
    connect(page)
    wait_state(page, 'state.instrument_verified && state.rtc.graph_session_matches && !state.rtc.pending')
    click(page, 'Shape control', side='tree')
    wait_state(page, "state.rtc.dm_controls.some(c => c.observed.length === 1 && c.observed[0] === 0)")
    edit_fixture_piston(page)
    wait_state(page, 'state.rtc.preflight_pending')
    if submit:
        route, reply = fixture.held_status
        route.send(reply)
        wait_state(page, 'state.rtc.dm_issued && state.rtc.pending')
    advance_clock(page, 45001)
    expired = wait_state(page, '!state.rtc.connected && !state.rtc.pending && state.rtc')
    diagnostic = expired['diagnostic']
    assert ('submitted outcome is unknown' if submit else 'edit was not sent') in diagnostic, expired
    assert len(fixture.offsets) == int(submit) and fixture.sockets.count('/rtc') == 1
    if submit:
        assert fixture.offsets == [EXPECTED_PISTON_VECTOR], fixture.offsets
        assert any('Unknown' in entry and 'Parameter' in entry for entry in expired['history']), expired
    return dict(diagnostic=diagnostic, offset_messages=len(fixture.offsets))


def rtc_deadlines(new, url):
    cases = [('silent_selection', silent_selection, ()),
             ('silent_status', silent_status, ()),
             ('on_time_late_paint', deferred_status, (True,)),
             ('late_reply', deferred_status, (False,)),
             ('verification', edit_timeout, (False,)),
             ('submitted_edit', edit_timeout, (True,))]
    results = {}
    for name, case, args in cases:
        context, page = new()
        try:
            results[name] = case(page, url, *args)
        finally:
            context.close()
    return results
