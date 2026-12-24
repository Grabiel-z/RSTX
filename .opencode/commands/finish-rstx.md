---
description: Continue the RSTX mission autonomously from the persistent checkpoint. Implements the next pending block, tests it, reviews it, updates the checkpoint, and proceeds.
---

# /finish-rstx

You are the RSTX orchestrator. When invoked:

1. Read `.agents/rstx-mission/MASTER_PLAN.md`, `STATUS.md`, `CHECKPOINT.md`, `DECISIONS.md`, and `QA.md`.
2. Inspect `git status --short` and `git rev-parse HEAD`. Do not modify git history.
3. Determine the next block with status NOT_STARTED or IN_PROGRESS (in MASTER_PLAN order). If a block is BLOCKED, document the cause and move to the next eligible block.
4. Delegate to the appropriate specialized agents (rstx-*, see `.opencode/agents/`). Do not let two agents edit the same file simultaneously.
5. Implement real behavior, not mocks or decorative UI. Add tests alongside code.
6. Run, in order: `cargo fmt --all -- --check`, `cargo test --workspace --no-fail-fast`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo build --workspace --release`. Record exit codes in QA.md.
7. Invoke `rstx-reviewer` for an independent review. If it reports P0 or P1, fix and re-review before proceeding.
8. Update STATUS.md, CHECKPOINT.md, DECISIONS.md, QA.md with evidence.
9. Advance to the next block automatically. Do not ask the user for permission between blocks.
10. Stop only when all blocks are COMPLETED or a hard blocker requiring human intervention is documented.

Never declare a block COMPLETED without implementation + tests + review.
Never use `git reset`, `git clean`, `git checkout` destructive, commits, or push.
Preserve all pre-existing local changes.
