"""Measure an actual browser FITS download and concurrent panel updates, on a private loopback origin."""

import argparse
from contextlib import contextmanager
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import platform
from pathlib import Path
import statistics
import threading
import time

from playwright.sync_api import sync_playwright

from export_workload import prepare, start_updates, stop_updates, update_state, validate_download

HERE = Path(__file__).resolve().parent


def process_tree(pid):
    """Include the Chromium broker, zygotes, services, and renderers, once each."""
    found = set()
    pending = [pid]
    while pending:
        pid = pending.pop()
        if pid in found:
            continue
        found.add(pid)
        for path in Path(f'/proc/{pid}/task').glob('*/children'):
            try:
                pending.extend(map(int, path.read_text().split()))
            except FileNotFoundError:
                pass
    return found


def memory_sample(pids):
    # PSS apportions shared pages between processes. Never sum process RSS.
    total = 0
    start = time.time_ns()
    for pid in pids:
        fields = Path(f'/proc/{pid}/smaps_rollup').read_text().splitlines()
        total += int(next(field for field in fields if field.startswith('Pss:')).split()[1])
    end = time.time_ns()
    return [(start + end) / 2e6, total / 1024, (end - start) / 1e6]


def renderer_rss(pid):
    resident = int(Path(f'/proc/{pid}/statm').read_text().split()[1])
    return [time.time_ns() / 1e6, resident * os.sysconf('SC_PAGE_SIZE') / 2**20]


@contextmanager
def memory_trace(read_sample, interval):
    samples, errors = [], []
    stop = threading.Event()

    def sample():
        try:
            while not stop.is_set():
                before = time.monotonic()
                samples.append(read_sample())
                stop.wait(max(0, interval - (time.monotonic() - before)))
        except Exception as error:
            errors.append(error)

    sampler = threading.Thread(target=sample)
    sampler.start()
    try:
        yield samples
    finally:
        stop.set()
        sampler.join()
        if errors:
            raise errors[0]


def gaps(timestamps, start, end):
    return [b - a for a, b in zip(timestamps, timestamps[1:]) if a < end and b > start]


def memory_summary(samples, release, revoke):
    baseline = [row[1] for row in samples if release - 1000 < row[0] < release]
    during = [row[1] for row in samples if release <= row[0] <= revoke + 100]
    recovery = [row[1] for row in samples if row[0] >= revoke + 400]
    assert len(baseline) >= 5 and during and recovery
    intervals = [b[0] - a[0] for a, b in zip(samples, samples[1:])]
    return dict(before=statistics.median(baseline), peak=max(during), after=statistics.median(recovery),
                sample_interval_median_ms=statistics.median(intervals), sample_interval_max_ms=max(intervals))


def summary(timing, samples, rss, *, idle_canvas=False):
    release, click, revoke = (timing[key] for key in ('release', 'clicked', 'revoked'))
    assert release <= timing['blob'] <= click < revoke
    record = {}
    for key in ('frames', 'paints'):
        ticks = timing[key]
        if idle_canvas and key == 'paints':
            # A static inspection pane may have no paints between clicks. Only
            # count the part of each paint gap inside the measured export.
            during = [release, *(tick for tick in ticks if release < tick < click), click]
            record[key] = dict(paints_during_export=len(during) - 2,
                               export_max=max(b - a for a, b in zip(during, during[1:])))
            continue
        control = [b - a for a, b in zip(ticks, ticks[1:]) if release - 1200 <= a < b <= release]
        active = gaps(ticks, release, click)
        assert control and active and ticks[-1] >= revoke
        record[key] = dict(baseline_median=statistics.median(control), baseline_max=max(control),
                           export_max=max(active))
    if timing.get('firstWorkerRequest') is not None:
        assert release <= timing['workerCreated'] <= timing['firstWorkerRequest'] <= click
        record['click_to_worker_creation_ms'] = timing['workerCreated'] - release
        record['click_to_first_worker_request_ms'] = timing['firstWorkerRequest'] - release
    record['click_to_download_ms'] = click - release
    record['longest_main_task_ms'] = max((duration for start, duration in timing['longTasks']
                                          if start < click and start + duration > release), default=0)
    record['pss_mib'] = memory_summary(samples, release, revoke)
    record['renderer_rss_mib'] = memory_summary(rss, release, revoke)
    return record


def measure(page, xy, pids, renderer, side):
    before = update_state(page)
    load_at_start = os.getloadavg()
    with (memory_trace(lambda: memory_sample(pids), 0.100) as samples,
          memory_trace(lambda: renderer_rss(renderer), 0.010) as rss):
        page.wait_for_timeout(1600)
        with page.expect_download(timeout=30000) as event:
            page.mouse.click(*xy)
        download = event.value
        page.wait_for_function('window.exportTiming.revoked !== null', timeout=30000)
        page.wait_for_timeout(900)
        timing = page.evaluate('window.exportTiming')
    after = update_state(page)
    assert after['acknowledged'] > before['acknowledged'], (before, after)
    assert download.failure() is None
    oracle = validate_download(download.path(), side)
    download.delete()
    report = summary(timing, samples, rss)
    acks = [t for sequence, t in after['acks'] if sequence >= before['acknowledged']]
    waits = gaps(acks, timing['release'], timing['clicked'])
    assert waits, 'no telemetry acknowledgements bracketing the download'
    report['telemetry_ack_gap_ms'] = max(waits)
    report.update(side=side, acknowledged_before=before['acknowledged'],
                  acknowledged_after=after['acknowledged'], load_average=load_at_start, fits=oracle)
    return dict(summary=report, timing=timing, pss=samples, renderer_rss=rss)


def run(browser_type, chrome, url, trial, side, output):
    browser = browser_type.launch(executable_path=chrome, headless=True,
        args=['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--disable-dev-shm-usage'])
    try:
        cdp = browser.new_browser_cdp_session()
        page = browser.new_page(accept_downloads=True, viewport=dict(width=1800, height=1200))
        errors = []
        page.on('pageerror', lambda error: errors.append(str(error)))
        xy = prepare(page, url, side)
        start_updates(page)
        page.wait_for_timeout(1500)
        page.evaluate((HERE / 'export_timing.js').read_text())
        processes = cdp.send('SystemInfo.getProcessInfo')['processInfo']
        pid = next(proc['id'] for proc in processes if proc['type'] == 'browser')
        # This is a fresh one-page browser. Track the largest renderer after loading the image.
        renderers = [proc['id'] for proc in processes if proc['type'] == 'renderer']
        renderer = max(renderers, key=lambda candidate: renderer_rss(candidate)[1])
        pids = process_tree(pid)
        for attempt in ('first', 'repeat'):
            page.evaluate("""() => {
                Object.assign(window.exportTiming, {frames: [], paints: [], longTasks: [],
                    release: null, blob: null, clicked: null, revoked: null});
            }""")
            result = measure(page, xy, pids, renderer, side)
            assert process_tree(pid) == pids, 'Chromium process set changed in the sampling window'
            assert not errors, errors
            result.update(trial=trial, attempt=attempt, chromium=browser.version,
                          kernel=platform.release(), process_count=len(pids))
            (output / f'{side}-{trial}-{attempt}.json').write_text(json.dumps(result) + '\n')
            print(trial, attempt, json.dumps(result['summary']), flush=True)
        stop_updates(page)
    finally:
        browser.close()


class Assets(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--chromium', required=True)
    parser.add_argument('--dist', type=Path, default=HERE.parents[1] / 'browser/dist')
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--trials', type=int, default=3)
    parser.add_argument('--sides', nargs='+', type=int, default=[512, 4096])
    args = parser.parse_args()
    if not (args.dist / 'index.html').is_file():
        parser.error('build the production release browser before measuring')
    args.output.mkdir(parents=True, exist_ok=True)
    handler = partial(Assets, directory=str(args.dist))
    with ThreadingHTTPServer(('127.0.0.1', 0), handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with sync_playwright() as playwright:
                for i in range(args.trials):
                    for side in (args.sides if i % 2 == 0 else reversed(args.sides)):
                        run(playwright.chromium, args.chromium, f'http://127.0.0.1:{server.server_port}',
                            i + 1, side, args.output)
        finally:
            server.shutdown()
            thread.join()


if __name__ == '__main__':
    main()
