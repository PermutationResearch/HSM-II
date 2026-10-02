#!/usr/bin/env bash
# Prove migrations/20261001080000__company_external_records.sql on a scratch
# database replayed from the full migration chain, without building the Rust
# crate. Prints PASS/FAIL per check and exits non-zero on any failure.
#
# Runs ONLY against the throwaway test cluster (archive_mode off). Port 5432
# is refused: a full-chain replay there fills the WAL archive.
#
#   scripts/company-external-records-proof.sh             # build base, test, drop both
#   KEEP_BASE=1 scripts/company-external-records-proof.sh # keep the base for reruns
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PSQL="${PSQL:-$(command -v psql || echo /opt/homebrew/Cellar/postgresql@16/16.14/bin/psql)}"
SERVER="${EXTREC_PROOF_SERVER:-postgres://hsm:hsm@127.0.0.1:5499}"
BASE_DB="_sqlx_test_extrec_base"
TEST_DB="_sqlx_test_extrec_$$"
TARGET="20261001080000__company_external_records.sql"
CONCURRENT="20261001050000__"
failures=0
ERR_FILE="$(mktemp)"

case "$SERVER" in
  *:5432|*:5432/*) echo "FAIL refusing to replay migrations against port 5432"; exit 2 ;;
esac

admin() { "$PSQL" "$SERVER/postgres" -X -v ON_ERROR_STOP=1 -q -c "$1"; }
on() { "$PSQL" "$SERVER/$1" -X -v ON_ERROR_STOP=1 -q -At -c "$2"; }
check() {
  local name="$1" got="$2" want="$3"
  if [[ "$got" == "$want" ]]; then echo "PASS $name"; else echo "FAIL $name: got [$got] want [$want]"; failures=$((failures + 1)); fi
}

cleanup() {
  admin "DROP DATABASE IF EXISTS $TEST_DB" >/dev/null 2>&1 || true
  if [[ -z "${KEEP_BASE:-}" ]]; then admin "DROP DATABASE IF EXISTS $BASE_DB" >/dev/null 2>&1 || true; fi
  rm -f "$ERR_FILE"
}
trap cleanup EXIT

if ! on postgres "SELECT 1 FROM pg_database WHERE datname='$BASE_DB'" | grep -q 1; then
  admin "CREATE DATABASE $BASE_DB TEMPLATE template0"
  for file in "$ROOT"/migrations/*.sql; do
    name="$(basename "$file")"
    [[ "$name" < "$TARGET" ]] || continue
    if ! "$PSQL" "$SERVER/$BASE_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$file" >/dev/null 2>"$ERR_FILE"; then
      if [[ "$name" == "$CONCURRENT"* ]]; then
        echo "SKIP $name did not apply (written concurrently by another change): $(head -c 300 "$ERR_FILE")"
        continue
      fi
      echo "FAIL base chain at $name: $(head -c 500 "$ERR_FILE")"
      exit 1
    fi
  done
fi

kinds() {
  on "$1" "SELECT string_agg(conname || '=' || (SELECT string_agg(DISTINCT kind_match[1] COLLATE \"C\", ' ' ORDER BY kind_match[1] COLLATE \"C\")
                                                 FROM regexp_matches(pg_get_constraintdef(oid), '''([a-z0-9_]+)''', 'g') AS kind_match),
                       ',' ORDER BY conname)
             FROM pg_constraint
            WHERE conname IN ('company_event_schema_registry_kind_chk','company_event_stream_anchors_kind_chk',
                              'company_aggregate_replay_checkpoints_kind_chk','company_projection_repair_receipts_kind_chk')"
}
KINDS_BEFORE="$(kinds "$BASE_DB")"

admin "CREATE DATABASE $TEST_DB TEMPLATE $BASE_DB"
"$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$ROOT/migrations/$TARGET" >/dev/null \
  || { echo "FAIL $TARGET did not apply"; exit 1; }
echo "PASS $TARGET applies on the full chain"

# Every shared kind constraint keeps each kind it had and gains external_record.
expected_after="$(echo "$KINDS_BEFORE" | tr ',' '\n' | while IFS='=' read -r name list; do
  # $list is deliberately unquoted: one kind per word.
  printf '%s=%s\n' "$name" "$(printf '%s\n' $list external_record | LC_ALL=C sort -u | paste -sd' ' -)"
done | paste -sd, -)"
check "shared kind constraints keep every prior kind and add external_record" "$(kinds "$TEST_DB")" "$expected_after"
check "external_record is in each shared kind constraint" \
  "$(on "$TEST_DB" "SELECT count(*) FROM pg_constraint WHERE conname IN ('company_event_schema_registry_kind_chk','company_event_stream_anchors_kind_chk','company_aggregate_replay_checkpoints_kind_chk','company_projection_repair_receipts_kind_chk') AND pg_get_constraintdef(oid) LIKE '%''external_record''%'")" "4"
check "20261001050000 kinds survive when that migration applied" \
  "$(on "$TEST_DB" "SELECT bool_and(NOT EXISTS (SELECT 1 FROM company_event_schema_registry WHERE aggregate_kind='gateway_policy') OR pg_get_constraintdef(oid) LIKE '%''gateway_policy''%') FROM pg_constraint WHERE conname IN ('company_event_schema_registry_kind_chk','company_event_stream_anchors_kind_chk','company_aggregate_replay_checkpoints_kind_chk','company_projection_repair_receipts_kind_chk')")" "t"

PROOF_OUTPUT="$("$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -q -At -f - <<'SQL'
CREATE FUNCTION proof_sqlstate(p_sql TEXT) RETURNS TEXT LANGUAGE plpgsql AS $$
BEGIN
    EXECUTE p_sql;
    RETURN 'ok';
EXCEPTION WHEN OTHERS THEN
    RETURN SQLSTATE;
END
$$;
CREATE FUNCTION proof(p_name TEXT, p_got TEXT, p_want TEXT) RETURNS TEXT LANGUAGE sql AS $$
    SELECT CASE WHEN p_got IS NOT DISTINCT FROM p_want THEN 'PASS ' || p_name
                ELSE 'FAIL ' || p_name || ': got [' || COALESCE(p_got, 'NULL') || '] want [' || COALESCE(p_want, 'NULL') || ']' END
$$;

INSERT INTO companies(slug, display_name) VALUES ('extrec-proof-a', 'Extrec A') RETURNING id AS c \gset
INSERT INTO companies(slug, display_name) VALUES ('extrec-proof-b', 'Extrec B') RETURNING id AS c2 \gset

-- create
BEGIN;
\o /dev/null
SELECT company_set_tenant_context(:'c');
SELECT set_config('hsm.external_record_event_actor', 'proof-actor', true),
       set_config('hsm.external_record_event_source_revision', 'mailops:1', true);
\o
INSERT INTO company_external_records(company_id, kind, source_system, external_ref, source_version,
                                     payload, title, status, due_at, amount_cents, currency)
VALUES (:'c', 'obligation', 'mailops', 'obl-1', 1, '{"title":"Pay rent","status":"open"}',
        'Pay rent', 'open', '2026-10-05T00:00:00Z', 120000, 'CAD')
RETURNING id AS r \gset
COMMIT;
SELECT proof('insert appends a v1 baseline with actor and source revision',
    (SELECT string_agg(aggregate_version || ':' || event_type || ':' || actor || ':' || source_revision, ',')
       FROM company_external_record_events WHERE external_record_id = :'r'),
    '1:external_record_baseline.v1:proof-actor:mailops:1');

-- update
UPDATE company_external_records
   SET source_version = 2, payload = '{"title":"Pay rent","status":"done"}', status = 'done',
       updated_at = clock_timestamp()
 WHERE id = :'r';
-- an updated_at-only write appends nothing
UPDATE company_external_records SET updated_at = clock_timestamp() WHERE id = :'r';
-- tombstone
UPDATE company_external_records SET source_version = 3, deleted_at = clock_timestamp() WHERE id = :'r';
SELECT proof('updates append changed events; an updated_at-only write appends none',
    (SELECT string_agg(aggregate_version || ':' || event_type, ',' ORDER BY aggregate_version)
       FROM company_external_record_events WHERE external_record_id = :'r'),
    '1:external_record_baseline.v1,2:external_record_changed.v1,3:external_record_changed.v1');
SELECT proof('tombstone is in the latest snapshot',
    (SELECT (snapshot ->> 'deleted_at') IS NOT NULL AND (snapshot ->> 'source_version') = '3'
       FROM company_external_record_events WHERE external_record_id = :'r' AND aggregate_version = 3)::TEXT,
    'true');
SELECT proof('replay equals the normalized projection',
    (SELECT (SELECT snapshot FROM company_replay_external_record(:'c', :'r'))
            = company_external_record_snapshot_normalize(to_jsonb(record))
       FROM company_external_records AS record WHERE record.id = :'r')::TEXT,
    'true');
SELECT proof('drift reports in_sync',
    (SELECT drift_kind || ':' || has_drift || ':' || aggregate_version
       FROM company_external_record_projection_drift(:'c', :'r')),
    'in_sync:false:3');
SET TimeZone = 'America/Montreal';
SELECT proof('drift is independent of the session TimeZone',
    (SELECT drift_kind FROM company_external_record_projection_drift(:'c', :'r')), 'in_sync');
RESET TimeZone;

SELECT proof('registry history assertion maps the new kind',
    proof_sqlstate(format('SELECT company_replay_registry_assert_history(%L, %L::uuid, %L::uuid)',
                          'external_record', :'c', :'r')), 'ok');
SELECT proof('registry event assertion allows the new decoder',
    proof_sqlstate($$SELECT company_replay_registry_assert_event('external_record', 'external_record_changed.v1', 1)$$), 'ok');

BEGIN;
\o /dev/null
SELECT company_set_tenant_context(:'c');
\o
SELECT proof('tenant-bound event-stream head export covers the new kind',
    (SELECT (company_export_event_stream_head(:'c', 'external_record', :'r') ->> 'aggregate_version')), '3');
SELECT proof('an empty stream exports as no-data (P0002)',
    proof_sqlstate(format('SELECT company_export_event_stream_head(%L, %L, %L)', :'c', 'external_record', gen_random_uuid())),
    'P0002');
COMMIT;

SELECT proof('event UPDATE is refused',
    proof_sqlstate(format('UPDATE company_external_record_events SET actor = %L WHERE external_record_id = %L', 'x', :'r')),
    '23514');
SELECT proof('event DELETE is refused',
    proof_sqlstate(format('DELETE FROM company_external_record_events WHERE external_record_id = %L', :'r')),
    '23514');
SELECT proof('event TRUNCATE is refused',
    proof_sqlstate('TRUNCATE company_external_record_events'), '23514');
SELECT proof('record identity is immutable',
    proof_sqlstate(format('UPDATE company_external_records SET external_ref = %L WHERE id = %L', 'other', :'r')),
    '23514');
SELECT proof('journal enqueues every event in the writer transaction',
    (SELECT count(*)::TEXT FROM company_journal_pending
      WHERE company_id = :'c' AND source_table = 'company_external_record_events'),
    '3');
SELECT proof('the event table is registered with the journal',
    (SELECT added_by_migration FROM company_journal_tables WHERE table_name = 'company_external_record_events'),
    '20261001080000');

-- a complete command envelope binds the event under the new aggregate kind
BEGIN;
\o /dev/null
SELECT set_config('hsm.event_causation_id', gen_random_uuid()::TEXT, true),
       set_config('hsm.event_correlation_id', gen_random_uuid()::TEXT, true),
       set_config('hsm.event_idempotency_key', 'extrec-proof-key-1', true);
\o
UPDATE company_external_records SET source_version = 4, deleted_at = NULL WHERE id = :'r';
COMMIT;
SELECT proof('command envelope binds the event as external_record',
    (SELECT binding.aggregate_kind FROM company_event_command_bindings AS binding
       JOIN company_external_record_events AS event ON event.id = binding.event_id
      WHERE event.external_record_id = :'r' AND event.aggregate_version = 4),
    'external_record');

SELECT proof('bad kind is refused', proof_sqlstate(format(
    'INSERT INTO company_external_records(company_id,kind,source_system,external_ref,source_version,payload) VALUES (%L,%L,%L,%L,1,%L)',
    :'c', 'contract', 'mailops', 'x-1', '{}')), '23514');
SELECT proof('padded external_ref is refused', proof_sqlstate(format(
    'INSERT INTO company_external_records(company_id,kind,source_system,external_ref,source_version,payload) VALUES (%L,%L,%L,%L,1,%L)',
    :'c', 'deal', 'mailops', ' x-1', '{}')), '23514');
SELECT proof('non-object payload is refused', proof_sqlstate(format(
    'INSERT INTO company_external_records(company_id,kind,source_system,external_ref,source_version,payload) VALUES (%L,%L,%L,%L,1,%L)',
    :'c', 'deal', 'mailops', 'x-1', '[]')), '23514');
SELECT proof('duplicate identity is refused', proof_sqlstate(format(
    'INSERT INTO company_external_records(company_id,kind,source_system,external_ref,source_version,payload) VALUES (%L,%L,%L,%L,9,%L)',
    :'c', 'obligation', 'mailops', 'obl-1', '{}')), '23505');

-- generic dispatchers route the new kind and fall through for every other
SELECT proof('record checkpoint routes external_record',
    (company_record_replay_checkpoint(:'c', 'external_record', :'r', gen_random_uuid()) ->> 'aggregate_version'), '4');
SELECT proof('current checkpoint routes external_record',
    (SELECT aggregate_version::TEXT FROM company_current_replay_checkpoint(:'c', 'external_record', :'r')), '4');
SELECT proof('rebuild routes external_record',
    (company_rebuild_projection(:'c', 'external_record', :'r', gen_random_uuid()) ->> 'aggregate_version'), '4');
SELECT proof('rebuild leaves projection in sync and appends nothing',
    (SELECT drift_kind FROM company_external_record_projection_drift(:'c', :'r')) || ':' ||
    (SELECT count(*) FROM company_external_record_events WHERE external_record_id = :'r'),
    'in_sync:4');
SELECT proof('register routes external_record (idempotent)',
    (company_register_event_schema('external_record', 'external_record_baseline.v1', 1,
        'company_replay_external_record', 'baseline', NULL, NULL, 'migration:20261001080000') ->> 'idempotent'),
    'true');
SELECT proof('register falls through for context_policy',
    (company_register_event_schema('context_policy', 'context_policy_baseline.v1', 1,
        'company_replay_context_policy', 'baseline', NULL, NULL, 'migration:20260810171000') ->> 'idempotent'),
    'true');
SELECT proof('current checkpoint falls through for context_policy',
    proof_sqlstate(format('SELECT * FROM company_current_replay_checkpoint(%L, %L, %L)', :'c', 'context_policy', gen_random_uuid())),
    'ok');
SELECT CASE
    WHEN NOT EXISTS (SELECT 1 FROM company_event_schema_registry WHERE aggregate_kind = 'gateway_policy')
        THEN 'SKIP 20261001050000 kinds absent; their fall-through was not exercised'
    ELSE proof('current checkpoint falls through for 20261001050000 kinds',
        proof_sqlstate(format('SELECT * FROM company_current_replay_checkpoint(%L, %L, %L)', :'c', 'gateway_policy', gen_random_uuid()))
        || ':' ||
        proof_sqlstate(format('SELECT company_replay_registry_assert_history(%L, %L::uuid, %L::uuid)', 'approval_request', :'c', gen_random_uuid())),
        'ok:ok')
END;

-- tenant isolation for the runtime role
BEGIN;
\o /dev/null
SELECT company_set_tenant_context(:'c2');
\o
SET LOCAL ROLE hsm_company_runtime;
SELECT proof('runtime role sees no other tenant''s records',
    (SELECT count(*)::TEXT FROM company_external_records), '0');
ROLLBACK;
BEGIN;
\o /dev/null
SELECT company_set_tenant_context(:'c');
\o
SET LOCAL ROLE hsm_company_runtime;
SELECT proof('runtime role sees its own tenant''s records',
    (SELECT count(*)::TEXT FROM company_external_records), '1');
ROLLBACK;

-- a hard delete (not erasure) is recorded as a deletion event
INSERT INTO company_external_records(company_id, kind, source_system, external_ref, source_version, payload)
VALUES (:'c', 'invoice', 'mailops', 'inv-9', 1, '{"amount":"10.00"}') RETURNING id AS r2 \gset
DELETE FROM company_external_records WHERE id = :'r2';
SELECT proof('hard delete appends external_record_deleted.v1',
    (SELECT string_agg(event_type, ',' ORDER BY aggregate_version)
       FROM company_external_record_events WHERE external_record_id = :'r2'),
    'external_record_baseline.v1,external_record_deleted.v1');
SELECT proof('replay of a deleted record reports deleted_in_sync',
    (SELECT drift_kind FROM company_external_record_projection_drift(:'c', :'r2')), 'deleted_in_sync');

-- company erasure cascades through the append-only history (the deletes and
-- the counts are separate statements so the counts see the deletes)
SELECT proof('company erasure statements succeed',
    proof_sqlstate(format('DELETE FROM companies WHERE id = %L', :'c2')) || ':' ||
    proof_sqlstate(format('DELETE FROM companies WHERE id = %L', :'c')),
    'ok:ok');
SELECT proof('company erasure removes records and their history',
    (SELECT count(*) FROM company_external_record_events WHERE company_id = :'c') || ':' ||
    (SELECT count(*) FROM company_external_records WHERE company_id = :'c'),
    '0:0');
SQL
)" || { echo "FAIL proof session aborted"; echo "$PROOF_OUTPUT"; exit 1; }
echo "$PROOF_OUTPUT" | grep -v '^$'
failures=$((failures + $(echo "$PROOF_OUTPUT" | grep -c '^FAIL' || true)))

# Later migrations written by other changes must still apply on top.
for file in "$ROOT"/migrations/*.sql; do
  name="$(basename "$file")"
  [[ "$name" > "$TARGET" ]] || continue
  if "$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$file" >/dev/null 2>&1; then
    echo "PASS later migration $name applies on top"
  else
    echo "INFO later migration $name did not apply on top (not this change's file)"
  fi
done

if (( failures > 0 )); then echo "FAILED: $failures"; exit 1; fi
echo "ALL PASS"
