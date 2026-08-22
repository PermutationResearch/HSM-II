#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready; do
  [[ -x "$PG_BIN/$binary" ]] || {
    echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2
    exit 2
  }
done

WORK="$(mktemp -d /private/tmp/hsm-gateway-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
PORT="${HSM_GATEWAY_TEST_PG_PORT:-$((55000 + RANDOM % 5000))}"
mkdir -p "$SOCKETS"

cleanup() {
  "$PG_BIN/pg_ctl" -D "$DATA" -m immediate stop >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

"$PG_BIN/initdb" -D "$DATA" --no-locale --encoding=UTF8 --auth=trust >/dev/null
"$PG_BIN/pg_ctl" -D "$DATA" \
  -o "-p $PORT -k $SOCKETS -c listen_addresses=127.0.0.1 -c fsync=off -c synchronous_commit=off -c full_page_writes=off" \
  -w start >/dev/null
"$PG_BIN/pg_isready" -h 127.0.0.1 -p "$PORT" -d postgres >/dev/null

export DATABASE_URL="postgres://127.0.0.1:$PORT/postgres"
export HSM_COMPANY_OS_DATABASE_URL="$DATABASE_URL"
export RUSTC_WRAPPER=""
export SCCACHE_DISABLE=1
cd "$ROOT"
bash scripts/cargo-reliable.sh test --lib \
  company_os::gateway::tests::live_postgres_gateway_round_trip_is_idempotent_and_receipted \
  -- --exact --nocapture
