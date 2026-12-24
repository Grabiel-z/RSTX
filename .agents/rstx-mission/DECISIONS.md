# RSTX Mission — Decisions

1. No auto-download at startup; installation requires explicit user action (Tools: Retry Downloads).
2. All downloaded binaries require a published SHA-256 digest; no digest = no install.
3. Data roots unified under ProjectDirs (org/RustlangIDE/RustlangIDE); migration is copy-if-missing, never destructive.
4. Workspace trust persisted in trusted-workspaces.json under the unified data dir; destructive applyEdit (create/rename/delete) blocked on untrusted workspaces.
5. Pending close (save/discard/cancel) is tracked in EditorState.pending_close; UI wiring is the next step.
6. Single Tokio runtime for the whole process; no per-operation runtimes.
7. LSP request timeout is a single deadline covering write + reads; poison the client on a mid-write timeout.
8. Terminal geometry uses 8 px/col and 16 px/row with explicit line_height.
9. No new crates unless justified; keep ide-app as the single composition root.
10. No commits/push unless explicitly authorized by the user.
