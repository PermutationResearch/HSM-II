#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready createdb psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done

WORK="$(mktemp -d /private/tmp/hsm-gateway-schema-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
LOG="$WORK/postgres.log"
PORT="${HSM_GATEWAY_TEST_PG_PORT:-$((55000 + RANDOM % 5000))}"
mkdir -p "$SOCKETS"
cleanup() {
  "$PG_BIN/pg_ctl" -D "$DATA" -m immediate stop >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

"$PG_BIN/initdb" -D "$DATA" --no-locale --encoding=UTF8 --auth=trust \
  -c shared_memory_type=mmap \
  -c dynamic_shared_memory_type=posix >/dev/null
if ! "$PG_BIN/pg_ctl" -D "$DATA" -l "$LOG" \
  -o "-p $PORT -k $SOCKETS -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix -c fsync=off -c synchronous_commit=off -c full_page_writes=off" \
  -w start >/dev/null; then
  cat "$LOG" >&2
  exit 1
fi
"$PG_BIN/pg_isready" -h 127.0.0.1 -p "$PORT" -d postgres >/dev/null
"$PG_BIN/createdb" -h 127.0.0.1 -p "$PORT" hsm_gateway_e2e

export PATH="$PG_BIN:$PATH"
export COMPANY_OS_SUPERUSER_URL="postgres://127.0.0.1:$PORT/hsm_gateway_e2e"
export COMPANY_OS_MIGRATION_PASSWORD="migration-fixture-password"
export COMPANY_OS_RUNTIME_PASSWORD="runtime-fixture-password"
export COMPANY_OS_EXECUTOR_PASSWORD="executor-fixture-password"
export COMPANY_OS_RECONCILER_PASSWORD="reconciler-fixture-password"
export COMPANY_OS_READONLY_PASSWORD="readonly-fixture-password"
export COMPANY_OS_VCS_BROKER_PASSWORD="vcs-fixture-password"
bash "$ROOT/infrastructure/docker/postgres-init/10-company-os-roles.sh" >/dev/null

# The migration lane owns the Company OS database in production. Keep the
# disposable schema proof aligned with that contract so migrations that install
# trusted extensions can run through the same role-separated path.
"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -X -q -v ON_ERROR_STOP=1 \
  -c "ALTER DATABASE hsm_gateway_e2e OWNER TO hsm_company_migration_owner"
"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -X -q -v ON_ERROR_STOP=1 <<'SQL'
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;
SQL

MIGRATION_URL="postgres://company_migration_login:${COMPANY_OS_MIGRATION_PASSWORD}@127.0.0.1:$PORT/hsm_gateway_e2e"
for migration in "$ROOT"/migrations/*.sql; do
  "$PG_BIN/psql" "$MIGRATION_URL" -v ON_ERROR_STOP=1 -X -q \
    -c "SET ROLE hsm_company_migration_owner" -f "$migration" >/dev/null
done

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -X -q \
  -f "$ROOT/tests/fixtures/company_os_gateway_live_e2e.sql"

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -X -q \
  -f "$ROOT/tests/fixtures/company_os_browser_artifact_e2e.sql"

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -X -q \
  -f "$ROOT/tests/fixtures/company_os_surface_runtime_live_e2e.sql"

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -X -q -v ON_ERROR_STOP=1 \
  -f "$ROOT/tests/fixtures/company_os_mcp_refresh_purpose_e2e.sql"
