#!/usr/bin/env bash
# hang-triage.sh — one-command evidence capture for a hung/wedged process.
#
# Covers both hang classes seen in this repo in a single timestamped artifact:
#   1. Process-side: `sample` stack snapshot (lldb backtrace as fallback).
#   2. Database-side: pg_stat_activity wait events, transaction age, and
#      blocking-lock pairs against the shared Company OS database.
#
# Usage: scripts/hang-triage.sh <PID>
#        scripts/hang-triage.sh --db-only
#
# The artifact path is printed on completion; attach it to a bead as evidence.
set -euo pipefail

SAMPLE_SECONDS="${HSM_TRIAGE_SAMPLE_SECONDS:-5}"
# Absolute path on purpose: a Python-3.9 pip shim named `sample` shadows the
# real macOS tool on this machine when resolved through PATH.
SAMPLE_BIN="${HSM_TRIAGE_SAMPLE_BIN:-/usr/bin/sample}"
OUT_DIR="${HSM_TRIAGE_OUT_DIR:-claudedocs/hang-triage}"
DB_URL="${HSM_TRIAGE_DATABASE_URL:-postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os}"
PSQL_FALLBACK_DIR="/opt/homebrew/Cellar/postgresql@16/16.14/bin"

usage() {
  echo "usage: $0 <PID> | --db-only" >&2
  exit 2
}

[ $# -eq 1 ] || usage
PID=""
if [ "$1" != "--db-only" ]; then
  case "$1" in
    ''|*[!0-9]*) usage ;;
    *) PID="$1" ;;
  esac
fi

STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$OUT_DIR"
if [ -n "$PID" ]; then
  OUT="$OUT_DIR/hang-triage-${STAMP}-pid${PID}.txt"
else
  OUT="$OUT_DIR/hang-triage-${STAMP}-db-only.txt"
fi

section() {
  {
    echo
    echo "===================================================================="
    echo "== $1"
    echo "===================================================================="
  } >>"$OUT"
}

{
  echo "hang-triage capture"
  echo "utc: $STAMP"
  echo "host: $(hostname)"
  echo "target pid: ${PID:-<none, --db-only>}"
} >"$OUT"

if [ -n "$PID" ]; then
  if ! kill -0 "$PID" 2>/dev/null; then
    echo "error: pid $PID not found or not signalable" | tee -a "$OUT" >&2
    exit 1
  fi

  section "process snapshot (ps)"
  ps -o pid,ppid,state,%cpu,%mem,etime,lstart,wchan,command -p "$PID" >>"$OUT" 2>&1 || true

  section "thread stacks: sample $PID $SAMPLE_SECONDS"
  if "$SAMPLE_BIN" "$PID" "$SAMPLE_SECONDS" -file /dev/stdout >>"$OUT" 2>&1; then
    SAMPLE_OK=1
  else
    SAMPLE_OK=0
    echo "(sample failed — falling back to lldb)" >>"$OUT"
  fi

  if [ "$SAMPLE_OK" -eq 0 ]; then
    section "thread stacks: lldb thread backtrace all (fallback)"
    # lldb briefly stops the target; detach immediately after the dump.
    lldb -b -p "$PID" \
      -o "thread backtrace all" \
      -o "detach" -o "quit" >>"$OUT" 2>&1 \
      || echo "(lldb attach failed — check permissions / SIP)" >>"$OUT"
  fi
fi

PSQL="$(command -v psql || true)"
if [ -z "$PSQL" ] && [ -x "$PSQL_FALLBACK_DIR/psql" ]; then
  PSQL="$PSQL_FALLBACK_DIR/psql"
fi

section "database: pg_stat_activity (non-idle + idle-in-transaction)"
if [ -z "$PSQL" ]; then
  echo "(psql not found — skipping database capture)" >>"$OUT"
else
  "$PSQL" "$DB_URL" -X -P pager=off >>"$OUT" 2>&1 <<'SQL' \
    || echo "(pg_stat_activity query failed — is Postgres up?)" >>"$OUT"
SELECT pid,
       usename,
       state,
       wait_event_type,
       wait_event,
       now() - xact_start   AS xact_age,
       now() - query_start  AS query_age,
       now() - state_change AS state_age,
       left(query, 120)     AS query
FROM pg_stat_activity
WHERE state IS DISTINCT FROM 'idle'
ORDER BY xact_start NULLS LAST;
SQL

  section "database: blocking-lock pairs"
  "$PSQL" "$DB_URL" -X -P pager=off >>"$OUT" 2>&1 <<'SQL' \
    || echo "(blocking-lock query failed)" >>"$OUT"
SELECT blocked.pid                     AS blocked_pid,
       left(blocked.query, 80)         AS blocked_query,
       blocked.wait_event_type,
       blocked.wait_event,
       blocking.pid                    AS blocking_pid,
       blocking.state                  AS blocking_state,
       now() - blocking.xact_start     AS blocking_xact_age,
       left(blocking.query, 80)        AS blocking_query
FROM pg_stat_activity blocked
JOIN LATERAL unnest(pg_blocking_pids(blocked.pid)) AS b(pid) ON true
JOIN pg_stat_activity blocking ON blocking.pid = b.pid
ORDER BY blocking_xact_age DESC NULLS LAST;
SQL
fi

echo "wrote $OUT"
