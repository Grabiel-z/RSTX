#!/usr/bin/env bash
# Reanudable mission runner for RSTX.
# Usage: bash scripts/finish-rstx.sh
set -u

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

LOCK="$ROOT/.agents/rstx-mission/runner.lock"
LOG="$ROOT/.agents/rstx-mission/runner.log"
STATUS="$ROOT/.agents/rstx-mission/STATUS.md"

mkdir -p "$ROOT/.agents/rstx-mission"

# --- single-instance guard ---
if [ -f "$LOCK" ]; then
  pid="$(cat "$LOCK" 2>/dev/null || true)"
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
    echo "Another runner is active (PID $pid). Exiting." >&2
    exit 1
  fi
  echo "Stale lock from PID $pid; removing." >> "$LOG"
  rm -f "$LOCK"
fi
echo $$ > "$LOCK"
trap 'rm -f "$LOCK"' EXIT

echo "=== finish-rstx run started $(date -Is) ===" >> "$LOG"

# --- helpers ---
pending_blocks() {
  grep -E '^\| A[0-9]+ ' "$ROOT/.agents/rstx-mission/MASTER_PLAN.md" \
    | grep -v 'COMPLETED' | grep -v 'NOT_STARTED.*$' >/dev/null 2>&1
  # Count blocks not COMPLETED
  grep -c 'NOT_STARTED\|IN_PROGRESS\|BLOCKED\|IMPLEMENTED\|TESTED\|REVIEWED' "$STATUS" 2>/dev/null || echo 0
}

all_completed() {
  ! grep -qE 'NOT_STARTED|IN_PROGRESS|BLOCKED|IMPLEMENTED|TESTED|REVIEWED' "$STATUS"
}

run_validation() {
  local out="$ROOT/.agents/rstx-mission/validation.log"
  {
    echo "=== cargo fmt ==="; cargo fmt --all -- --check; echo "fmt_exit=$?"
    echo "=== cargo test ==="; cargo test --workspace --no-fail-fast; echo "test_exit=$?"
    echo "=== cargo clippy ==="; cargo clippy --workspace --all-targets -- -D warnings; echo "clippy_exit=$?"
    echo "=== cargo build --release ==="; cargo build --workspace --release; echo "build_exit=$?"
  } > "$out" 2>&1
  cat "$out" >> "$LOG"
  grep -q 'test_exit=0' "$out" && grep -q 'clippy_exit=0' "$out" && grep -q 'build_exit=0' "$out" && grep -q 'fmt_exit=0' "$out"
}

# --- main loop ---
iterations=0
max_iterations=50
no_progress=0
last_status_hash=""

while [ "$iterations" -lt "$max_iterations" ]; do
  iterations=$((iterations + 1))
  echo "--- iteration $iterations ---" >> "$LOG"

  if all_completed; then
    echo "All blocks COMPLETED. Mission finished." >> "$LOG"
    exit 0
  fi

  cur_hash="$(sha256sum "$STATUS" 2>/dev/null | awk '{print $1}')"
  if [ "$cur_hash" = "$last_status_hash" ] && [ "$iterations" -gt 1 ]; then
    no_progress=$((no_progress + 1))
  else
    no_progress=0
  fi
  last_status_hash="$cur_hash"

  if [ "$no_progress" -ge 3 ]; then
    echo "No progress for 3 iterations. Stopping for human review." >> "$LOG"
    exit 2
  fi

  # Run validation; if it fails, log and stop for intervention.
  if ! run_validation; then
    echo "Validation failed. See $ROOT/.agents/rstx-mission/validation.log" >> "$LOG"
    exit 3
  fi

  # The runner does not invoke an LLM CLI (none available in this environment).
  # It keeps the state consistent and waits for the next manual /finish-rstx run.
  echo "Validation green. Pending blocks remain; invoke /finish-rstx in OpenCode to continue implementation." >> "$LOG"
  break
done

exit 0
