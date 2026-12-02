# Wayland decoration workaround

`smithay-client-toolkit/` is the published **0.19.2** crate, licensed under MIT;
its original license and attribution are retained in `LICENSE.txt`. The only
upstream source modification is `src/shell/xdg/fallback_frame.rs`.
The [isolated upstream diff](fallback-frame.patch) makes that change reviewable
without comparing the entire vendored crate.

The fallback frame creates a fully sized shared-memory pool before attaching
its five decoration buffers, rather than growing a pool whose buffers may
already be displayed. Buffer release and native window input remain unchanged.
Size calculations include slot alignment and checked protocol integer bounds;
failed sizing or pool creation preserves dirty and synchronization state for
retry. This changes decoration allocation, not scientific image buffers.

## Why this is local

Both docked and tiled previews lost their Wayland connection when expanded
from a small initial window through Waypipe 0.11.0 to WSLg. Both traces showed
decoration-pool growth before the disconnect. An earlier privately retained
Weston crash demonstrates a stale Pixman buffer address after a mapping change;
that exact mechanism has not been proven for the current failure.

## Maintenance and cost

This is a version-specific workaround. It adds pool/FD/mapping churn during
decoration redraws and reduces backing reuse through forwarding. It does not
claim to fix every Wayland disconnect or every compositor defect. Keep it
until an upstream toolkit or compositor correction passes the same small
startup-window resize check on the affected forwarding path.

On dependency upgrades, inspect the pool allocator's alignment, buffer release
lifetimes and fallback frame before adapting or removing this patch. Remove
the Cargo override and this directory together when the workaround is no
longer needed. No Waypipe or Weston source is copied here.

Original fallback source SHA-256:
`3ed0b4fd3fde29519d5716cba7f1a68d2fb3eb912d26db919cfc117b56380461`.

Patched fallback source SHA-256:
`4436e379f7990739e007046ce56b8edfc4385d690c7e640fd14175d998469c0d`.
