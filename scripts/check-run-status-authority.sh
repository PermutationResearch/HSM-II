#!/usr/bin/env bash
# Fail CI if anything outside run_status.rs restates run-status terminality.
#
# `RunStatus::is_finished` is the single authority for "does this status stamp
# finished_at". Before bead hsm-run-lifecycle-terminality-authority-u2q.1 the
# rule had four independent spellings that agreed only by accident of their
# callers; two of them called a `deferred` (parked, live) run finished, which is
# the exact write the authority exists to forbid.
#
# Two shapes are forbidden outside the authority module:
#
#   1. SQL that decides finished_at from a status literal, e.g.
#      `CASE WHEN $5='settlement_pending' THEN NULL ELSE now() END`.
#      Bind a boolean from `RunStatus::is_finished` instead.
#
#   2. Rust that compares a status against 'settlement_pending' to mean
#      "finished", e.g. `status != "settlement_pending"`.
#      Call `RunStatus::is_finished` instead.
set -euo pipefail
# Every check below is an rg search. Without rg, each search "finds nothing" and
# the check passes without checking anything, so refuse to run instead.
command -v rg >/dev/null 2>&1 || { echo "$(basename "$0"): ripgrep (rg) is required and was not found" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ALLOW="src/company_os/run_status.rs"
VIOLATIONS=0

while IFS= read -r -d '' f; do
  rel="${f#"$ROOT"/}"
  if [[ "$rel" == "$ALLOW" ]]; then
    continue
  fi

  # Shape 1: SQL deriving finished_at from a status literal.
  if rg -qU "finished_at[^\n]*CASE WHEN[^\n]*'(settlement_pending|waiting|deferred|success|error|cancelled)'" "$f"; then
    echo "FORBIDDEN SQL terminality rule: $rel"
    echo "  finished_at must be decided by RunStatus::is_finished and bound as a boolean."
    VIOLATIONS=$((VIOLATIONS + 1))
  fi

  # Shape 2: Rust using != settlement_pending as a stand-in for "finished".
  if rg -q '(!=|==)\s*"settlement_pending"' "$f"; then
    # An equality test that names the state itself is fine (e.g. choosing an
    # event type); what is forbidden is binding it to a finished/terminal name.
    if rg -q '(finished|terminal)[a-z_]*\s*=\s*[^;]*(!=|==)\s*"settlement_pending"' "$f"; then
      echo "FORBIDDEN Rust terminality rule: $rel"
      echo "  'status != settlement_pending' is not the authority; call RunStatus::is_finished."
      VIOLATIONS=$((VIOLATIONS + 1))
    fi
  fi
done < <(find "$ROOT/src" -name '*.rs' -print0)

if [[ "$VIOLATIONS" -gt 0 ]]; then
  exit 1
fi
echo "OK: run-status terminality is decided only by RunStatus::is_finished"
