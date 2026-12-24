# RSTX Mission — Checkpoint

## Last completed block
A2 (workspace trust + dirty close scaffolding) — implemented, tested, pushed as fc24e07.

## Current block
A3 — IN_PROGRESS (partial).

## Done in this round
- close_tab/close_all_tabs/open_folder now prompt on dirty tabs.
- confirm_pending_close_save (async save, then close; keeps tab if edited concurrently).
- confirm_pending_close_discard, cancel_pending_close.
- close_tab_now, close_all_tabs_now, open_folder_now helpers.
- PendingClose struct + accessor.

## Done in this round (A3.2/A3.3)
- GPUI overlay for pending_close with Save/Discard/Cancel.
- RecoverySnapshot persistence (load/save/clear) under data root.
- Periodic autosave every 60s of dirty tabs.
- Startup recovery detection + restore/discard overlay.
- clear/write/restore methods.

## Not done yet
- Conflict handling with externally modified files.
- A4..A12.

## Next exact task
A3.4 — Conflict handling: track file mtime at open; on save/restore, detect external modification and prompt instead of overwriting. Then A4 — LSP observability.
