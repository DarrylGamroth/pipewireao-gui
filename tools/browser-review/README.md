# Browser tests

The harness in this directory exercises shared panels in Chromium using
synthetic data. The production browser has a `review` feature that exposes
painted control positions and owned client snapshots for assertions. Test
drivers use real pointer and keyboard input.

## Mocked production browser

Install Trunk, the Rust WASM target, and Playwright with Chromium. From the
repository root, build and serve the instrumented production browser.

```sh
(cd browser && trunk build --locked --release --features review)
python3 -m http.server 18080 --bind 127.0.0.1 --directory browser/dist
```

Run a case with the executable path printed by Playwright when Chromium is
installed. The cases use mock RTC, management and graph endpoints.

```sh
python3 tools/browser-review/browser_state_review.py \
  --url http://127.0.0.1:18080 --chromium /path/to/chromium \
  --case management-receipts --output /tmp/gui-browser-check
```

Use `--case focal-plane` to open the SCC detector and its analysis table,
check the phase column and verify that advancing the orders alone clears
the unmatched measurements.

CI also runs `rtc-deadline`, `sample-deadline` and `batch-disconnect`.
The sample case uses a controlled clock to check stalled handshakes, read-only
retries and idle subscriptions in both bridge profiles. Use `--help` for the full
case list. The `chart-analysis` case renames a chart with F3, exports
its window and checks the source timestamp, signed value and units in
the downloaded CSV. The `spectrum` case feeds Float64 Welch packets through the
mock bridge, switches from PSD to ASD, checks expiry and recovery on the
same subscription, freezes the view and verifies the
downloaded CSV against the original power values. The FITS tools `export_worker_review.py`, `export_profile.py`, and
`large_inspection_review.py` use generated inputs.

Run the accessibility regression against the same server. It checks Chromium's
accessibility tree, keyboard focus, bridge-token editing, session attachment,
Workspace navigation, tab selection and Help against mocked endpoints.

```sh
python3 tools/browser-review/accessibility_review.py \
  --url http://127.0.0.1:18080 --chromium /path/to/chromium
```

## Disconnected panel fixture

Build the fixture with `trunk build --locked --release` from this directory.
Serve its `dist` directory and use `review.py`, `graph_review.py`,
`image_review.py`, or `tiles_review.py` to exercise the rendered panels.
