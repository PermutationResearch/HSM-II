#!/usr/bin/env bash
# Ratchet: raw task-state writes outside the authority module may only go down.
#
# `src/company_os/task_state.rs` owns the task-state vocabulary and the
# transition table; migration 20260901040000 closes the vocabulary at the
# database. Twenty-plus files still write `SET state='…'` on `tasks` as string
# literals. Each is migrated to `task_state::transition_tx` as it is touched;
# this script fails CI when the count goes UP, and asks you to lower the
# high-water mark when it goes down so the ratchet cannot silently slacken.
#
# What is counted: non-test Rust lines under src/ matching a task-state literal
# assignment `SET state='<task state>'` or `SET state=$n` inside a statement
# that names the `tasks` table, outside the authority module. The count is a
# proxy (other tables reuse some of these words), which is why it is a
# ratchet on the same measurement rather than a proof.
set -euo pipefail
# Every check below is an rg search. Without rg, each search "finds nothing" and
# the check passes without checking anything, so refuse to run instead.
command -v rg >/dev/null 2>&1 || { echo "$(basename "$0"): ripgrep (rg) is required and was not found" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

HIGH_WATER_MARK=47
ALLOW="src/company_os/task_state.rs"
STATES="open|in_progress|blocked|waiting_admin|close_pending|done|closed|cancelled"

count_raw_writers() {
  # Multiline: an UPDATE tasks statement (raw string) whose body assigns state.
  rg -U --no-messages -c \
    "UPDATE tasks(\s+AS\s+\w+)?[\s\S]{0,600}?SET[\s\S]{0,400}?\bstate\s*=\s*('($STATES)'|\\\$[0-9]+)" \
    src --glob '*.rs' --glob '!**/tests/**' --glob '!**/*test*.rs' --glob "!$ALLOW" \
    | awk -F: '{ total += $NF } END { print total + 0 }'
}

TOTAL="$(count_raw_writers)"
echo "raw task-state writers outside $ALLOW: $TOTAL (high-water mark $HIGH_WATER_MARK)"
if [[ "$TOTAL" -gt "$HIGH_WATER_MARK" ]]; then
  echo "FORBIDDEN: new raw task-state writer(s). Route the transition through" >&2
  echo "  company_os::task_state::transition_tx instead of SET state='…'." >&2
  rg -U -n --no-messages \
    "UPDATE tasks(\s+AS\s+\w+)?[\s\S]{0,600}?SET[\s\S]{0,400}?\bstate\s*=\s*('($STATES)'|\\\$[0-9]+)" \
    src --glob '*.rs' --glob '!**/tests/**' --glob '!**/*test*.rs' --glob "!$ALLOW" \
    | rg -o "^[^:]+:[0-9]+" | sort -u >&2 || true
  exit 1
fi
if [[ "$TOTAL" -lt "$HIGH_WATER_MARK" ]]; then
  echo "Ratchet can tighten: lower HIGH_WATER_MARK in $0 to $TOTAL." >&2
  exit 1
fi
echo "OK: task-state writers are at the ratchet ($TOTAL)"
