#!/usr/bin/env bash
# Prove migrations/20261001050000__approval_and_policy_event_sourcing.sql on
# scratch databases replayed from the full migration chain, without building
# the Rust crate. Prints PASS/FAIL per check and exits non-zero on any failure.
#
#   scripts/approval-policy-event-sourcing-proof.sh             # build, test, drop
#   KEEP_BASE=1 scripts/approval-policy-event-sourcing-proof.sh  # keep the base
#
# Each migration file is applied with `psql -1` (one transaction per file, as
# sqlx does). The base stops before the target so rows that exist before the
# migration prove the baseline path. Every behavioural check runs inside a
# transaction that is rolled back. Only scratch databases named
# _sqlx_test_hsm_scratch_es_* are created or dropped; nothing else on the server is touched.
#
# Each value is read by its own statement: STABLE functions (replay, drift,
# current checkpoint) see the snapshot of the statement that calls them, so a
# write and a read in one SELECT would compare stale state.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PSQL="${PSQL:-$(command -v psql || echo /opt/homebrew/Cellar/postgresql@16/16.14/bin/psql)}"
SERVER="${ES_PROOF_SERVER:-postgres://hsm:hsm@127.0.0.1:5432}"
# The _sqlx_test_ prefix selects the fixture path of 20260728010000 (the same
# path `#[sqlx::test]` uses): a superuser may provision the NOLOGIN capability
# roles instead of running every file under SET ROLE hsm_company_migration_owner.
BASE_DB="_sqlx_test_hsm_scratch_es_base"
TEST_DB="_sqlx_test_hsm_scratch_es_$$_${RANDOM}"
TARGET="20261001050000__approval_and_policy_event_sourcing.sql"
ERR_FILE="$(mktemp -t es-proof)"
failures=0

A='00000000-0000-0000-0000-0000000000e1'    # company that exists before the migration
APR='00000000-0000-0000-0000-0000000000e2'  # approval that exists before the migration
B='00000000-0000-0000-0000-0000000000b1'    # company created after the migration
X='00000000-0000-0000-0000-0000000000f1'    # approval created after the migration
CP='00000000-0000-0000-0000-0000000000d1'   # context policy (pre-existing kind)

admin() { "$PSQL" "$SERVER/postgres" -X -v ON_ERROR_STOP=1 -q -c "$1"; }
on() { "$PSQL" "$SERVER/$1" -X -v ON_ERROR_STOP=1 -q -At -c "$2"; }
# Run SQL from stdin inside BEGIN ... ROLLBACK; print one line per SELECT.
tx() { { echo "BEGIN;"; cat; echo "ROLLBACK;"; } | "$PSQL" "$SERVER/$1" -X -v ON_ERROR_STOP=1 -q -At 2>&1; }
# Pick the listed (ascending, comma-separated) output lines and join with commas.
lines() { awk -v want="$1" 'BEGIN { n = split(want, w, ","); for (i = 1; i <= n; i++) keep[w[i]] = 1 } keep[NR]' <<<"$2" | paste -sd, -; }
check() {
  local name="$1" got="$2" want="$3"
  if [[ "$got" == "$want" ]]; then
    echo "PASS $name"
  else
    echo "FAIL $name"
    echo "     got:  [$got]"
    echo "     want: [$want]"
    failures=$((failures + 1))
  fi
}

cleanup() {
  rm -f "$ERR_FILE"
  admin "DROP DATABASE IF EXISTS $TEST_DB" >/dev/null 2>&1 || true
  if [[ -z "${KEEP_BASE:-}" ]]; then admin "DROP DATABASE IF EXISTS $BASE_DB" >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT

[[ -f "$ROOT/migrations/$TARGET" ]] || { echo "FAIL target migration $TARGET is missing"; exit 1; }

if ! on postgres "SELECT 1 FROM pg_database WHERE datname='$BASE_DB'" | grep -q 1; then
  admin "CREATE DATABASE $BASE_DB TEMPLATE template0"
  applied=0
  for file in "$ROOT"/migrations/*.sql; do
    name="$(basename "$file")"
    [[ "$name" < "$TARGET" ]] || continue
    "$PSQL" "$SERVER/$BASE_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$file" >/dev/null 2>"$ERR_FILE" \
      || { echo "FAIL base chain at $name"; cat "$ERR_FILE"; exit 1; }
    applied=$((applied + 1))
  done
  echo "PASS base chain applied ($applied files before $TARGET)"
  # Rows that exist before the migration: they must get explicit baselines.
  on "$BASE_DB" "INSERT INTO companies(id,slug,display_name) VALUES('$A','es-before','ES Before')" >/dev/null
  on "$BASE_DB" "INSERT INTO company_approval_requests(id,company_id,risk_domain,risk_level,action_type,subject_type,subject_id,request_payload,requested_by,expires_at)
                 VALUES('$APR','$A','agent_tool_calls','high','tool_call','tool_call','key-1','{\"tool_name\":\"probe\"}','agent:before',now()+interval '1 day')" >/dev/null
  on "$BASE_DB" "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd,updated_by)
                 VALUES('$A',true,false,2,12.5,'owner@before')
                 ON CONFLICT(company_id) DO UPDATE SET autonomy_enabled=true,kill_switch=false,max_concurrent_runs=2,daily_budget_usd=12.5,updated_by='owner@before'" >/dev/null
  on "$BASE_DB" "INSERT INTO company_llm_gateway_policy(company_id,llm_kill_switch,daily_spend_cap_usd,monthly_spend_cap_usd,agent_default_monthly_budget_cents)
                 VALUES('$A',false,5,100,25000)
                 ON CONFLICT(company_id) DO UPDATE SET llm_kill_switch=false,daily_spend_cap_usd=5,monthly_spend_cap_usd=100,agent_default_monthly_budget_cents=25000" >/dev/null
else
  echo "PASS base chain reused ($BASE_DB, KEEP_BASE)"
fi

admin "CREATE DATABASE $TEST_DB TEMPLATE $BASE_DB"
"$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$ROOT/migrations/$TARGET" >/dev/null 2>"$ERR_FILE" \
  || { echo "FAIL target migration did not apply"; cat "$ERR_FILE"; exit 1; }
echo "PASS target migration applies on the full chain"

# Scratch-only helper: run a statement, return 'ok' or its SQLSTATE.
on "$TEST_DB" "CREATE FUNCTION public.proof_sqlstate(p_sql TEXT) RETURNS TEXT LANGUAGE plpgsql AS \$\$
BEGIN EXECUTE p_sql; RETURN 'ok'; EXCEPTION WHEN OTHERS THEN RETURN SQLSTATE; END \$\$" >/dev/null

# --- shared objects: nothing that existed was lost ---------------------------
for c in company_event_schema_registry:company_event_schema_registry_kind_chk \
         company_event_stream_anchors:company_event_stream_anchors_kind_chk \
         company_aggregate_replay_checkpoints:company_aggregate_replay_checkpoints_kind_chk \
         company_projection_repair_receipts:company_projection_repair_receipts_kind_chk; do
  table="${c%%:*}"; con="${c##*:}"
  kinds_sql="SELECT string_agg(k, ',' ORDER BY k) FROM (SELECT DISTINCT m[1] AS k FROM pg_constraint,
               regexp_matches(pg_get_constraintdef(oid), '''([a-z_]+)''', 'g') AS m
              WHERE conname='$con' AND conrelid='public.$table'::regclass) kinds"
  before="$(on "$BASE_DB" "$kinds_sql")"
  after="$(on "$TEST_DB" "$kinds_sql")"
  want="$(printf '%s\n' ${before//,/ } approval_request autonomy_policy gateway_policy | LC_ALL=C sort -u | paste -sd, -)"
  after_sorted="$(printf '%s\n' ${after//,/ } | LC_ALL=C sort -u | paste -sd, -)"
  check "$con keeps all $(wc -w <<<"${before//,/ }" | tr -d ' ') prior kinds and adds exactly the three new kinds" "$after_sorted" "$want"
done

for pair in "company_current_replay_checkpoint(uuid,text,uuid):company_current_replay_checkpoint_legacy_v17(uuid,text,uuid)" \
            "company_record_replay_checkpoint(uuid,text,uuid,uuid):company_record_replay_checkpoint_legacy_v17(uuid,text,uuid,uuid)" \
            "company_rebuild_projection(uuid,text,uuid,uuid):company_rebuild_projection_legacy_v17(uuid,text,uuid,uuid)" \
            "company_register_event_schema(text,text,integer,text,text,integer,text,text):company_register_event_schema_legacy_v16(text,text,integer,text,text,integer,text,text)"; do
  old="${pair%%:*}"; new="${pair##*:}"
  check "prior ${old%%(*} preserved byte-for-byte as ${new%%(*}" \
    "$(on "$TEST_DB" "SELECT md5(prosrc)||prosecdef||provolatile FROM pg_proc WHERE oid='public.$new'::regprocedure")" \
    "$(on "$BASE_DB" "SELECT md5(prosrc)||prosecdef||provolatile FROM pg_proc WHERE oid='public.$old'::regprocedure")"
done

for fn in "company_replay_registry_assert_event(text,text,integer)" \
          "company_replay_registry_assert_history(text,uuid,uuid)" \
          "company_export_event_stream_head_unbound_v17(uuid,text,uuid)" \
          "company_event_command_aggregate_kind(text)"; do
  before_body="$(on "$BASE_DB" "SELECT prosrc FROM pg_proc WHERE oid='public.$fn'::regprocedure")"
  after_body="$(on "$TEST_DB" "SELECT prosrc FROM pg_proc WHERE oid='public.$fn'::regprocedure")"
  delta="$(diff <(printf '%s\n' "$before_body") <(printf '%s\n' "$after_body") || true)"
  removed="$(grep -c '^<' <<<"$delta" || true)"
  added="$(grep -c '^>' <<<"$delta" || true)"
  foreign="$(grep '^>' <<<"$delta" | grep -vcE "approval_request|autonomy_policy|gateway_policy|aggregate_column := 'aggregate_id'" || true)"
  check "${fn%%(*} edit is additive only" \
    "removed=$removed unrelated_added=$foreign added=$([[ $added -gt 0 ]] && echo yes || echo no)" \
    "removed=0 unrelated_added=0 added=yes"
done

# --- baselines for rows that existed before the migration ---------------------
check "pre-existing approval has exactly one migration baseline" \
  "$(on "$TEST_DB" "SELECT string_agg(aggregate_version||':'||event_type||':'||actor, '|') FROM company_approval_request_events WHERE approval_request_id='$APR'")" \
  "1:approval_request_baseline.v1:migration:20261001050000"
check "pre-existing autonomy policy has exactly one migration baseline" \
  "$(on "$TEST_DB" "SELECT string_agg(aggregate_version||':'||event_type||':'||actor, '|') FROM company_autonomy_policy_events WHERE company_id='$A'")" \
  "1:autonomy_policy_baseline.v1:migration:20261001050000"
check "pre-existing gateway policy has one migration baseline incl. agent_default_monthly_budget_cents" \
  "$(on "$TEST_DB" "SELECT string_agg(aggregate_version||':'||event_type||':'||actor||':'||(snapshot->>'agent_default_monthly_budget_cents'), '|') FROM company_gateway_policy_events WHERE company_id='$A'")" \
  "1:gateway_policy_baseline.v1:migration:20261001050000:25000"
check "snapshots exclude updated_at; approval keeps created_at/expires_at" \
  "$(on "$TEST_DB" "SELECT bool_and(NOT snapshot ? 'updated_at')::text||','||(SELECT (snapshot ? 'created_at' AND snapshot->>'expires_at' LIKE '%Z')::text FROM company_approval_request_events WHERE approval_request_id='$APR') FROM (SELECT snapshot FROM company_approval_request_events UNION ALL SELECT snapshot FROM company_autonomy_policy_events UNION ALL SELECT snapshot FROM company_gateway_policy_events) s")" \
  "true,true"
check "drift reports in_sync for all three baselines" \
  "$(on "$TEST_DB" "SELECT (SELECT drift_kind FROM company_approval_request_projection_drift('$A','$APR'))||','||(SELECT drift_kind FROM company_autonomy_policy_projection_drift('$A','$A'))||','||(SELECT drift_kind FROM company_gateway_policy_projection_drift('$A','$A'))")" \
  "in_sync,in_sync,in_sync"

# --- approval lifecycle --------------------------------------------------------
out="$(tx "$TEST_DB" <<SQL
INSERT INTO company_approval_requests(id,company_id,risk_domain,risk_level,action_type,subject_type,subject_id,request_payload,requested_by,expires_at)
VALUES('$X','$A','agent_tool_calls','high','tool_call','tool_call','key-2','{"tool_name":"probe2"}','alice',clock_timestamp()+interval '1 hour');
UPDATE company_approval_requests SET updated_at=clock_timestamp()+interval '5 minutes' WHERE id='$X';
UPDATE company_approval_requests SET status='approved',decided_by='bob',decided_at=clock_timestamp(),updated_at=clock_timestamp() WHERE id='$X';
SET LOCAL hsm.approval_event_actor='svc-consumer';
UPDATE company_approval_requests SET status='consumed',consumed_at=clock_timestamp(),updated_at=clock_timestamp() WHERE id='$X';
SET LOCAL hsm.approval_event_actor='';
SELECT (r.snapshot = company_approval_request_snapshot_normalize(to_jsonb(p)))::text FROM company_replay_approval_request('$A','$X') r, company_approval_requests p WHERE p.id='$X';
SELECT drift_kind FROM company_approval_request_projection_drift('$A','$X');
DELETE FROM company_approval_requests WHERE id='$X';
SELECT deleted||':'||aggregate_version FROM company_replay_approval_request('$A','$X');
SELECT drift_kind FROM company_approval_request_projection_drift('$A','$X');
SELECT string_agg(aggregate_version||':'||event_type||':'||actor, '|' ORDER BY aggregate_version) FROM company_approval_request_events WHERE approval_request_id='$X';
SQL
)"
check "approval: replay reproduces the projection; drift in_sync" "$(lines 1,2 "$out")" "true,in_sync"
check "approval: delete appends a tombstone; drift deleted_in_sync" "$(lines 3,4 "$out")" "true:4,deleted_in_sync"
check "approval: insert/decide/consume/delete are versioned events; updated_at-only write appends nothing; actor = requested_by, decided_by, GUC, session_user" \
  "$(lines 5 "$out")" \
  "1:approval_request_baseline.v1:alice|2:approval_request_changed.v1:bob|3:approval_request_changed.v1:svc-consumer|4:approval_request_deleted.v1:hsm"

# --- policy lifecycles ---------------------------------------------------------
UPSERT="INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd,updated_by,updated_at)
VALUES('$B',true,false,3,10,'owner1',now())
ON CONFLICT(company_id) DO UPDATE SET autonomy_enabled=excluded.autonomy_enabled,kill_switch=excluded.kill_switch,
  max_concurrent_runs=excluded.max_concurrent_runs,daily_budget_usd=excluded.daily_budget_usd,updated_by=excluded.updated_by,updated_at=now();"
out="$(tx "$TEST_DB" <<SQL
INSERT INTO companies(id,slug,display_name) VALUES('$B','es-after','ES After');
-- The admission_control.rs upsert shape, twice: the second is a no-op.
$UPSERT
$UPSERT
UPDATE company_autonomy_policies SET kill_switch=true,updated_by='owner2' WHERE company_id='$B';
SET LOCAL hsm.policy_event_actor='policy-admin';
UPDATE company_autonomy_policies SET max_concurrent_runs=1 WHERE company_id='$B';
SET LOCAL hsm.policy_event_actor='';
INSERT INTO company_llm_gateway_policy(company_id,llm_kill_switch,daily_spend_cap_usd,updated_at) VALUES('$B',false,1.5,now())
ON CONFLICT(company_id) DO UPDATE SET llm_kill_switch=excluded.llm_kill_switch,daily_spend_cap_usd=excluded.daily_spend_cap_usd,updated_at=now();
UPDATE company_llm_gateway_policy SET updated_at=now()+interval '1 minute' WHERE company_id='$B';
UPDATE company_llm_gateway_policy SET monthly_spend_cap_usd=40,agent_default_monthly_budget_cents=900 WHERE company_id='$B';
SELECT string_agg(aggregate_version||':'||event_type||':'||actor, '|' ORDER BY aggregate_version) FROM company_autonomy_policy_events WHERE company_id='$B';
SELECT string_agg(aggregate_version||':'||event_type||':'||COALESCE(snapshot->>'agent_default_monthly_budget_cents','null'), '|' ORDER BY aggregate_version) FROM company_gateway_policy_events WHERE company_id='$B';
SELECT drift_kind FROM company_autonomy_policy_projection_drift('$B','$B');
SELECT drift_kind FROM company_gateway_policy_projection_drift('$B','$B');
SELECT (r.snapshot = company_gateway_policy_snapshot_normalize(to_jsonb(p)))::text FROM company_replay_gateway_policy('$B','$B') r, company_llm_gateway_policy p WHERE p.company_id='$B';
DELETE FROM company_autonomy_policies WHERE company_id='$B';
SELECT event_type FROM company_autonomy_policy_events WHERE company_id='$B' ORDER BY aggregate_version DESC LIMIT 1;
SELECT proof_sqlstate('INSERT INTO company_autonomy_policies(company_id) VALUES(''$B'')');
SQL
)"
check "autonomy: upsert insert, identical re-upsert appends nothing, changes versioned; actor = updated_by then GUC" \
  "$(lines 1 "$out")" \
  "1:autonomy_policy_baseline.v1:owner1|2:autonomy_policy_changed.v1:owner2|3:autonomy_policy_changed.v1:policy-admin"
check "gateway: insert, updated_at-only write appends nothing, cap change versioned (agent default budget tracked)" \
  "$(lines 2 "$out")" "1:gateway_policy_baseline.v1:null|2:gateway_policy_changed.v1:900"
check "policies: drift in_sync and replay reproduces the projection" "$(lines 3,4,5 "$out")" "in_sync,in_sync,true"
check "policy delete is a tombstone; re-insert after a tombstone is refused (23514)" \
  "$(lines 6,7 "$out")" "autonomy_policy_deleted.v1,23514"

# --- session TimeZone does not create false drift ------------------------------
out="$(tx "$TEST_DB" <<SQL
SET LOCAL TimeZone='Pacific/Kiritimati';
SELECT drift_kind FROM company_approval_request_projection_drift('$A','$APR');
SELECT proof_sqlstate('UPDATE company_approval_requests SET policy_reason=''tz probe'' WHERE id=''$APR''');
SELECT drift_kind FROM company_approval_request_projection_drift('$A','$APR');
SQL
)"
check "different session TimeZone: drift in_sync, writer succeeds, still in_sync" "$(lines 1,2,3 "$out")" "in_sync,ok,in_sync"

# --- drift detection and rebuild ----------------------------------------------
# Divergence is simulated through the rebuild-authorized bypass (the scratch
# role hsm is an hsm_admin member): the projection changes, the stream does not.
out="$(tx "$TEST_DB" <<SQL
SET LOCAL hsm.projection_rebuild_kind='approval_request';
UPDATE company_approval_requests SET status='rejected',decided_by='mallory' WHERE id='$APR';
SET LOCAL hsm.projection_rebuild_kind='';
SELECT drift_kind FROM company_approval_request_projection_drift('$A','$APR');
SELECT proof_sqlstate('UPDATE company_approval_requests SET policy_reason=''writer after drift'' WHERE id=''$APR''');
SELECT company_rebuild_projection('$A','approval_request','$APR','00000000-0000-0000-0000-00000000aa01')->>'idempotent';
SELECT drift_kind FROM company_approval_request_projection_drift('$A','$APR');
SELECT status||':'||COALESCE(decided_by,'null') FROM company_approval_requests WHERE id='$APR';
SELECT count(*) FROM company_approval_request_events WHERE approval_request_id='$APR';
SELECT company_rebuild_projection('$A','approval_request','$APR','00000000-0000-0000-0000-00000000aa01')->>'idempotent';
SET LOCAL hsm.projection_rebuild_kind='gateway_policy';
DELETE FROM company_llm_gateway_policy WHERE company_id='$A';
SET LOCAL hsm.projection_rebuild_kind='';
SELECT drift_kind FROM company_gateway_policy_projection_drift('$A','$A');
SELECT company_rebuild_projection('$A','gateway_policy','$A','00000000-0000-0000-0000-00000000aa02')->'result'->>'projection_exists_before';
SELECT drift_kind FROM company_gateway_policy_projection_drift('$A','$A');
SELECT agent_default_monthly_budget_cents FROM company_llm_gateway_policy WHERE company_id='$A';
SET LOCAL hsm.projection_rebuild_kind='autonomy_policy';
UPDATE company_autonomy_policies SET kill_switch=true WHERE company_id='$A';
SET LOCAL hsm.projection_rebuild_kind='';
SELECT drift_kind FROM company_autonomy_policy_projection_drift('$A','$A');
SELECT company_rebuild_projection('$A','autonomy_policy','$A','00000000-0000-0000-0000-00000000aa03')->>'aggregate_version';
SELECT drift_kind FROM company_autonomy_policy_projection_drift('$A','$A');
SELECT kill_switch FROM company_autonomy_policies WHERE company_id='$A';
SQL
)"
check "approval: bypass divergence -> snapshot_mismatch; next writer refused (23514); rebuild -> in_sync, row restored, no event appended, rebuild idempotent" \
  "$(lines 1,2,3,4,5,6,7 "$out")" "snapshot_mismatch,23514,false,in_sync,pending:null,1,true"
check "gateway: missing projection -> projection_missing; rebuild re-inserts -> in_sync" \
  "$(lines 8,9,10,11 "$out")" "projection_missing,false,in_sync,25000"
check "autonomy: bypass divergence -> snapshot_mismatch; rebuild -> in_sync" \
  "$(lines 12,13,14,15 "$out")" "snapshot_mismatch,1,in_sync,f"

# --- append-only ledgers and company erasure ------------------------------------
out="$(tx "$TEST_DB" <<SQL
SELECT proof_sqlstate('UPDATE company_approval_request_events SET actor=''x''');
SELECT proof_sqlstate('DELETE FROM company_approval_request_events');
SELECT proof_sqlstate('UPDATE company_autonomy_policy_events SET actor=''x''');
SELECT proof_sqlstate('DELETE FROM company_autonomy_policy_events');
SELECT proof_sqlstate('UPDATE company_gateway_policy_events SET actor=''x''');
SELECT proof_sqlstate('DELETE FROM company_gateway_policy_events');
SELECT proof_sqlstate('UPDATE company_approval_requests SET id=gen_random_uuid() WHERE id=''$APR''');
SQL
)"
check "events refuse UPDATE/DELETE (23514); approval identity is immutable (23514)" "$(lines 1,2,3,4,5,6,7 "$out")" \
  "23514,23514,23514,23514,23514,23514,23514"

out="$(tx "$TEST_DB" <<SQL
UPDATE company_approval_requests SET status='approved',decided_by='bob' WHERE id='$APR';
UPDATE company_autonomy_policies SET kill_switch=true WHERE company_id='$A';
SELECT proof_sqlstate('DELETE FROM companies WHERE id=''$A''');
SELECT count(*) FROM company_approval_request_events WHERE company_id='$A';
SELECT count(*) FROM company_autonomy_policy_events WHERE company_id='$A';
SELECT count(*) FROM company_gateway_policy_events WHERE company_id='$A';
SELECT count(*) FROM company_approval_requests WHERE company_id='$A';
SELECT count(*) FROM companies WHERE id='$A';
SQL
)"
check "DELETE FROM companies cascades through projections and append-only events" "$(lines 1,2,3,4,5,6 "$out")" "ok,0,0,0,0,0"

# --- generic dispatchers accept the new kinds ----------------------------------
out="$(tx "$TEST_DB" <<SQL
SELECT company_export_event_stream_head('$A','approval_request','$APR')->>'aggregate_kind';
SELECT company_export_event_stream_head('$A','autonomy_policy','$A')->>'aggregate_kind';
SELECT (company_export_event_stream_head('$A','gateway_policy','$A')->>'head_hash') ~ '^[0-9a-f]{64}$';
SELECT company_record_replay_checkpoint('$A','approval_request','$APR','00000000-0000-0000-0000-00000000cc01')->>'idempotent';
SELECT company_record_replay_checkpoint('$A','approval_request','$APR','00000000-0000-0000-0000-00000000cc01')->>'idempotent';
SELECT company_record_replay_checkpoint('$A','autonomy_policy','$A','00000000-0000-0000-0000-00000000cc02')->>'aggregate_version';
SELECT company_record_replay_checkpoint('$A','gateway_policy','$A','00000000-0000-0000-0000-00000000cc03')->>'aggregate_version';
SELECT aggregate_version FROM company_current_replay_checkpoint('$A','approval_request','$APR');
SELECT aggregate_version FROM company_current_replay_checkpoint('$A','autonomy_policy','$A');
SELECT aggregate_version FROM company_current_replay_checkpoint('$A','gateway_policy','$A');
UPDATE company_approval_requests SET status='approved',decided_by='bob' WHERE id='$APR';
SELECT count(*) FROM company_current_replay_checkpoint('$A','approval_request','$APR');
SELECT company_export_event_stream_head('$A','approval_request','$APR')->>'event_count';
SELECT proof_sqlstate('SELECT company_export_event_stream_head(''$A'',''approval_request'',gen_random_uuid())');
SELECT proof_sqlstate('SELECT company_record_replay_checkpoint(''$A'',''autonomy_policy'',gen_random_uuid(),gen_random_uuid())');
SELECT proof_sqlstate('SELECT company_rebuild_projection(''$A'',''gateway_policy'',gen_random_uuid(),gen_random_uuid())');
SELECT company_register_event_schema('approval_request','approval_request_changed.v1',1,'company_replay_approval_request','baseline',NULL,NULL,'migration:20261001050000')->>'idempotent';
SELECT company_register_event_schema('gateway_policy','gateway_policy_changed.v2',2,'company_replay_gateway_policy','compatible',1,NULL,'proof')->>'idempotent';
SELECT company_register_event_schema('context_policy','context_policy_changed.v1',1,'company_replay_context_policy','baseline',NULL,NULL,'migration:20260810171000')->>'idempotent';
SQL
)"
check "export_event_stream_head accepts the new kinds" "$(lines 1,2,3 "$out")" "approval_request,autonomy_policy,t"
check "record_replay_checkpoint accepts the new kinds (and is idempotent per request)" "$(lines 4,5,6,7 "$out")" "false,true,1,1"
check "current_replay_checkpoint returns the head checkpoint, and nothing once the stream moves on" \
  "$(lines 8,9,10,11,12 "$out")" "1,1,1,0,2"
check "unseeded new-kind aggregates fail closed with no_data_found (P0002) via export/record/rebuild" \
  "$(lines 13,14,15 "$out")" "P0002,P0002,P0002"
check "register_event_schema routes the new kinds and still reaches the legacy chain" \
  "$(lines 16,17,18 "$out")" "true,false,true"

# --- a pre-existing kind still works through every dispatcher -------------------
out="$(tx "$TEST_DB" <<SQL
INSERT INTO context_policies(id,company_id,policy_name) VALUES('$CP','$A','es-proof');
UPDATE context_policies SET keep_top_k=9 WHERE id='$CP';
SELECT company_export_event_stream_head('$A','context_policy','$CP')->>'event_count';
SELECT company_record_replay_checkpoint('$A','context_policy','$CP','00000000-0000-0000-0000-00000000dd01')->>'aggregate_version';
SELECT aggregate_version FROM company_current_replay_checkpoint('$A','context_policy','$CP');
SELECT company_rebuild_projection('$A','context_policy','$CP','00000000-0000-0000-0000-00000000dd02')->>'aggregate_version';
SELECT company_export_event_stream_head('$A','company','$A')->>'aggregate_kind';
SELECT proof_sqlstate('SELECT company_export_event_stream_head(''$A'',''not_a_kind'',gen_random_uuid())');
SQL
)"
check "context_policy and company kinds still dispatch (export, record, current, rebuild); unknown kind still refused" \
  "$(lines 1,2,3,4,5,6 "$out")" "2,2,2,2,company,23514"

# --- runtime role: tenant-bound export, RLS-bound replay ------------------------
out="$(tx "$TEST_DB" <<SQL
SET LOCAL SESSION AUTHORIZATION hsm_company_runtime;
SELECT proof_sqlstate('SELECT company_export_event_stream_head(''$A'',''approval_request'',''$APR'')');
SELECT company_set_tenant_context('$A') IS NULL AS ignored \gset
SELECT company_export_event_stream_head('$A','approval_request','$APR')->>'event_count';
SELECT aggregate_version FROM company_replay_approval_request('$A','$APR');
SELECT drift_kind FROM company_gateway_policy_projection_drift('$A','$A');
SELECT count(*) FROM company_current_replay_checkpoint('$A','autonomy_policy','$A');
SELECT count(*) FROM company_autonomy_policy_events;
SELECT proof_sqlstate('INSERT INTO company_gateway_policy_events(company_id,aggregate_id,aggregate_version,event_type,snapshot,actor) SELECT company_id,aggregate_id,9,event_type,snapshot,actor FROM company_gateway_policy_events LIMIT 1');
SQL
)"
check "runtime role: export without signed tenant refused (42501)" "$(lines 1 "$out")" "42501"
check "runtime role with tenant: export, replay, drift, current checkpoint, RLS-scoped read work; direct event insert denied (42501)" \
  "$(lines 2,3,4,5,6,7 "$out")" "1,1,in_sync,0,1,42501"

# --- later migrations still apply on top --------------------------------------
later=0; later_fail="none"
for file in "$ROOT"/migrations/*.sql; do
  name="$(basename "$file")"
  [[ "$name" > "$TARGET" ]] || continue
  if "$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$file" >/dev/null 2>"$ERR_FILE"; then
    later=$((later + 1))
  else
    later_fail="$name: $(head -1 "$ERR_FILE")"; break
  fi
done
check "migrations after the target still apply ($later applied)" "$later_fail" "none"

echo
if [[ $failures -eq 0 ]]; then
  echo "ALL CHECKS PASSED"
else
  echo "$failures CHECK(S) FAILED"
  exit 1
fi
