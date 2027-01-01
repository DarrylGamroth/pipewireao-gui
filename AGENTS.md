# Repository agent instructions

## Stable purpose and boundaries

This repository owns the detachable PipeWireAO engineering GUI. It provides
inspection, bounded sample observation, visualization, and direct engineering
access to generic controls advertised by PipeWire nodes. The GUI does not own
RTC lifecycle, graph realization, runner state, or frame processing.

The maintained GUI boundary and delivery direction are in
[`docs/workstation-design.md`](docs/workstation-design.md). Use canonical
PipeWireAO and RTC terms; DAW terminology describes interaction only.

The sibling `pipewireao-rtc` repository owns RTC architecture and product
authority. Its maintained documents and active baseline are defined in
[`docs/development-contract.md`](docs/development-contract.md#purpose-and-authority).
The former full-RTC proposal in the sibling RTC repository is inactive design
input; do not load or implement it unless asked to promote a deferred capability.

Core GUI invariants:

- Keep sample observation optional, read-only by default, bounded, and non-gating.
- Submit RTC mutations only after fresh native session verification and
  explicit operator opt-in; treat unknown outcomes as unknown and never retry
  or rebind them.
- Panels consume owned snapshots and never retain native PipeWire buffer leases.

## Task-specific reading

Read the applicable contract sections and linked design/schema references. Do
not load all architecture, operations, and roadmap material for ordinary GUI work.

| Work | Start here |
| --- | --- |
| Panels, workspace, presentation, operator views, language | [`GUI implementation boundary`](docs/development-contract.md#gui-implementation-boundary), [`Client architecture`](docs/development-contract.md#client-architecture), [`Workspace layout and presentation`](docs/development-contract.md#workspace-layout-and-presentation); relevant `docs/workstation-design.md`, or `docs/language.md` |
| RTC session discovery, native controls, connection behavior | [`Purpose and authority`](docs/development-contract.md#purpose-and-authority), [`Active RTC boundary`](docs/development-contract.md#active-rtc-boundary), [`Client architecture`](docs/development-contract.md#client-architecture); [`docs/NATIVE_RTC_CLIENT.md`](docs/NATIVE_RTC_CLIENT.md) |
| PipeWire/SPA observation and native adapter | [`Repository boundaries`](docs/development-contract.md#repository-boundaries), [`Client architecture`](docs/development-contract.md#client-architecture); relevant public PipeWireAO contract |
| Science camera, AO preview, actuator-layout | [`GUI implementation boundary`](docs/development-contract.md#gui-implementation-boundary), [`Operator-view schema and kinds`](docs/development-contract.md#operator-view-schema-and-kinds); relevant design in `docs/` |
| Validation harness or evidence | [`Change and validation discipline`](docs/development-contract.md#change-and-validation-discipline); relevant validation record |
| RTC architecture, deployment, or control semantics | [`Purpose and authority`](docs/development-contract.md#purpose-and-authority), [`Active RTC boundary`](docs/development-contract.md#active-rtc-boundary), [`Repository boundaries`](docs/development-contract.md#repository-boundaries); sibling RTC task index, then relevant clauses and cited dependencies |

## Change discipline

- Inspect the complete worktree before editing. Treat existing changes as user-owned. Keep changes within requested scope and preserve unrelated work.
- Always create or reuse a task branch before editing, in this checkout or a
  dedicated worktree. Keep implementation work off the default branch.
- Commit each coherent change as you work. Make a checkpoint commit before
  switching tasks or pausing unfinished work. Record any pending checks in
  the checkpoint message. Review the staged diff and paths before each
  commit and include only the task's changes. Never commit a Julia Manifest.toml.
- Before handoff, check `git status --short --untracked-files=all` and commit
  any remaining task changes, including new source files. Report the branch,
  commit IDs and any changes you could not commit. Preserve unrelated edits.
- Keep scripts in `scripts/` as local development fixtures, not an RTC runner or lifecycle authority. Keep RTC validation evidence distinct from GUI tests.
- Preserve public owner contracts; do not copy or reinterpret low-level PipeWireAO, scientific Algorithm, device-plugin, or RTC contracts locally.
- Keep deferred RTC capabilities deferred. The GUI-owned bridge observation and
  selected browser control boundary are documented in `docs/BRIDGE_IMPLEMENTATION.md`
  and `docs/development-contract.md#browser-rtc-controls`. The original restricted
  browser profile admits declared scalar RTC settings and DM engineering offsets.
  The browser offers the existing native GUI workflows through retained host
  adapters. Keep observation independent of host write permissions. Preserve
  separate RTC and direct engineering opt-in, exact native identity, and
  unknown-outcome handling. The existing owners retain acquisition and device
  authority.
- Do not send messages to other people or modify sibling repositories unless explicitly in task scope.

## Validation artifact retention

- Keep concise validation summaries, source revisions, commands and results.
- Treat raw logs, screenshots, build exports, copied environments and validation
  snapshots as temporary. Remove them after summarizing completed work; do not
  move old output trees into another archive or evidence directory.
- Retain bulky raw outputs only for an explicit user request or an active,
  unresolved investigation. Preserve scientific inputs, calibration assets,
  source histories and files required by running sessions.

## Validation routing

Use the validation requirements in [`docs/development-contract.md`](docs/development-contract.md#change-and-validation-discipline) for code, UI, browser, harness, and RTC changes. For docs-only changes, check changed Markdown links and whitespace; do not run runtime builds or tests. Distinguish software evidence from system, hardware, and qualification evidence.

Run native coverage locally for native changes. Add tests for uncovered
behavior when changed-line coverage falls below the target. Record the
coverage totals, then remove generated reports, raw profiles, and coverage
build output.

## Classic on rtc

Use the [Classic deployment guide](docs/classic-rtc.md) for the CPU simulator
on host `rtc`. Run `./scripts/classic/deploy` as the login user. Keep deployed
assets in XDG storage and session sockets under the systemd runtime directory.
Regenerate installation metadata with the pinned RTC installer when paths change.
Keep Julia manifests, calibration data, native binaries and generated units out of Git.
Check both user units, the CPU backend, TUI attachment and a browser WebSocket
from the workstation. Preserve the old installation until these checks pass.
The LAN bridge allows unauthenticated control on this trusted network only.
