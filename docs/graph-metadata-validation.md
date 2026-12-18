# Graph and shape settings checks, 18 December 2026

The `codex/graph-metadata` worktrees under `~/.codex/worktrees/graph-metadata/`
started clean. The GUI checkout `pipewireao-gui-public` used
`c5364cc8ad2b0041ae97e9f3aefd9812f5ee62af`. The RTC checkout `pipewireao-rtc`
used `22c2c62f8388b2cbf1e0dcc564f7ec918ac44227`. The two original checkouts
had 14 and 13 pre-existing status entries respectively.

## Graph expansion

The RTC publisher produced 3,742 bytes of JSON for Classic CPU WFS. Its
Julia controller has 11 stages, 10 links, 21 inputs and 9 outputs.
The private registry test `peer_settings_and_rtc_graph_follow_node_info`
used this document via `PIPEWIREAO_GUI_TEST_GRAPH_JSON`. It followed a
controller property update and resolved the graph on a second PipeWire
connection. Native egui input and TUI tests exercise expansion inside the
existing graph. A loopback Chromium fixture displayed the Classic stages,
the calibration to Shack-Hartmann link and the raw input, then collapsed
the node. Julia and FGN publication were tested with configuration fixtures.

## Settings across clients

The [editor tests](../crates/client/src/dm_control.rs) pass a submitted
description between two control models. They check mixed manual, modal and
Fourier contributions, the unselected actuator's signed zero, rejected
descriptions and absence of a return command. The Chromium `dm-deadline`
fixture finished a local drag, then delivered a second client's −10 nm OPD
offset before its description. The slider followed the peer and the outbound
command count stayed at two for the original drag. The test waits for final
readback because the previous command can already have an acknowledgement.
A change during an outstanding local edit still triggers conflict handling.

## Validation boundaries

The locked native workspace tests, registry and engineering fixtures passed.
The first live fixture run timed out waiting for the Julia observation nodes.
Rerunning the live portion of `scripts/test-native-coverage.sh` passed the
native lifecycle, RTC Status, two Chromium streams, session switching and
module unload without changing a timeout. Focused workspace tests ran again
after expanding the invalid settings cases. The final LLVM report covered
91,074 of 100,829 native lines (90.33%). Intersecting added Rust lines with
the LCOV line records, including tests, gave 748 of 823 (90.89%).
LLVM reported one function profile mismatch, also recorded in the
[chart analysis checks](chart-analysis-validation.md). WASM is outside
those totals. All three WASM checks and both browser Clippy checks passed.

The live Classic CPU session and the service on port 8081 kept their existing
processes. The peer edit was simulated in Chromium. The two-browser live
fixture tested independent connections and switching. No command was sent
to a live mirror and no hardware or timing qualification was performed.
