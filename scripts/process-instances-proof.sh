#!/usr/bin/env bash
# Prove migrations/20261001090000__company_process_instances.sql on a scratch
# database replayed from the full migration chain, without building the Rust
# crate. Prints PASS/FAIL per check and exits non-zero on any failure.
#
# Run it against a throwaway cluster (WAL archiving off): a full-chain replay
# writes gigabytes of WAL.
#
#   PROCESS_PROOF_SERVER=postgres://hsm:hsm@127.0.0.1:5499 scripts/process-instances-proof.sh
#   KEEP_BASE=1 ...      keep the replayed base database for reruns
#   BASE_DB=<name> ...   reuse an existing base replayed up to (excluding) 20261001090000
#   IN_PLACE=1 ...       apply and test directly in the base (no template copy;
#                        for low disk). The base is then consumed: drop it after.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PSQL="${PSQL:-$(command -v psql || echo /opt/homebrew/Cellar/postgresql@16/16.14/bin/psql)}"
SERVER="${PROCESS_PROOF_SERVER:-postgres://hsm:hsm@127.0.0.1:5499}"
BASE_DB="${BASE_DB:-_sqlx_test_proc_base}"
TEST_DB="_sqlx_test_proc_$$"
[[ -n "${IN_PLACE:-}" ]] && TEST_DB="$BASE_DB"
TARGET="20261001090000__company_process_instances.sql"
failures=0

admin() { "$PSQL" "$SERVER/postgres" -X -v ON_ERROR_STOP=1 -q -c "$1"; }
on() { "$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -q -At -c "$1"; }
# Run SQL expected to fail; print the SQLSTATE-bearing error text.
refused() { "$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -q -At -c "$1" 2>&1 >/dev/null | head -1 || true; }
check() {
  local name="$1" got="$2" want="$3"
  if [[ "$got" == "$want" ]]; then echo "PASS $name"; else echo "FAIL $name: got [$got] want [$want]"; failures=$((failures + 1)); fi
}
check_contains() {
  local name="$1" got="$2" want="$3"
  if [[ "$got" == *"$want"* ]]; then echo "PASS $name"; else echo "FAIL $name: [$got] lacks [$want]"; failures=$((failures + 1)); fi
}

cleanup() {
  [[ "$TEST_DB" == "$BASE_DB" ]] || admin "DROP DATABASE IF EXISTS $TEST_DB" >/dev/null 2>&1 || true
  if [[ -z "${KEEP_BASE:-}" ]]; then admin "DROP DATABASE IF EXISTS $BASE_DB" >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT

if ! "$PSQL" "$SERVER/postgres" -X -At -c "SELECT 1 FROM pg_database WHERE datname='$BASE_DB'" | grep -q 1; then
  admin "CREATE DATABASE $BASE_DB TEMPLATE template0"
  for file in "$ROOT"/migrations/*.sql; do
    name="$(basename "$file")"
    [[ "$name" < "$TARGET" ]] || continue
    if ! "$PSQL" "$SERVER/$BASE_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$file" >/dev/null; then
      case "$name" in
        # Written concurrently by other changes; this migration does not depend on them.
        20261001050000__*|20261001080000__*) echo "SKIP $name did not apply";;
        *) echo "FAIL base chain at $name"; exit 1;;
      esac
    fi
  done
fi
KINDS_BEFORE="$("$PSQL" "$SERVER/$BASE_DB" -X -At -c "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname='company_event_schema_registry_kind_chk'")"

[[ "$TEST_DB" == "$BASE_DB" ]] || admin "CREATE DATABASE $TEST_DB TEMPLATE $BASE_DB"
for file in "$ROOT"/migrations/*.sql; do
  name="$(basename "$file")"
  [[ "$name" < "$TARGET" ]] && continue
  "$PSQL" "$SERVER/$TEST_DB" -X -v ON_ERROR_STOP=1 -1 -q -f "$file" >/dev/null \
    || { echo "FAIL $name did not apply"; exit 1; }
done
echo "PASS $TARGET and every later migration apply on the full chain"

# --- shared registries keep every prior kind --------------------------------
for kind in $(printf '%s' "$KINDS_BEFORE" | grep -oE "[a-z][a-z0-9_]+" | grep -vE '^(check|aggregate_kind|any|array|text)$' | sort -u); do
  got="$(on "SELECT pg_get_constraintdef(oid) LIKE '%$kind%' FROM pg_constraint WHERE conname='company_event_schema_registry_kind_chk'")"
  [[ "$got" == "t" ]] || { echo "FAIL prior kind $kind dropped from the registry constraint"; failures=$((failures + 1)); }
done
echo "PASS every prior aggregate kind is still allowed"
check "all four kind constraints admit process_instance" \
  "$(on "SELECT count(*) FROM pg_constraint WHERE conname IN ('company_event_schema_registry_kind_chk','company_event_stream_anchors_kind_chk','company_aggregate_replay_checkpoints_kind_chk','company_projection_repair_receipts_kind_chk') AND pg_get_constraintdef(oid) LIKE '%process_instance%'")" "4"
check "three event schemas registered" \
  "$(on "SELECT count(*) FROM company_event_schema_registry WHERE aggregate_kind='process_instance'")" "3"
check "command envelope mapping knows the ledger" \
  "$(on "SELECT company_event_command_aggregate_kind('company_process_instance_events')")" "process_instance"
check "journal lists the ledger" \
  "$(on "SELECT count(*) FROM company_journal_tables WHERE table_name='company_process_instance_events'")" "1"

# --- definitions -------------------------------------------------------------
C="$(on "INSERT INTO companies(slug,display_name) VALUES('process-proof','Process proof') RETURNING id")"
STEPS='[{"key":"reconcile","title":"Reconcile","task_title":"Reconcile accounts","task_specification":"x","owner":"dri:finance","due_after_hours":24,"requires_human":false},{"key":"report","title":"Report","task_title":"Write report","task_specification":"","owner":"ledger-bot","due_after_hours":48,"requires_human":true}]'
D="$(on "INSERT INTO company_process_definitions(company_id,key,title,version,steps,created_by) VALUES('$C','close','Monthly close',1,'$STEPS'::jsonb,'operator:alice') RETURNING id")"
check "a valid definition is stored" "$(on "SELECT version FROM company_process_definitions WHERE id='$D'")" "1"
check_contains "a duplicate step key is refused" \
  "$(refused "INSERT INTO company_process_definitions(company_id,key,title,version,steps,created_by) VALUES('$C','dup','Dup',1,'[{\"key\":\"a\",\"title\":\"A\",\"task_title\":\"A\",\"task_specification\":\"\",\"owner\":\"bot\",\"due_after_hours\":1,\"requires_human\":false},{\"key\":\"a\",\"title\":\"A\",\"task_title\":\"A\",\"task_specification\":\"\",\"owner\":\"bot\",\"due_after_hours\":1,\"requires_human\":false}]'::jsonb,'x')")" \
  "company_process_definitions_steps_chk"
check_contains "an unknown step field is refused" \
  "$(refused "INSERT INTO company_process_definitions(company_id,key,title,version,steps,created_by) VALUES('$C','extra','Extra',1,'[{\"key\":\"a\",\"title\":\"A\",\"task_title\":\"A\",\"task_specification\":\"\",\"owner\":\"bot\",\"due_after_hours\":1,\"requires_human\":false,\"x\":1}]'::jsonb,'x')")" \
  "company_process_definitions_steps_chk"
check_contains "a definition is never rewritten" \
  "$(refused "UPDATE company_process_definitions SET title='x' WHERE id='$D'")" "immutable"

# --- instance lifecycle and its event stream ---------------------------------
I="$(on "SELECT set_config('hsm.process_instance_event_actor','operator:alice',false); INSERT INTO company_process_instances(company_id,definition_id,subject_ref,owner,started_by) VALUES('$C','$D','2026-09','controller:bob','operator:alice') RETURNING id" | tail -1)"
check "start appends the attributed baseline" \
  "$(on "SELECT event_type||':'||actor FROM company_process_instance_events WHERE process_instance_id='$I'")" "process_instance_baseline.v1:operator:alice"
check_contains "a second live instance for the same subject is refused" \
  "$(refused "INSERT INTO company_process_instances(company_id,definition_id,subject_ref,owner,started_by) VALUES('$C','$D','2026-09','x','x')")" \
  "company_process_instances_live_subject_uq"

# Runtime statements, copied from src/company_os/process_instances.rs, run in a
# tenant transaction exactly as the tick does.
TASK="$(on "BEGIN;
SELECT company_set_tenant_context('$C');
SELECT set_config('hsm.process_instance_event_actor','system:process_runtime',true), set_config('hsm.event_actor','system:process_runtime',true), set_config('hsm.process_instance_event_reason','process_runtime_tick',true);
INSERT INTO dri_assignments(company_id,dri_key,display_name,agent_ref,domains) VALUES('$C','finance-dri','Finance','ledger-bot',ARRAY['finance']);
CREATE TEMP TABLE resolved ON COMMIT DROP AS
  SELECT btrim(agent_ref) AS agent FROM dri_assignments
   WHERE company_id='$C' AND (dri_key='finance' OR 'finance' = ANY(domains))
     AND (valid_from IS NULL OR valid_from <= clock_timestamp())
     AND (valid_until IS NULL OR valid_until > clock_timestamp())
     AND btrim(agent_ref) <> ''
   ORDER BY (dri_key='finance') DESC, created_at ASC, id ASC LIMIT 1;
CREATE TEMP TABLE created ON COMMIT DROP AS WITH t AS (
  INSERT INTO tasks (company_id, primary_goal_id, project_id, goal_ancestry, title,
      specification, workspace_attachment_paths, capability_refs,
      owner_persona, checked_out_by, parent_task_id, spawned_by_rule_id,
      blocked_by_task_id, due_at, display_number, priority, requires_human, task_type_key)
  VALUES ('$C', NULL, NULL, '[]'::jsonb, 'Reconcile accounts', 'x', '[]'::jsonb, '[]'::jsonb,
      (SELECT agent FROM resolved), NULL, NULL, NULL, NULL,
      clock_timestamp() + make_interval(hours => 24),
      (SELECT COALESCE(MAX(display_number),0)+1 FROM tasks WHERE company_id='$C'), 0, false,
      'process.close.reconcile')
  RETURNING id, due_at) SELECT * FROM t;
UPDATE company_process_instances SET current_task_id=(SELECT id FROM created), next_due_at=(SELECT due_at FROM created), state='running' WHERE company_id='$C' AND id='$I';
SELECT id FROM created;
COMMIT;" | grep -E '^[0-9a-f-]{36}$' | tail -1)"
check "the step task is owned by the resolved DRI agent" \
  "$(on "SELECT owner_persona||':'||task_type_key||':'||(due_at > now() + interval '23 hours') FROM tasks WHERE id='$TASK'")" "ledger-bot:process.close.reconcile:true"
check "the instance records its step task and due time" \
  "$(on "SELECT (current_task_id='$TASK')::text||':'||(next_due_at IS NOT NULL) FROM company_process_instances WHERE id='$I'")" "true:true"
check "the change is a second event by the runtime actor" \
  "$(on "SELECT aggregate_version||':'||event_type||':'||actor FROM company_process_instance_events WHERE process_instance_id='$I' ORDER BY aggregate_version DESC LIMIT 1")" "2:process_instance_changed.v1:system:process_runtime"
check "projection replays from its events" \
  "$(on "SELECT drift_kind FROM company_process_instance_projection_drift('$C','$I')")" "in_sync"

# The claim: a second session skips the instance another session holds.
CLAIM="SELECT i.id FROM company_process_instances i WHERE i.company_id='$C' AND i.state IN ('running','waiting') AND NOT (i.id = ANY('{}'::uuid[])) AND (i.current_task_id IS NULL OR NOT EXISTS (SELECT 1 FROM tasks t WHERE t.company_id=i.company_id AND t.id=i.current_task_id) OR EXISTS (SELECT 1 FROM tasks t WHERE t.company_id=i.company_id AND t.id=i.current_task_id AND (t.state IN ('done','closed','cancelled') OR (i.state='running') = (t.requires_human OR t.state='waiting_admin'))) OR (i.next_due_at IS NOT NULL AND i.next_due_at <= clock_timestamp() AND i.overdue_alerted_step IS DISTINCT FROM i.current_step)) ORDER BY i.updated_at, i.id LIMIT 1 FOR UPDATE OF i SKIP LOCKED"
check "an open, on-time step needs no work" "$(on "BEGIN; SELECT company_set_tenant_context('$C'); $CLAIM; COMMIT;" | grep -cE '^[0-9a-f-]{36}$' || true)" "0"
on "UPDATE tasks SET state='done' WHERE id='$TASK'" >/dev/null
check "a finished step task makes the instance claimable" \
  "$(on "BEGIN; SELECT company_set_tenant_context('$C'); $CLAIM; COMMIT;" | grep -E '^[0-9a-f-]{36}$')" "$I"
( "$PSQL" "$SERVER/$TEST_DB" -X -q -At -c "BEGIN; SELECT company_set_tenant_context('$C'); $CLAIM; SELECT pg_sleep(4); COMMIT;" >/dev/null ) &
holder=$!
sleep 1.5
check "a concurrent claim skips the locked instance" \
  "$(on "BEGIN; SELECT company_set_tenant_context('$C'); $CLAIM; COMMIT;" | grep -cE '^[0-9a-f-]{36}$' || true)" "0"
wait "$holder"

on "UPDATE company_process_instances SET current_step=2, current_task_id=NULL, next_due_at=NULL, state='running' WHERE id='$I'" >/dev/null
on "UPDATE company_process_instances SET state='completed', completed_at=clock_timestamp() WHERE id='$I'" >/dev/null
check_contains "a completed instance cannot be reopened" \
  "$(refused "UPDATE company_process_instances SET state='running', completed_at=NULL WHERE id='$I'")" "terminal state"
check_contains "a terminal instance keeps no due time" \
  "$(refused "UPDATE company_process_instances SET next_due_at=now() WHERE id='$I'")" "company_process_instances_terminal_chk"
check "the full history replays" \
  "$(on "SELECT aggregate_version||':'||deleted||':'||(snapshot->>'state') FROM company_replay_process_instance('$C','$I')")" "4:false:completed"
check "snapshots are timezone independent" \
  "$(on "SET TimeZone='Asia/Tokyo'; SELECT drift_kind FROM company_process_instance_projection_drift('$C','$I')" | tail -1)" "in_sync"
check_contains "events are append-only (update)" \
  "$(refused "UPDATE company_process_instance_events SET actor='x' WHERE process_instance_id='$I'")" "append-only"
check_contains "events are append-only (delete)" \
  "$(refused "DELETE FROM company_process_instance_events WHERE process_instance_id='$I'")" "append-only"

# --- shared dispatchers: the new kind and every prior kind -------------------
check "external head export covers the stream" \
  "$(on "BEGIN; SELECT company_set_tenant_context('$C'); SELECT (company_export_event_stream_head('$C','process_instance','$I')->>'event_count'); COMMIT;" | grep -E '^[0-9]+$')" "4"
for kind in process_instance tool_catalog context_policy approval_request external_record; do
  if [[ "$kind" == approval_request || "$kind" == external_record ]] \
     && [[ "$(on "SELECT count(*) FROM company_event_schema_registry WHERE aggregate_kind='$kind'")" == 0 ]]; then
    echo "SKIP head export for $kind (its migration is not in this chain)"; continue
  fi
  check_contains "an empty $kind stream still reaches its exporter" \
    "$(refused "BEGIN; SELECT company_set_tenant_context('$C'); SELECT company_export_event_stream_head('$C','$kind',gen_random_uuid()); COMMIT;")" "not found"
done
check "registry history guard accepts the stream" \
  "$(on "SELECT company_replay_registry_assert_history('process_instance','$C','$I'); SELECT 'accepted'" | tail -1)" "accepted"
check "typed checkpoint route answers (no checkpoint yet)" \
  "$(on "SELECT count(*) FROM company_current_replay_checkpoint('$C','process_instance','$I')")" "0"
check "prior kinds still route through the renamed dispatcher" \
  "$(on "SELECT count(*) FROM company_current_replay_checkpoint('$C','context_policy',gen_random_uuid())")" "0"
CK="$(on "SELECT company_record_replay_checkpoint('$C','process_instance','$I',gen_random_uuid())->>'aggregate_version'")"
check "an admin can checkpoint the stream" "$CK" "4"

# Drift and repair: corrupt the projection with triggers off, then rebuild.
on "SET session_replication_role=replica; UPDATE company_process_instances SET owner='tampered' WHERE id='$I'" >/dev/null
check "tampering is detected as drift" \
  "$(on "SELECT drift_kind FROM company_process_instance_projection_drift('$C','$I')")" "snapshot_mismatch"
on "SELECT company_rebuild_projection('$C','process_instance','$I',gen_random_uuid())" >/dev/null
check "repair restores the projection from history" \
  "$(on "SELECT owner||':'||(SELECT drift_kind FROM company_process_instance_projection_drift('$C','$I')) FROM company_process_instances WHERE id='$I'")" "controller:bob:in_sync"

# --- company erasure cascades through the immutable rows ---------------------
on "DELETE FROM companies WHERE id='$C'" >/dev/null
check "company erasure removes definitions, instances and events" \
  "$(on "SELECT (SELECT count(*) FROM company_process_definitions WHERE company_id='$C')+(SELECT count(*) FROM company_process_instances WHERE company_id='$C')+(SELECT count(*) FROM company_process_instance_events WHERE company_id='$C')")" "0"

if [[ $failures -gt 0 ]]; then echo "$failures check(s) failed"; exit 1; fi
echo "ALL PASS"
