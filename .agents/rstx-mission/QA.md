# RSTX Mission — QA

## Last validation (this round)
- cargo fmt --all -- --check: 0
- cargo test --workspace --no-fail-fast: 232 passed, 0 failed, exit 0
- cargo clippy --workspace --all-targets -- -D warnings: 0
- cargo build --workspace --release: 0

## Block-level evidence
- A1: 18 tests in ide-toolchain (digest, lock, wiring).
- A2: destructive applyEdit blocked on untrusted workspaces (ide-lsp test); trust persisted per canonical path (ide-app test).
- A3 (partial): close gating + confirm save/discard/cancel; GPUI pending-close overlay; autosave snapshots every 60s; crash recovery detection + restore/discard overlay; conflict handling still pending.

## Manual verification procedures
- Dirty close: edit a file, close tab -> pending_close set (no UI yet).
- Workspace trust: toggle from status bar; destructive applyEdit blocked when untrusted.
