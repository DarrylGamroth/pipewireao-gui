# Linked display views and Shack–Hartmann selection

## Scope

The `codex/wfs-panels` worktree at
`~/.codex/worktrees/wfs-panels/pipewireao-gui-public` started clean at
`8d26caa71328e00a9add457a0021eb24041a70ec`. The original GUI checkout
was clean. This change uses the instrument's existing detector, slopes,
flux and validity bindings. It requires no RTC or operator-view schema change.

## REVOLT Classic fixture checks

The installed Classic definition (SHA-256 `af28baf603007e1898746182b8b0a72f00d4e8ce76b2929fea78ede8a1dd3037`)
and operator views (SHA-256 `77f8d9706bdee4f0964c663a65ce4f1d033e764f3f6ece8af8381d3eeaa2f1ee`)
describe a 352 × 352 detector with 188 subapertures of 22 × 22 pixels.
Both checks used generated, sequence-matched frames with known slopes
and a distinct flux for each subaperture. The installed launcher pins
Julia 1.13.4, which was absent. These are client tests with Classic
geometry and bindings. They do not validate live simulator or hardware data.

- The TUI check loaded the complete installed operator views and resolved
  the instrument. Three 90 × 53 panels shared four source requests. Down
  in Slopes selected 2 / 188. All three readouts showed origin `(154, 0)`,
  slopes `0.25000` and `-0.50000`, flux `2001.000` and validity `Yes`.
  All 188 arrows rendered. Clicking Detector selected 1 / 188 in Flux.
- A release review build in headless Chromium used the Classic SHWFS
  view with resolved geometry and the browser fixture's isolated transport.
  The fixture supplied the four sources and the declared summary. Clicks
  in Detector, Flux and Slopes moved the selection from 1 to 4. Returning
  to Detector retained 4 / 188, `(198, 0)` and `2003.000`.
- Workspace regression tests cover synchronized selection, missing groups,
  invalid samples, panel visibility, releasing detector pixels while the
  maps remain open and compact terminal rendering.

## Live Classic CPU check

Tested `82a7755` in a separate Classic installation with Julia 1.13.5,
PipeWireAORTC 0.7.42 and the 4.0.12 native SDK. The original installation
was unchanged. Both input hashes above matched. The simulator reported
`backend=cpu` and a 352 × 352 frame. Its configuration specified a 500 Hz
simulation rate paced at 10 Hz. The RTC reported Running with 20 owned
links and zero discarded buffers at the status check.

- In a 315 × 65 terminal, opened Detector, Flux and Slopes together. Used
  Down and Right to advance from subaperture 1 through 4 across panels,
  then Table, Home and Map to return to 1. Compared the index, origin,
  X and Y slopes, flux and validity in all three panels at each step.
  The readouts agreed as the measurements changed.
- In Chromium, clicked the next subaperture in each panel in turn.
  The three selection outlines moved together and the same six fields
  agreed on successive live samples. At 4 / 188 all three showed
  `(198, 0)`. In a second layout with Detector hidden, both maps still
  updated and shared selection. Only flux, slopes and validity streamed.
- The production browser passed the outline and detector update check
  at 1550 × 800. With headless software rendering at 2400 × 1120, a
  full-window capture coincided with sample acknowledgement timeouts
  and a temporary loss of detector pixels. Repeating the three clicks
  at that size without capture kept all five active streams advancing.
  These checks establish simulator behaviour only.

## Configurable views

The follow-up on the same branch replaces the separate sensor panel IDs
with numbered instances of the configured view. The original ID stays
valid. The clients keep selection and observation identity with the source
and store display choices with the instance. The same mechanism supports
mirror products and charts, plus images and video in the GUI. Shape control
continues to have a single editor.

Repeated the Classic CPU checks against the same session and bindings.

- In Chromium, used **Add view** twice and clicked subapertures across
  Detector, Flux and Slopes. The six readout fields agreed and changed
  with the live samples. Changed Slopes to a second Detector. Disconnect
  and Connect restored all three views and resumed the five streams.
- Adding a second focal-plane image or RMS chart left one source stream
  active in each test. Two Demanded maps used the same three mirror streams.
- The release build on loopback passed the 1550 × 800 check through
  subaperture 4. During a concurrent build a capture again coincided with
  a timeout. A separate run with 1.45 s between clicks passed. These
  checks cover selection and recovery. Rendering latency remains unmeasured.
- In the TUI, created views from Settings and with `+`. Verified the same
  three live sensor readouts and Table selection. Added two Demanded maps
  and two RMS plots. With the originals hidden, both maps followed actuator
  3 of 277 and both histories advanced. Restarting restored the seven views,
  independent display settings and fresh histories. The final RTC status
  was Running with 20 owned links and zero discarded buffers.

The focused run passed 188 tests with
`cargo test --locked -p pipewireao-gui -p pipewireao-tui -p pipewireao-gui-desktop -- wfs shack_hartmann workspace chart_copies duplicate_mirror ordinary_camera add_view`.
The new chart test checks per-view background collection and releasing
the last reference. The keyboard test changes the display in both directions
and restores it from the saved settings.

## Verification

Formatting passed with `cargo fmt --all -- --check` and
`cargo fmt-project -- --check`. `cargo clippy --workspace --all-targets
--locked -- -D warnings` and `cargo check-wasm --locked` passed. The
vendored Smithay client toolkit emitted five warnings.

`scripts/test-native-coverage.sh` passed the workspace, private registry,
engineering, module lifecycle, RTC and browser stream checks. Native line
coverage was 83,391 / 90,884 (91.76%, gate 90.01%). The report covered
1,453 / 1,595 instrumented added or changed Rust lines (91.10%) against
`8d26caa`. Region coverage was 90.12% and function coverage was 90.52%.
LLVM reported one profile hash mismatch. On the earlier run,
`llvm-cov report --dump` identified `pipewire__module_init` in the unchanged
bridge module. The private core logged busy ports at teardown. Both module
load/unload cycles and the final unload check passed.

## Image range and SHWFS flux follow-up, 2026-12-14

Reviewed clean branch `codex/ndarray-range-20261214` at `e4a71da` against
`main` at `e662550` in the `ndarray-range-20261214/pipewireao-gui-public`
worktree. Follow-up changes cover Workspace view management and Session
controls. A test RTC reproduced an unclickable loop button when another tile
had focus. The same test passed after separating mouse registration from
keyboard focus. The Classic CPU session also reported Fault with no owned
links. Failed graph reads obscured the fault in the TUI. Pausing automatic
graph reads during Fault preserved the owner's status in the live TUI.
The expiry log did not identify the originating command.

Formatting, native Clippy, WASM checks, browser accessibility checks and
`scripts/test-native-coverage.sh` passed. Native line coverage was
85,217 / 92,651 (91.98%) and 840 / 896 instrumented changed Rust lines
(93.75%) against `e662550`. LLVM reported one profile mismatch.
The vendored Smithay toolkit still emitted five warnings. Loop writes were
tested against a test owner. No real loop transition was needed.
