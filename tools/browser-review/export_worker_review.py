"""Compare production FITS downloads and exercise browser worker failure recovery."""

import argparse
from contextlib import contextmanager
import filecmp
from functools import partial
import hashlib
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import threading
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

from export_profile import Assets
from export_workload import FITS_BLOCK, fits_header, prepare, validate_download

HERE = Path(__file__).resolve().parent
HTTP_HOST = 'fits-review.test'
WORKER_SCRIPT = 'fits-export-worker.js'
EXPORT_MILLISECONDS = 1704164645123


class WorkerAssets(Assets):
    def do_GET(self):
        if self.server.worker_failure is not None:
            if self.path == '/' and self.headers['Host'].startswith('127.0.0.1:'):
                # Only the browser knows this alias. The actual listener stays on loopback.
                self.send_response(302)
                self.send_header('Location', f'http://{HTTP_HOST}:{self.server.server_port}/')
                self.end_headers()
                return
            if Path(urlsplit(self.path).path).name == WORKER_SCRIPT:
                if not self.server.worker_requested.is_set():
                    self.server.worker_requested.set()
                    self.server.worker_failure.wait(timeout=20)
                    self.send_error(404)
                    return
        super().do_GET()


@contextmanager
def serve(dist, worker_failure):
    with ThreadingHTTPServer(('127.0.0.1', 0), partial(WorkerAssets, directory=str(dist))) as server:
        server.worker_failure = worker_failure
        server.worker_requested = threading.Event()
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f'http://127.0.0.1:{server.server_port}', server.worker_requested
        finally:
            if worker_failure is not None:
                worker_failure.set()
            server.shutdown()
            thread.join()


def prepare_browser(page, url, side):
    xy = prepare(page, url, side)
    # web-time reads Date.now() on the UI thread when the canvas button accepts the export.
    page.evaluate('(stamp) => { Date.now = () => stamp; }', EXPORT_MILLISECONDS)
    return xy


def wait_for_paint(page):
    page.evaluate('() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))')


def check_failures(page, xy, requested, release_failure, downloads):
    page.evaluate("""(script) => {
        const observed = window.exportWorkers = {started: 0, errors: 0, posts: 0, rejections: []};
        window.Worker = new Proxy(window.Worker, {
            construct(Worker, args) {
                const worker = new Worker(...args);
                if (new URL(args[0], location.href).pathname.endsWith('/' + script)) {
                    const attempt = ++observed.started;
                    worker.addEventListener('error', () => observed.errors++);
                    worker.addEventListener('message', ({data}) => {
                        if (data?.error) observed.rejections.push(data.error);
                    });
                    const send = worker.postMessage.bind(worker);
                    worker.postMessage = (message, transfer) => {
                        observed.posts++;
                        if (attempt === 2 && message instanceof Uint8Array) {
                            // Keep the description valid, then end one sample short.
                            message = message.subarray(0, message.length - 4);
                        }
                        return send(message, transfer);
                    };
                }
                return worker;
            }
        });
    }""", WORKER_SCRIPT)
    page.mouse.click(*xy)
    assert requested.wait(timeout=10), 'export did not request the actual worker script'
    for _ in range(2):
        wait_for_paint(page)
        page.mouse.click(*xy)
    wait_for_paint(page)
    assert page.evaluate('window.exportWorkers') == dict(started=1, errors=0, posts=1, rejections=[])
    assert not downloads, 'download started while worker script was blocked'

    release_failure.set()
    page.wait_for_function('window.exportWorkers.errors === 1', timeout=10000)
    wait_for_paint(page)
    assert not downloads, 'worker load failure produced a download'

    page.mouse.click(*xy)
    page.wait_for_function('window.exportWorkers.rejections.length === 1', timeout=10000)
    wait_for_paint(page)
    rejected = page.evaluate('window.exportWorkers')
    assert (rejected['started'], rejected['errors'], rejected['posts']) == (2, 1, 4), rejected
    assert rejected['rejections'] == ['FITS source contains fewer bytes than declared'], rejected
    assert not downloads, 'FITS encoder rejection produced a download'


def capture(browser_type, chromium, dist, side, output, fail=False):
    browser = browser_type.launch(executable_path=chromium, headless=True,
        args=['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--disable-dev-shm-usage',
              '--no-proxy-server', f'--host-resolver-rules=MAP {HTTP_HOST} 127.0.0.1'])
    errors, downloads = [], []
    failure = threading.Event() if fail else None
    try:
        page = browser.new_page(accept_downloads=True, viewport=dict(width=1800, height=1200))
        page.on('pageerror', lambda error: errors.append(str(error)))
        page.on('download', lambda download: downloads.append(download))
        with serve(dist, failure) as (url, requested):
            xy = prepare_browser(page, url, side)
            if fail:
                assert not page.evaluate('isSecureContext'), page.url
                check_failures(page, xy, requested, failure, downloads)

            page.evaluate((HERE / 'export_timing.js').read_text())
            with page.expect_download(timeout=30000) as event:
                page.mouse.click(*xy)
            download = event.value
            page.wait_for_function('window.exportTiming.revoked !== null', timeout=10000)
            assert download.failure() is None
            assert downloads == [download], 'expected exactly one deliberate download'
            assert not errors, errors
            if fail:
                workers = page.evaluate('window.exportWorkers')
                assert (workers['started'], workers['errors'], workers['posts']) == (3, 1, 7), workers
                assert len(workers['rejections']) == 1, workers
            download.save_as(output)
            return download.suggested_filename, browser.version
    finally:
        browser.close()


def check_export_time(path, side):
    with path.open('rb') as stream:
        primary = fits_header(stream)
        assert primary['DATE'] == '2024-01-02T03:04:05.123000000', primary
        size = side * side * 4
        stream.seek(size + (-size % FITS_BLOCK), 1)
        table = fits_header(stream)
        properties = json.loads(stream.read(int(table['NAXIS1'])))['properties']
        assert properties['exported_at_unix_nanoseconds'] == str(EXPORT_MILLISECONDS * 1_000_000)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--chromium', required=True)
    parser.add_argument('--baseline-dist', type=Path, required=True)
    parser.add_argument('--dist', type=Path, default=HERE.parents[1] / 'browser/dist')
    args = parser.parse_args()
    for dist in (args.baseline_dist, args.dist):
        if not (dist / 'index.html').is_file():
            parser.error(f'missing production browser build at {dist}')

    with sync_playwright() as playwright, TemporaryDirectory() as temp:
        for side in (512, 4096):
            baseline, worker = Path(temp) / 'baseline.fits', Path(temp) / 'worker.fits'
            expected, _ = capture(playwright.chromium, args.chromium, args.baseline_dist, side, baseline)
            actual, chromium = capture(playwright.chromium, args.chromium, args.dist, side, worker,
                                       fail=side == 512)
            assert actual == expected, (actual, expected)
            assert filecmp.cmp(baseline, worker, shallow=False), ('FITS byte mismatch', side)
            check_export_time(worker, side)
            oracle = validate_download(worker, side)
            with worker.open('rb') as stream:
                digest = hashlib.file_digest(stream, 'sha256').hexdigest()
            print(json.dumps(dict(side=side, filename=actual, sha256=digest,
                chromium=chromium, insecure_http_failures_and_retry=side == 512, **oracle)), flush=True)


if __name__ == '__main__':
    main()
