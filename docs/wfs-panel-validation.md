# Independent Shack–Hartmann panels

## Scope

The `codex/wfs-panels` worktree at
`~/.codex/worktrees/wfs-panels/pipewireao-gui-public` started clean at
`8d26caa71328e00a9add457a0021eb24041a70ec`. The original GUI checkout
was clean. This change uses the instrument's existing detector, slopes,
flux and validity bindings. It requires no RTC or operator-view schema change.

## REVOLT Classic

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

## Verification

Formatting passed with `cargo fmt --all -- --check` and
`cargo fmt-project -- --check`. `cargo clippy --workspace --all-targets
--locked -- -D warnings` and `cargo check-wasm --locked` passed. The
vendored Smithay client toolkit emitted five warnings.

`scripts/test-native-coverage.sh` passed the workspace, private registry,
engineering, module lifecycle, RTC and browser stream checks. Native line
coverage was 82,730 / 90,130 (91.79%, gate 90.01%). The report covered
677 / 725 instrumented added or changed Rust lines (93.38%) against
`8d26caa`. Region coverage was 90.15% and function coverage was 90.46%.
LLVM reported one profile hash mismatch. `llvm-cov report --dump` traced
it to `pipewire__module_init` in the unchanged bridge module. The private
core logged two busy ports during teardown. Both module load/unload cycles
and the final unload check passed.
