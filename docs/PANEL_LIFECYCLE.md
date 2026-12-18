# Panel frame order

Baseline: GUI `6e4e7f4`, 2026-10-13. Worktree
`pipewireao-gui-panel-lifecycle`, branch `codex/panel-lifecycle-20261013`.
This design was recorded before production edits for PAN-002.

## Existing order

| Phase | Work and owner |
| --- | --- |
| Input | Normalize Wayland wheel phases; schedule the regular GUI repaint. |
| Poll | Poll the native sample adapter, reduce events and reconcile existing desired observations. Project owned snapshots into views. Poll RTC events/status. |
| Reconcile | Reconcile every DM control against current RTC identity/readback and the GUI clock, including hidden controls; expire adoption deadlines. Poll artifacts and connect a verified pending session graph. |
| Workspace | Apply menu/navigation choices, then render the viewport and its active dock tabs/detached windows. Native Shape painting currently reconciles and drains its bounded edit queue. Display/Combined painting currently appends observation requests. Ordinary widgets append deliberate typed actions. |
| Viewport completion | Apply/queue presentation commands; open a selected-port view; discard prepared edits for closed/hidden controls; dispatch RTC actions; release closed observations; reduce/submit client intents. |
| Settings | Resolve the current docked Settings target, draw its controls, then reduce/submit client intents, discard hidden shape edits and dispatch RTC actions. Settings never requests observations. |
| Presentation completion | Commit queued tile presentation changes after both viewport and Settings; show connection UI. |

Sources: `main.rs::poll_adapter`, `App::ui`, `show_workspace`, `show_dock_area`;
`panel_settings.rs::show_active_panel_settings`; `workspace.rs` release/discard
functions; `tiles.rs::admits`/`finish_frame`; `control_panel.rs::emit_live_edit`.
The responsive layout renders Display before Settings. Repeated egui layout
passes are allowed; client observation reconciliation suppresses duplicates.

## Separation design

Keep the same two completion/dispatch boundaries. The workspace host records
which panel identities were actually presented, with Display/Combined/Settings
content and positions in the ordinary action vectors. This transient presentation
list is bounded by configured panels and egui passes, and is not persisted.
It reflects active tabs, maximization and detached windows; it does not activate
every configured or merely open tab. A headless host can supply the same list
without drawing widgets.

Supported hosts present each logical panel once per region: the tile registry
has one host per identity, and dock/menu operations reveal an existing identity.
Display and Settings are separate regions. Each egui layout pass constructs and
completes a new list. Resolving state after drawing relies on this invariant;
arbitrary custom hosts that mutate one identity repeatedly before completion
would need per-visit source/draft snapshots and are outside this internal seam.
Preview suppression remains an explicit host gate, in addition to view policy.

Rendering edits display state and emits deliberate widget actions. It performs
no observation requests, control reconciliation, adoption expiry or queued-vector
admission. Local shape composition and deliberate `edited`/rebase operations
remain in the editor; they do not submit a native request.

At each region's explicit host update phase, resolve its presented identities
against the current views. For Display/Combined request the same product as
before: primary DM → Demanded, other primary views → their existing image/WFS
observation set, Shape control → Offset, value panels → their own product.
Settings contributes no observation request. Source choices edited in a Combined
panel are resolved after that edit; a docked source choice made later in Settings
continues to affect the next viewport completion.

Drain queued Shape edits in presentation order using the existing admission
model, clock, session match and one-issued/one-latest limits. Insert automatic
requests/actions at their recorded boundaries among ordinary widget actions;
otherwise batching them at the end could change which RTC action wins its
single request slot. This host update is after drawing but before the existing
presentation-command application, hidden-edit discard and dispatch. A close
queued after a panel painted still cancels its prepared unsent action before
submission. A hidden/inactive editor is not a new delivery opportunity.

Reconcile controls before each region draws, rather than in its painter. The
existing unconditional per-frame reconciliation retains hidden outcomes and
deadlines. Repaint hints for queued/awaiting presented controls stay at the
existing 1/30 s interval and are requested by the host, not the painter.

The Offset/Shape consumer union and issued-offset retention remain in the
release policy. Display/Combined visits retain observations; inactive open tabs
release them unless background history is enabled (the default for new time
and X–Y charts). Unchecked charts require **Record when hidden**. Hidden pending
requests keep their required Offset observation until adoption, invalidation or
deadline.
No hidden unsent edit is dispatched, no stale identity is rebound, and no unknown
outcome is retried.

## Ownership and resource limits

The GUI thread alone owns views, presentation lists and ordinary action vectors.
The existing client/control models own desired observations and bounded pending
requests; the native adapters own subscriptions, native buffers and transport.
Panels consume owned snapshots. No native callback, FFI, buffer loan, queue
capacity, synchronization, scientific association or processing graph changes.

This is a GUI control-path refactor. Transient host vectors and shape-vector
copies may allocate on the GUI thread; no whole-GUI zero-allocation or timing claim is
made. Work is bounded by configured views/presented panels and existing model
limits. No new worker, channel, persistent queue or retry loop is introduced.

## Required regression evidence

- Painting alone emits no automatic observation or queued-offset action;
  explicit host update works without painting.
- Correct active product requests, Settings suppression, inactive release/reveal
  and chart opt-in, shared Offset consumers, and coherent WFS/group and pinned-port
  requests.
- Preserve ordinary/automatic action order; same-frame hide/close discards
  unsent edits; hidden issued readback survives to adoption/deadline.
- Preserve deliberate-only edits, one issued plus one latest, 30/s admission,
  busy-slot behavior, fresh identity checks, reconnect/rebase and unknown outcomes.
- Native/browser compilation, focused host/model/editor regressions, repository
  checks and fixture browser workflows. Software tests are not RTC latency,
  allocation or hardware qualification.
