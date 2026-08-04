#!/usr/bin/env bash
# Fail CI when anything re-indexes the agent_runs lease-heartbeat columns
# (beads hsm-agent-runs-lease-hot-eligibility-56o and
# hsm-native-worker-reconciler-unordered-scan-75l).
#
# NATIVE_WORKER_LEASE_HEARTBEAT_SQL writes worker_lease_expires_at and
# worker_lease_heartbeat_at on every renewal. PostgreSQL disqualifies an UPDATE
# from the heap-only-tuple path when it changes any indexed column — including
# a column appearing ONLY in a partial-index predicate (measured 0% vs 73.5%
# HOT and 7.5x index bytes by 56o; re-measured 99.8-100% HOT across fillfactor
# 100/85/70/50 by hsm-y811 with the columns unindexed). Migration
# 20260801040000 established the invariant and fails closed at ITS OWN run
# time, but a later migration or programmatic CREATE INDEX sails past that
# guard. This ratchet closes that gap at review time.
#
# The known-slow reconciler scan (http_api.rs stale-lease pass) must NOT be
# "fixed" with an index on these columns. If it ever needs ordered index
# support, the recorded design is a narrow lease side table keyed by run —
# see hsm-native-worker-reconciler-unordered-scan-75l.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

BASELINE="20260801040000"
COLUMNS='worker_lease_expires_at|worker_lease_heartbeat_at'
VIOLATIONS=0

for migration in migrations/*.sql; do
  stamp="$(basename "$migration" | cut -d_ -f1)"
  # Historical files up to and including the fixup are immutable and already
  # reconciled by the fixup's own DROP/recreate + fail-closed guard.
  [[ "$stamp" > "$BASELINE" ]] || continue
  flat="$(tr '\n' ' ' < "$migration")"
  if printf '%s' "$flat" | grep -qiE "CREATE[[:space:]]+(UNIQUE[[:space:]]+)?INDEX[^;]*($COLUMNS)"; then
    VIOLATIONS=$((VIOLATIONS + 1))
    echo "lease-hot violation: $migration indexes a heartbeat-hot lease column"
  fi
done

while IFS= read -r file; do
  flat="$(tr '\n' ' ' < "$file")"
  if printf '%s' "$flat" | grep -qiE "CREATE[[:space:]]+(UNIQUE[[:space:]]+)?INDEX[^;\"]*($COLUMNS)"; then
    VIOLATIONS=$((VIOLATIONS + 1))
    echo "lease-hot violation: $file creates an index over a heartbeat-hot lease column"
  fi
done < <(grep -rlE 'CREATE[[:space:]]+(UNIQUE[[:space:]]+)?INDEX' --include='*.rs' src/ crates/ 2>/dev/null || true)

if [[ "$VIOLATIONS" -gt 0 ]]; then
  echo "Indexing worker_lease_expires_at/worker_lease_heartbeat_at (key OR partial" >&2
  echo "predicate) makes every lease heartbeat non-HOT across all ten agent_runs" >&2
  echo "indexes. The recorded remedy for ordered expiry scans is a narrow lease" >&2
  echo "side table — see hsm-native-worker-reconciler-unordered-scan-75l." >&2
  exit 1
fi
echo "OK: lease heartbeat columns stay unindexed (HOT eligibility preserved)"
