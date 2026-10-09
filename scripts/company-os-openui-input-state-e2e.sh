#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done
WORK="$(mktemp -d /private/tmp/hsm-openui-input-pg.XXXXXX)"
mkdir -p "$WORK/sockets"
cleanup() { "$PG_BIN/pg_ctl" -D "$WORK/data" -m immediate stop >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT INT TERM
"$PG_BIN/initdb" -D "$WORK/data" --no-locale --encoding=UTF8 --auth=trust \
  -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix >/dev/null
start() {
  if ! "$PG_BIN/pg_ctl" -D "$WORK/data" -l "$WORK/postgres.log" \
    -o "-k $WORK/sockets -c listen_addresses='' -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix" -w start >/dev/null; then
    cat "$WORK/postgres.log" >&2; exit 1
  fi
}
start
PSQL=("$PG_BIN/psql" -h "$WORK/sockets" -d postgres -X -q -v ON_ERROR_STOP=1)
"${PSQL[@]}" <<'SQL'
CREATE ROLE hsm_company_runtime NOLOGIN NOSUPERUSER NOBYPASSRLS;
CREATE ROLE hsm_company_readonly NOLOGIN NOSUPERUSER NOBYPASSRLS;
CREATE TABLE companies(id UUID PRIMARY KEY);
CREATE TABLE tasks(company_id UUID,id UUID,PRIMARY KEY(company_id,id));
CREATE TABLE agent_runs_stored(company_id UUID,id UUID,PRIMARY KEY(company_id,id));
INSERT INTO companies VALUES('20000000-0000-0000-0000-000000000001'),('10000000-0000-0000-0000-000000000001');
INSERT INTO agent_runs_stored VALUES('20000000-0000-0000-0000-000000000001','20000000-0000-0000-0000-000000000003');
SQL
# Load the actual signed tenant context functions, avoiding unrelated migrations.
awk '/^CREATE TABLE company_tenant_context_guard /{emit=1} /^-- Principal authentication /{emit=0} emit' \
  "$ROOT/migrations/20260728010000__company_ledger_roles_and_terminal_receipts.sql" > "$WORK/tenant-context.sql"
"${PSQL[@]}" -f "$WORK/tenant-context.sql"
"${PSQL[@]}" -f "$ROOT/migrations/20261004050000__company_surface_runtime.sql"
"${PSQL[@]}" -f "$ROOT/migrations/20261005020000__company_surface_input_state.sql"
"${PSQL[@]}" -f "$ROOT/tests/fixtures/company_os_surface_input_state_e2e.sql"
"$PG_BIN/pg_ctl" -D "$WORK/data" -m fast -w stop >/dev/null
start
"${PSQL[@]}" <<'SQL'
SET ROLE hsm_company_runtime;
BEGIN;
SELECT company_set_tenant_context('20000000-0000-0000-0000-000000000001');
DO $$ BEGIN
  IF (SELECT input FROM company_surface_input_state WHERE actor='operator-a' AND node_key='form-details') <> '{"name":"Ada"}' THEN
    RAISE EXCEPTION 'input state did not survive database restart';
  END IF;
END $$;
COMMIT;
SQL
printf '%s\n' 'OpenUI input state: bounds, FK, actor-filtered readback, signed tenant RLS and database restart PASS'
