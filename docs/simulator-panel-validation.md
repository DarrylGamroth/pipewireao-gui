# Simulator panel validation

## Scope and revisions

The two `codex/simulator-panel` checkouts under
`~/.codex/worktrees/simulator-panel/` started clean. The GUI base was
`a8f6825` and the simulations base was `1925af1`. The instrument changes are
in `2f1db2e`. The original GUI checkout was clean. The simulations checkout
had local CAL2 documents and Copper project files. Its separate RTC and HIL
migration remained outside this change.

## Instrument profiles

Julia 1.13.5 ran the checks. The instrument project requires Julia 1.13.
The CPU environment used AdaptiveOpticsSim 0.4.3, AdaptiveOpticsSimPipeWireHIL
0.5.16, PipeWireAORTC 0.7.47, PipeWireAO 0.9.10 and SDK 4.0.13+0.

- `test/simulator_views.jl` passed 38 checks for 11 view files across GPI2,
  CAL2, SPIDERS, REVOLT Classic and REVOLT Copper. It compares each view's
  node and media selectors with the simulation owner's control node. On GPI2
  the woofer node had no source parameters. The WFS node published the
  acknowledgement and plant metadata.
- Exported GPI2 simulator and Copper managed CPU profiles to disposable
  directories with `tools/build.jl` and the example CPU host configurations.
  `test/gpi2_detector_display.jl` passed 13 checks on the sealed GPI2 export.
- The 38 profile checks also passed with the in-progress GPI2 project in a
  scratch environment. The offline registry lacked HIL 0.6, so this check used
  local package sources for RTC 0.8.0 and HIL 0.6.0. Only the profile contract
  was tested with those versions.

## Private GPI2 CPU run

A temporary copy of the managed HIL private-core fixture ran the exported
acquisition owner on its own PipeWire core. A synthetic peer returned zero
commands for the woofer, tweeter and tip/tilt stage. The fixture queried the
source every five frames and used its lifecycle protocol to pause and reset.
Two early attempts timed out when the probe stopped serving commands during
inspection or left a query pending. Keeping the peer active through each reply
resolved both cases without changing production timeouts. Two completed runs
passed 14 of 14 fixture checks each.

Temporary native probes loaded the sealed operator views and consumed the live
graph through the native adapter. They inspected egui text and the Ratatui
test terminal. Both renderers showed the CPU source, a 2 kHz model rate,
500 µs period and 500 µs exposure. The final run produced six successful
render checks. Running observations were sampled independently.

| State | egui sequence | TUI sequence | Generation | Model time |
| --- | ---: | ---: | ---: | --- |
| Running | 10 | 15 | 1 | 5 ms and 7.5 ms |
| Paused | 17 | 17 | 1 | 8.5 ms |
| Reset, paused | 0 | 0 | 2 | 0 s |

The fixture drove the acquisition source. Button and keyboard tests separately
verified RTC command routing and refusal on a mismatched session. The final
terminal event filtering and clock injection were checked by the Rust suite
after the live run. There was no deployed browser, closed-loop performance or
physical hardware test.

## Client checks

- `cargo fmt-project --check`, workspace Clippy with warnings denied and
  `cargo test --locked --workspace` passed. The suite reported 1,792 passed and
  25 ignored. Separate private registry and engineering runs passed four and
  two checks respectively.
- `cargo check-wasm`, `cargo check-browser-live`, `cargo check-browser`, WASM
  Clippy for both browser manifests and the browser dependency checks passed.
- Native LLVM line coverage from 11 workspace test binaries was 86,910 of
  97,631 lines (89.02%). Changed production lines covered 348 of 371 (93.80%),
  excluding test files and the new module's inline test block. This local
  measurement excludes the additional CI runtime fixtures and does not
  establish a CI coverage result.

See the [operator guide](gui-guide.md#simulator) and
[live controls proposal](simulator-controls.md).
