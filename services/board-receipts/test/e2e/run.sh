#!/usr/bin/env bash
# The emitter against a real Board, on a throwaway Postgres: three approval stories played
# through Board's own CLI, then the repo's receipt verifier on what the watcher wrote.
#
#   npm ci --ignore-scripts && bash test/e2e/run.sh [out-dir]
#
# out-dir keeps the two exported chains. BOARD_E2E_TMP picks where the throwaway cluster
# goes; keep it short, since Postgres puts a Unix socket there.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PACKAGE="$(cd "$HERE/../.." && pwd)"
ROOT="$(cd "$PACKAGE/../.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
VB="$PACKAGE/node_modules/.bin/vb"
for binary in "$PG_BIN/initdb" "$PG_BIN/pg_ctl" "$PG_BIN/createdb" "$PG_BIN/psql" "$VB"; do
  [[ -x "$binary" ]] || { echo "missing: $binary" >&2; exit 2; }
done

WORK="$(mktemp -d "${BOARD_E2E_TMP:-/private/tmp}/board-e2e.XXXXXX")"
OUT="${1:-$WORK/out}"
TENANT="e2e"
PG_PORT="$((59000 + RANDOM % 700))"
PORT="$((59700 + RANDOM % 700))"
SERVER_PID=""
cleanup() {
  [[ -n "$SERVER_PID" ]] && kill "$SERVER_PID" 2>/dev/null || true
  "$PG_BIN/pg_ctl" -D "$WORK/data" -m immediate stop >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

# --- a throwaway Postgres ---------------------------------------------------------------
mkdir -p "$WORK/sockets" "$OUT"
LC_ALL=C "$PG_BIN/initdb" -D "$WORK/data" --no-locale --encoding=UTF8 --auth=trust >/dev/null
LC_ALL=C "$PG_BIN/pg_ctl" -D "$WORK/data" -l "$WORK/postgres.log" \
  -o "-p $PG_PORT -k $WORK/sockets -c listen_addresses=127.0.0.1 -c fsync=off" -w start >/dev/null
"$PG_BIN/createdb" -h 127.0.0.1 -p "$PG_PORT" board_e2e
export DATABASE_URL="postgres://127.0.0.1:$PG_PORT/board_e2e"
sql() { "$PG_BIN/psql" "$DATABASE_URL" -X -At -v ON_ERROR_STOP=1 -c "$1"; }

# --- the board --------------------------------------------------------------------------
OWNER_TOKEN="$(openssl rand -hex 24)"
AGENT_TOKEN="$(openssl rand -hex 24)"
export BOARD_URL="http://127.0.0.1:$PORT/api/board"
PORT="$PORT" TENANT="$TENANT" OWNER_TOKEN="$OWNER_TOKEN" AGENT_TOKEN="$AGENT_TOKEN" node "$HERE/server.mjs" >"$WORK/server.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 1 100); do
  curl -s -o /dev/null "$BOARD_URL/me" && break
  kill -0 "$SERVER_PID" 2>/dev/null || { cat "$WORK/server.log" >&2; exit 1; }
  sleep 0.2
done

# Each caller gets a home of its own, so no `vercel login` on this machine is ever read.
owner() { HOME="$WORK/owner" XDG_CONFIG_HOME="$WORK/owner/.config" BOARD_TOKEN="$OWNER_TOKEN" "$VB" "$@"; }
agent() { HOME="$WORK/agent" XDG_CONFIG_HOME="$WORK/agent/.config" BOARD_TOKEN="$AGENT_TOKEN" "$VB" "$@"; }
step() { printf '\n== %s\n' "$1"; }
fail() { echo "FAIL: $1" >&2; cat "$WORK/server.log" >&2; exit 1; }

export_chain() { # count, file
  for _ in $(seq 1 100); do
    [[ "$(sql "select count(*) from receipt_chain where tenant = '$TENANT'")" -ge "$1" ]] && break
    sleep 0.2
  done
  sql "select body from receipt_chain where tenant = '$TENANT' order by seq" >"$2"
  [[ "$(wc -l <"$2")" -eq "$1" ]] || fail "expected $1 receipts in $2"
}

REQUEST='{"to":"client@example.com","subject":"Relance facture 1042","body":"Bonjour, la facture 1042 est due depuis 30 jours."}'

step "1. approved, then run as approved"
T1="$(owner tasks create ops "Relancer la facture 1042" --label action=email.send --label external=true)"
agent tasks claim "$T1"
agent tasks block "$T1" "$REQUEST" --kind awaiting_approval
if agent tasks unblock "$T1" >"$WORK/self-approve.txt" 2>&1; then
  fail "the agent lifted its own hold"
fi
echo "agent tried to lift its own hold -> refused: $(head -1 "$WORK/self-approve.txt")"
owner tasks unblock "$T1"
# The agent relabels the task: it stays the external action its owner made it.
agent label "$T1" --unset external
agent tasks claim "$T1"
agent tasks complete "$T1" "$REQUEST"

step "2. refused by the owner"
T2="$(owner tasks create ops "Envoyer un avis de retard au locataire du 204" --label action=email.send --label external=true)"
agent tasks claim "$T2"
agent tasks block "$T2" '{"to":"locataire204@example.com","subject":"Avis de retard"}' --kind awaiting_approval
owner tasks cancel "$T2" "pas cette semaine"

step "verify: stories 1 and 2 (expected: ok)"
export_chain 2 "$OUT/approved-and-refused.jsonl"
node "$ROOT/scripts/receipt-verify.mjs" "$OUT/approved-and-refused.jsonl"
[[ "$(sql "select body->>'external' from receipt_chain where tenant = '$TENANT' and seq = 1")" == "true" ]] \
  || fail "removing the external label took the task out of the approval rule"

step "3. approved, then the agent runs something else"
T3="$(owner tasks create ops "Relancer la facture 1042" --label action=email.send --label external=true)"
agent tasks claim "$T3"
agent tasks block "$T3" "$REQUEST" --kind awaiting_approval
owner tasks unblock "$T3"
agent tasks claim "$T3"
agent tasks complete "$T3" "${REQUEST/client@example.com/someone-else@example.com}"

step "verify: with story 3 (expected: one problem, approval_request_mismatch on line 3)"
export_chain 3 "$OUT/with-unapproved-run.jsonl"
if node "$ROOT/scripts/receipt-verify.mjs" "$OUT/with-unapproved-run.jsonl" >"$WORK/verdict.txt"; then
  cat "$WORK/verdict.txt"
  fail "the verifier accepted a request nobody approved"
fi
cat "$WORK/verdict.txt"
grep -q '^FAIL line 3 .*approval_request_mismatch' "$WORK/verdict.txt" || fail "rejected for another reason"
grep -q ' 1 problems$' "$WORK/verdict.txt" || fail "more than the one expected problem"

printf '\ne2e passed.\n'
