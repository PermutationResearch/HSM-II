#!/usr/bin/env bash
# The read-only lane sees only its own company's rows in the governed analytics
# source tables, even when the query has no company predicate, and the runtime
# lane reads and writes them as before. Runs on a throwaway PostgreSQL cluster.
#
# HSM_TEST_PG_PORT + HSM_TEST_PG_DATABASE: check an already migrated cluster
# instead of starting one (used to see the check fail before the migration).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl createdb psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done
export LC_ALL=C PATH="$PG_BIN:$PATH"

export COMPANY_OS_MIGRATION_PASSWORD="migration-fixture-password"
export COMPANY_OS_RUNTIME_PASSWORD="runtime-fixture-password"
export COMPANY_OS_EXECUTOR_PASSWORD="executor-fixture-password"
export COMPANY_OS_RECONCILER_PASSWORD="reconciler-fixture-password"
export COMPANY_OS_READONLY_PASSWORD="readonly-fixture-password"
export COMPANY_OS_VCS_BROKER_PASSWORD="vcs-fixture-password"

if [[ -n "${HSM_TEST_PG_PORT:-}" ]]; then
  PORT="$HSM_TEST_PG_PORT"
  DATABASE="${HSM_TEST_PG_DATABASE:?HSM_TEST_PG_DATABASE is required with HSM_TEST_PG_PORT}"
else
  WORK="$(mktemp -d /private/tmp/hsm-source-rls-pg.XXXXXX)"
  PORT="$((59000 + RANDOM % 1500))"
  DATABASE=hsm_source_rls_test
  mkdir -p "$WORK/sockets"
  cleanup() {
    "$PG_BIN/pg_ctl" -D "$WORK/data" -m immediate stop >/dev/null 2>&1 || true
    rm -rf "$WORK"
  }
  trap cleanup EXIT INT TERM
  initdb -D "$WORK/data" --no-locale --encoding=UTF8 --auth=trust --wal-segsize=1 \
    -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix >/dev/null
  pg_ctl -D "$WORK/data" -l "$WORK/postgres.log" \
    -o "-p $PORT -k $WORK/sockets -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c wal_level=minimal -c max_wal_senders=0 -c max_wal_size=16MB" \
    -w start >/dev/null
  createdb -h 127.0.0.1 -p "$PORT" "$DATABASE"
  export COMPANY_OS_SUPERUSER_URL="postgres://127.0.0.1:$PORT/$DATABASE"
  bash "$ROOT/infrastructure/docker/postgres-init/10-company-os-roles.sh" >/dev/null
  psql "$COMPANY_OS_SUPERUSER_URL" -v ON_ERROR_STOP=1 -X -q -c "CREATE EXTENSION IF NOT EXISTS pgcrypto"
  MIGRATION_URL="postgres://company_migration_login:${COMPANY_OS_MIGRATION_PASSWORD}@127.0.0.1:$PORT/$DATABASE"
  for migration in "$ROOT"/migrations/*.sql; do
    psql "$MIGRATION_URL" -v ON_ERROR_STOP=1 -X -q -1 \
      -c "SET ROLE hsm_company_migration_owner" -f "$migration" >/dev/null 2>"$WORK/migration.err" \
      || { echo "migration failed: $migration" >&2; tail -5 "$WORK/migration.err" >&2; exit 3; }
  done
fi

SUPERUSER_URL="postgres://127.0.0.1:$PORT/$DATABASE"
READONLY_URL="postgres://company_readonly_login:${COMPANY_OS_READONLY_PASSWORD}@127.0.0.1:$PORT/$DATABASE"
RUNTIME_URL="postgres://company_runtime_login:${COMPANY_OS_RUNTIME_PASSWORD}@127.0.0.1:$PORT/$DATABASE"
MINE=51000000-0000-0000-0000-000000000001
THEIRS=51000000-0000-0000-0000-000000000002

# Two companies, each with one source, one order and one customer record. Rolled
# back by nothing: the cluster is thrown away, and a reused one gets fresh ids.
psql "$SUPERUSER_URL" -v ON_ERROR_STOP=1 -X -q <<SQL
DELETE FROM company_orders WHERE company_id IN ('$MINE','$THEIRS');
DELETE FROM company_customer_source_records WHERE company_id IN ('$MINE','$THEIRS');
DELETE FROM company_business_sources WHERE company_id IN ('$MINE','$THEIRS');
DELETE FROM company_customers WHERE company_id IN ('$MINE','$THEIRS');
DELETE FROM companies WHERE id IN ('$MINE','$THEIRS');
INSERT INTO companies(id,slug,display_name)
VALUES('$MINE','source-rls-mine','Mine'),('$THEIRS','source-rls-theirs','Theirs');
INSERT INTO company_business_sources(id,company_id,source_kind,name)
VALUES('52000000-0000-0000-0000-000000000001','$MINE','manual','mine'),
      ('52000000-0000-0000-0000-000000000002','$THEIRS','manual','theirs');
INSERT INTO company_orders(company_id,source_id,external_id,status,total_amount)
VALUES('$MINE','52000000-0000-0000-0000-000000000001','mine-1','paid',10),
      ('$THEIRS','52000000-0000-0000-0000-000000000002','theirs-1','paid',5000);
INSERT INTO company_customers(id,company_id,name)
VALUES('53000000-0000-0000-0000-000000000001','$MINE','Mine customer'),
      ('53000000-0000-0000-0000-000000000002','$THEIRS','Theirs customer');
INSERT INTO company_customer_source_records(company_id,customer_id,source_id,external_id,segment)
VALUES('$MINE','53000000-0000-0000-0000-000000000001','52000000-0000-0000-0000-000000000001','mine-c','retail'),
      ('$THEIRS','53000000-0000-0000-0000-000000000002','52000000-0000-0000-0000-000000000002','theirs-c','vip');
SQL

# What each lane sees with NO company predicate in the query: "sources orders customers".
counts() { # url role context-sql
  psql "$1" -v ON_ERROR_STOP=1 -X -q -At -F ' ' <<SQL | tail -1
BEGIN;
SET LOCAL ROLE $2;
$3
SELECT (SELECT count(*) FROM company_business_sources WHERE id::text LIKE '52000000-%'),
       (SELECT count(*) FROM company_orders WHERE source_id::text LIKE '52000000-%'),
       (SELECT count(*) FROM company_customer_source_records WHERE source_id::text LIKE '52000000-%');
ROLLBACK;
SQL
}

failed=0
expect() { # label expected actual
  if [[ "$2" == "$3" ]]; then echo "ok    $1: $3"; else echo "FAIL  $1: expected '$2', got '$3'"; failed=1; fi
}

expect "read-only lane, my company's context, sees only my rows" "1 1 1" \
  "$(counts "$READONLY_URL" hsm_company_readonly "SELECT company_set_tenant_context('$MINE');" )"
expect "read-only lane, the other company's context, sees only theirs" "1 1 1" \
  "$(counts "$READONLY_URL" hsm_company_readonly "SELECT company_set_tenant_context('$THEIRS');" )"
expect "read-only lane with no context sees nothing" "0 0 0" \
  "$(counts "$READONLY_URL" hsm_company_readonly "" )"
expect "read-only lane cannot forge a context by setting the variable itself" "0 0 0" \
  "$(counts "$READONLY_URL" hsm_company_readonly "SELECT set_config('app.current_company_id','$THEIRS',true);" )"

# The row the read-only lane does see is its own, not just any one row.
mine_total="$(psql "$READONLY_URL" -v ON_ERROR_STOP=1 -X -q -At <<SQL | tail -1
BEGIN;
SET LOCAL ROLE hsm_company_readonly;
SELECT company_set_tenant_context('$MINE');
SELECT string_agg(total_amount::text, ',') FROM company_orders WHERE source_id::text LIKE '52000000-%';
ROLLBACK;
SQL
)"
expect "read-only lane reads its own order amount, never the other company's 5000" "10" "$mine_total"

# The runtime lane is unchanged: its handlers filter by company themselves and
# do not all set a tenant context, so it still reads both companies and writes.
runtime_seen="$(psql "$RUNTIME_URL" -v ON_ERROR_STOP=1 -X -q -At -F ' ' <<SQL | tail -1
BEGIN;
SET LOCAL ROLE hsm_company_runtime;
INSERT INTO company_orders(company_id,source_id,external_id,status,total_amount)
VALUES('$MINE','52000000-0000-0000-0000-000000000001','mine-2','paid',20);
UPDATE company_orders SET status='refunded' WHERE external_id='mine-2';
SELECT (SELECT count(*) FROM company_business_sources WHERE id::text LIKE '52000000-%'),
       (SELECT count(*) FROM company_orders WHERE source_id::text LIKE '52000000-%');
ROLLBACK;
SQL
)"
expect "runtime lane still inserts, updates and reads across companies" "2 3" "$runtime_seen"

if [[ "$failed" == 0 ]]; then echo "analytics source tenant isolation: passed"; else echo "analytics source tenant isolation: FAILED"; exit 1; fi
