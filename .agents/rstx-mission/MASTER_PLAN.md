# RSTX Mission — Master Plan

Repository: https://github.com/RSTX-Project/RSTX
Branch: main
Base commit: 03f6733
Last pushed commit: fc24e07

## Mission
Finish RSTX: a native, lightweight, Rust-only IDE. All pending blocks of the R3 mission must be implemented, tested, independently reviewed, and validated.

## Already completed (DO NOT redo unless regression)
- Editor panics (multibyte, minimap), CRLF preservation, doc comments, span merge, cache invalidation.
- Cargo metadata/discovery `--locked`.
- DAP timeouts.
- Terminal lifecycle, resize out of render, fencing by generation.
- LSP lifecycle: timeouts, orderly shutdown, kill fallback, restart without overlap, backoff.
- Single Tokio runtime, bounded channels/notifications, LSP message size limits.
- Download integrity SHA-256 with digest, explicit consent, no auto-download at startup.
- Unified data roots, non-destructive migration, 0700/0600 permissions.
- Installer hardening: TOCTOU-free download/extract, cross-process lock, recovery, wiring tests.
- Workspace trust (persistent) + destructive applyEdit blocking + status bar indicator + tests.
- Dirty-tab close confirmation (save/discard/cancel), workspace-switch aware.

## Pending blocks (in execution order)

| ID | Block | Agent | Depends on | Status |
|---|---|---|---|---|
| A3 | Document lifecycle: autosave snapshots + crash recovery + conflict handling | rstx-security, rstx-orchestrator | A2 | NOT_STARTED |
| A4 | LSP observability: stderr capture, circular log buffer, states, diagnostic panel | rstx-lsp | — | NOT_STARTED |
| A5 | LSP progress ($/progress, workDoneProgress/create) + dynamic capabilities (register/unregister) | rstx-lsp | A4 | NOT_STARTED |
| A6 | Toolchain Manager (rustup): detect/install/switch components/targets, project toolchain | rstx-toolchain, rstx-gpui | — | NOT_STARTED |
| A7 | RA Version Manager: detect/select/install/cache/rollback, origin identification | rstx-toolchain | A6 | NOT_STARTED |
| A8a | RA Settings: global + per-project + effective, checkOnSave, inlay, cargo features/targetDir, proc macros, diagnostics, imports | rstx-lsp, rstx-gpui | A7 | NOT_STARTED |
| A8b | Offline mode + compatibility (stable/nightly, components) | rstx-toolchain | A7 | NOT_STARTED |
| A9 | File watcher: create/modify/delete/rename, explorer sync, LSP didChangeWatchedFiles, dedup, ignore target/.gitignore | rstx-editor, rstx-lsp | A4 | NOT_STARTED |
| A10 | Editor intelligence: code actions categorized, diagnostics, inlay hints out of render, concurrent LSP requests with IDs, cancellation, macro expansion | rstx-editor, rstx-lsp | A5, A9 | NOT_STARTED |
| A11 | GPUI performance: theme cached, hardcoded colors fixed, render without mutations, explorer virtualization if justified | rstx-gpui | A10 | NOT_STARTED |
| A12 | Independent final audit + hardening | rstx-reviewer, rstx-qa | all | NOT_STARTED |

## Acceptance criteria (global)
- All blocks implemented with real behavior (no decorative UI).
- cargo fmt --check, cargo test --workspace, cargo clippy -D warnings, cargo build --release all green.
- No P0/P1 from independent review.
- No new untracked regressions.

## Execution rule
Do not stop between blocks. Update STATUS.md and CHECKPOINT.md after each block. If a block cannot be fully completed, document the exact technical cause, mark BLOCKED, and continue with the next eligible block. Never declare COMPLETED without implementation + tests + review.
