#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready createdb psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done

WORK="$(mktemp -d /private/tmp/hsm-papercuts-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
LOG="$WORK/postgres.log"
PORT="${HSM_PAPERCUTS_TEST_PG_PORT:-$((59000 + RANDOM % 1500))}"
mkdir -p "$SOCKETS"
cleanup() {
  "$PG_BIN/pg_ctl" -D "$DATA" -m immediate stop >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

"$PG_BIN/initdb" -D "$DATA" --no-locale --encoding=UTF8 --auth=trust \
  -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix >/dev/null
"$PG_BIN/pg_ctl" -D "$DATA" -l "$LOG" \
  -o "-p $PORT -k $SOCKETS -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix -c fsync=off -c synchronous_commit=off -c full_page_writes=off" \
  -w start >/dev/null
"$PG_BIN/pg_isready" -h 127.0.0.1 -p "$PORT" -d postgres >/dev/null
"$PG_BIN/createdb" -h 127.0.0.1 -p "$PORT" hsm_papercuts_test

export PATH="$PG_BIN:$PATH"
export COMPANY_OS_SUPERUSER_URL="postgres://127.0.0.1:$PORT/hsm_papercuts_test"
export COMPANY_OS_MIGRATION_PASSWORD="migration-fixture-password"
export COMPANY_OS_RUNTIME_PASSWORD="runtime-fixture-password"
export COMPANY_OS_EXECUTOR_PASSWORD="executor-fixture-password"
export COMPANY_OS_RECONCILER_PASSWORD="reconciler-fixture-password"
export COMPANY_OS_READONLY_PASSWORD="readonly-fixture-password"
export COMPANY_OS_HUMAN_EXCHANGE_PASSWORD="human-exchange-fixture-password"
export COMPANY_OS_VCS_BROKER_PASSWORD="vcs-fixture-password"
bash "$ROOT/infrastructure/docker/postgres-init/10-company-os-roles.sh" >/dev/null

MIGRATION_URL="postgres://company_migration_login:${COMPANY_OS_MIGRATION_PASSWORD}@127.0.0.1:$PORT/hsm_papercuts_test"
for migration in "$ROOT"/migrations/*.sql; do
  "$PG_BIN/psql" "$MIGRATION_URL" -v ON_ERROR_STOP=1 -X -q \
    -c "SET ROLE hsm_company_migration_owner" -f "$migration" >/dev/null
done

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -v ON_ERROR_STOP=1 -X -q <<'SQL'
BEGIN;

INSERT INTO companies(id,slug,display_name)
VALUES('43000000-0000-0000-0000-000000000001','papercut-proof','Papercut proof');
SELECT company_set_tenant_context('43000000-0000-0000-0000-000000000001');

DO $proof$
DECLARE
  company UUID := '43000000-0000-0000-0000-000000000001';
  fingerprint TEXT := repeat('a',64);
  first_id UUID;
  second_id UUID;
  aggregate_count INTEGER;
  evidence_count BIGINT;
  reopened_id UUID;
  promoted_id UUID;
  promoted_task UUID;
  linked_id UUID;
  linked_task UUID;
  occurrence_fk_delete_actions TEXT[];
BEGIN
  first_id := company_record_papercut(
    company,fingerprint,'Build runner intermittently hangs',
    'Observed while linking the root test target','flaky-command','medium',
    NULL,NULL,NULL,NULL,NULL,'cargo test','agent:test'
  );
  second_id := company_record_papercut(
    company,fingerprint,'Build runner intermittently hangs',
    'Observed again while linking','flaky-command','medium',
    NULL,NULL,NULL,NULL,NULL,'cargo test','agent:test'
  );
  IF first_id IS DISTINCT FROM second_id THEN
    RAISE EXCEPTION 'duplicate capture created a second aggregate';
  END IF;
  SELECT occurrence_count INTO aggregate_count
    FROM company_papercuts WHERE company_id=company AND id=first_id;
  SELECT count(*) INTO evidence_count
    FROM company_papercut_occurrences WHERE company_id=company AND papercut_id=first_id;
  IF aggregate_count<>2 OR evidence_count<>2 THEN
    RAISE EXCEPTION 'duplicate evidence was lost: aggregate %, occurrences %',aggregate_count,evidence_count;
  END IF;

  IF company_resolve_papercut(company,first_id,'Covered by the reliable wrapper','agent:test') <> 'changed' THEN
    RAISE EXCEPTION 'open papercut did not resolve';
  END IF;
  IF company_resolve_papercut(company,first_id,'Duplicate retry','agent:test') <> 'already_resolved' THEN
    RAISE EXCEPTION 'repeated resolution was not reported as idempotent';
  END IF;
  reopened_id := company_record_papercut(
    company,fingerprint,'Build runner intermittently hangs',
    'The same issue recurred after resolution','flaky-command','high',
    NULL,NULL,NULL,NULL,NULL,'cargo test','agent:test'
  );
  IF reopened_id=first_id THEN
    RAISE EXCEPTION 'post-resolution recurrence did not create a fresh open aggregate';
  END IF;

  promoted_id := company_record_papercut(
    company,repeat('b',64),'Browser harness cannot launch',
    'The documented harness module is unavailable','broken-tool','high',
    NULL,NULL,NULL,NULL,NULL,'browser-harness','agent:test'
  );
  INSERT INTO tasks(company_id,title,display_number)
  VALUES(company,'Repair browser harness',1) RETURNING id INTO promoted_task;
  IF NOT company_bind_papercut_promoted_task(company,promoted_id,promoted_task,'agent:test')
     OR NOT company_bind_papercut_promoted_task(company,promoted_id,promoted_task,'agent:test') THEN
    RAISE EXCEPTION 'papercut promotion binding was not one-shot idempotent';
  END IF;
  IF company_resolve_papercut(company,promoted_id,'should fail','agent:test') <> 'conflict' THEN
    RAISE EXCEPTION 'promoted papercut accepted a conflicting resolution';
  END IF;

  INSERT INTO tasks(company_id,title,display_number)
  VALUES(company,'Occurrence source task',2) RETURNING id INTO linked_task;
  linked_id := company_record_papercut(
    company,repeat('c',64),'Task-linked evidence must remain stable',
    'Deleting the source must be refused','friction','low',
    NULL,linked_task,NULL,NULL,NULL,'company_update_task','agent:test'
  );
  BEGIN
    DELETE FROM tasks WHERE company_id=company AND id=linked_task;
    RAISE EXCEPTION 'linked task deletion discarded immutable papercut evidence';
  EXCEPTION WHEN foreign_key_violation THEN NULL;
  END;
  SELECT array_agg(confdeltype::text ORDER BY conname)
    INTO occurrence_fk_delete_actions
    FROM pg_constraint
   WHERE conname IN ('company_papercut_occurrences_run_fk','company_papercut_occurrences_task_fk');
  IF occurrence_fk_delete_actions IS DISTINCT FROM ARRAY['r','r'] THEN
    RAISE EXCEPTION 'occurrence parents must use NO ACTION/RESTRICT, saw %', occurrence_fk_delete_actions;
  END IF;

  BEGIN
    UPDATE company_papercut_occurrences SET evidence='{}'::jsonb WHERE papercut_id=first_id;
    RAISE EXCEPTION 'append-only papercut evidence accepted an update';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;
END
$proof$;

DO $grants$
BEGIN
  IF NOT has_table_privilege('hsm_company_runtime','company_papercuts','SELECT')
     OR has_table_privilege('hsm_company_runtime','company_papercuts','INSERT')
     OR has_table_privilege('hsm_company_runtime','company_papercuts','UPDATE')
     OR NOT has_table_privilege('hsm_company_runtime','company_papercut_occurrences','SELECT')
     OR has_table_privilege('hsm_company_runtime','company_papercut_occurrences','INSERT')
     OR NOT has_function_privilege(
       'hsm_company_runtime',
       'company_record_papercut(uuid,text,text,text,text,text,uuid,uuid,integer,text,text,text,text)',
       'EXECUTE'
     ) THEN
    RAISE EXCEPTION 'papercut runtime grants do not match the function-owned ledger contract';
  END IF;
END
$grants$;

ROLLBACK;
SQL

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -v ON_ERROR_STOP=1 -X -q \
  -f "$ROOT/scripts/company-os-desktop-schema-proof.sql"

if [[ "${HSM_PAPERCUTS_RUN_RUST_TEST:-0}" == "1" ]]; then
  DATABASE_URL="$COMPANY_OS_SUPERUSER_URL" \
    bash "$ROOT/scripts/cargo-reliable.sh" test --lib \
      duplicate_capture_preserves_occurrences_and_increments_one_aggregate -- --nocapture
fi

echo "company papercuts schema proof: passed"
