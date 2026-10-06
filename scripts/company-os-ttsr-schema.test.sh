#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready createdb psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done

WORK="$(mktemp -d /private/tmp/hsm-ttsr-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
LOG="$WORK/postgres.log"
PORT="${HSM_TTSR_TEST_PG_PORT:-$((60500 + RANDOM % 1000))}"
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
"$PG_BIN/createdb" -h 127.0.0.1 -p "$PORT" hsm_ttsr_test

export PATH="$PG_BIN:$PATH"
export COMPANY_OS_SUPERUSER_URL="postgres://127.0.0.1:$PORT/hsm_ttsr_test"
export COMPANY_OS_MIGRATION_PASSWORD="migration-fixture-password"
export COMPANY_OS_RUNTIME_PASSWORD="runtime-fixture-password"
export COMPANY_OS_EXECUTOR_PASSWORD="executor-fixture-password"
export COMPANY_OS_RECONCILER_PASSWORD="reconciler-fixture-password"
export COMPANY_OS_READONLY_PASSWORD="readonly-fixture-password"
export COMPANY_OS_HUMAN_EXCHANGE_PASSWORD="human-exchange-fixture-password"
export COMPANY_OS_VCS_BROKER_PASSWORD="vcs-fixture-password"
bash "$ROOT/infrastructure/docker/postgres-init/10-company-os-roles.sh" >/dev/null

MIGRATION_URL="postgres://company_migration_login:${COMPANY_OS_MIGRATION_PASSWORD}@127.0.0.1:$PORT/hsm_ttsr_test"
for migration in "$ROOT"/migrations/*.sql; do
  "$PG_BIN/psql" "$MIGRATION_URL" -v ON_ERROR_STOP=1 -X -q \
    -c "SET ROLE hsm_company_migration_owner" -f "$migration" >/dev/null
done

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -v ON_ERROR_STOP=1 -X -q <<'SQL'
BEGIN;
INSERT INTO companies(id,slug,display_name)
VALUES('44000000-0000-0000-0000-000000000001','ttsr-proof','TTSR proof');
SELECT company_set_tenant_context('44000000-0000-0000-0000-000000000001');
INSERT INTO agent_runs_stored(id,company_id,status)
VALUES('44000000-0000-0000-0000-000000000002',
       '44000000-0000-0000-0000-000000000001','running');

INSERT INTO company_ttsr_sessions(
  id,company_id,run_id,workspace_slug,trainer_key,trainer_revision,
  trainer_policy_digest,student_prompt_receipt_digest,
  teacher_prompt_receipt_digest,dataset_evidence_digest,invocation,
  request_digest,idempotency_key,authenticated_actor
) VALUES(
  '44000000-0000-0000-0000-000000000003',
  '44000000-0000-0000-0000-000000000001',
  '44000000-0000-0000-0000-000000000002',
  'workspace-44000000000000000000000000000004','grpo-local',1,
  'sha256:'||repeat('a',64),'sha256:'||repeat('b',64),
  'sha256:'||repeat('c',64),'sha256:'||repeat('d',64),
  jsonb_build_object(
    'schema','company_os.ttsr.invocation.v1',
    'session_id','44000000-0000-0000-0000-000000000003'
  ),
  'sha256:'||repeat('e',64),'proof-session-1','operator'
);
INSERT INTO company_ttsr_session_events(
  company_id,session_id,event_type,authenticated_actor,evidence
) VALUES(
  '44000000-0000-0000-0000-000000000001',
  '44000000-0000-0000-0000-000000000003','queued','operator',
  '{"schema":"company_os.ttsr.session_event.v1"}'::jsonb
);

SET ROLE hsm_company_migration_owner;

DO $proof$
DECLARE
  claimed RECORD;
  cleanup RECORD;
  release_claim RECORD;
  cancellation_claim RECORD;
  cancellation_receipt JSONB;
  session_status TEXT;
  session_cleanup TEXT;
  event_count BIGINT;
BEGIN
  SELECT * INTO claimed FROM company_claim_next_ttsr_execution('ttsr-proof-worker',60);
  IF claimed.session_id IS DISTINCT FROM '44000000-0000-0000-0000-000000000003'::uuid THEN
    RAISE EXCEPTION 'queued TTSR session was not claimed';
  END IF;
  SELECT status,cleanup_state INTO session_status,session_cleanup
    FROM company_ttsr_sessions WHERE id=claimed.session_id;
  IF session_status<>'running' OR session_cleanup<>'pending' THEN
    RAISE EXCEPTION 'claim did not durably arm cleanup: %, %',session_status,session_cleanup;
  END IF;
  SELECT count(*) INTO event_count FROM company_ttsr_session_events
   WHERE session_id=claimed.session_id AND event_type='cleanup_armed';
  IF event_count<>1 THEN
    RAISE EXCEPTION 'cleanup claim event missing: %',event_count;
  END IF;
  IF claimed.claim_token !~ '^[0-9a-f]{64}$' THEN
    RAISE EXCEPTION 'execution claim did not return a bounded random capability';
  END IF;
  IF EXISTS(
      SELECT 1 FROM company_heartbeat_ttsr_claim(
        '44000000-0000-0000-0000-000000000001',claimed.session_id,
        'ttsr-proof-worker',repeat('0',64),'execution',60
      )
    ) THEN
    RAISE EXCEPTION 'visible worker id authorized a heartbeat without its claim capability';
  END IF;

  UPDATE company_ttsr_sessions
     SET workspace_isolation_receipt_digest='sha256:'||repeat('f',64)
   WHERE id=claimed.session_id AND status='running' AND cleanup_state='pending';

  UPDATE company_ttsr_sessions
     SET heartbeat_at=clock_timestamp()-interval '2 minutes',
         claim_expires_at=clock_timestamp()-interval '1 minute'
   WHERE id=claimed.session_id;
  SELECT * INTO cleanup FROM company_claim_next_ttsr_cleanup('ttsr-recovery-worker',60,60);
  IF cleanup.session_id IS DISTINCT FROM claimed.session_id THEN
    RAISE EXCEPTION 'stale TTSR cleanup was not claimed';
  END IF;
  IF cleanup.claim_token=claimed.claim_token OR cleanup.claim_token !~ '^[0-9a-f]{64}$' THEN
    RAISE EXCEPTION 'recovery did not rotate the claim capability';
  END IF;
  SELECT status,cleanup_state INTO session_status,session_cleanup
    FROM company_ttsr_sessions WHERE id=claimed.session_id;
  IF session_status<>'abandoned' OR session_cleanup<>'pending' THEN
    RAISE EXCEPTION 'process loss outcome was not persisted honestly: %, %',session_status,session_cleanup;
  END IF;

  IF company_settle_ttsr_cleanup(
       '44000000-0000-0000-0000-000000000001',claimed.session_id,
       'ttsr-recovery-worker',cleanup.claim_token,'sha256:'||repeat('f',64),
       jsonb_build_object('destroyed',true)
     ) THEN
    RAISE EXCEPTION 'invalid destruction receipt was accepted';
  END IF;
  IF company_settle_ttsr_cleanup(
       '44000000-0000-0000-0000-000000000001',claimed.session_id,
       'ttsr-recovery-worker',repeat('0',64),'sha256:'||repeat('f',64),
       jsonb_build_object(
         'session_id',claimed.session_id,
         'workspace_isolation_receipt_digest','sha256:'||repeat('f',64),
         'state_ref_digests','[]'::jsonb,
         'destroyed',true,
         'evidence_digest','sha256:'||repeat('9',64)
       )
     ) THEN
    RAISE EXCEPTION 'wrong cleanup claim capability was accepted';
  END IF;
  IF NOT company_settle_ttsr_cleanup(
       '44000000-0000-0000-0000-000000000001',claimed.session_id,
       'ttsr-recovery-worker',cleanup.claim_token,'sha256:'||repeat('f',64),
       jsonb_build_object(
         'session_id',claimed.session_id,
         'workspace_isolation_receipt_digest','sha256:'||repeat('f',64),
         'state_ref_digests','[]'::jsonb,
         'destroyed',true,
         'evidence_digest','sha256:'||repeat('9',64)
       )
     ) THEN
    RAISE EXCEPTION 'valid destruction receipt was refused';
  END IF;
  IF (SELECT cleanup_state FROM company_ttsr_sessions WHERE id=claimed.session_id)<>'confirmed' THEN
    RAISE EXCEPTION 'recovered cleanup did not settle';
  END IF;
  SELECT * INTO release_claim
    FROM company_claim_next_ttsr_workspace_release('ttsr-release-worker',60);
  IF release_claim.session_id IS DISTINCT FROM claimed.session_id THEN
    RAISE EXCEPTION 'terminal TTSR workspace release was not durably claimable';
  END IF;
  IF company_settle_ttsr_workspace_release(
       '44000000-0000-0000-0000-000000000001',claimed.session_id,
       'ttsr-release-worker',release_claim.claim_token
     ) THEN
    RAISE EXCEPTION 'workspace release settled without broker terminal evidence';
  END IF;

  INSERT INTO company_ttsr_sessions(
    id,company_id,run_id,workspace_slug,trainer_key,trainer_revision,
    trainer_policy_digest,student_prompt_receipt_digest,
    teacher_prompt_receipt_digest,dataset_evidence_digest,invocation,
    request_digest,idempotency_key,authenticated_actor
  ) VALUES(
    '44000000-0000-0000-0000-000000000005',
    '44000000-0000-0000-0000-000000000001',
    '44000000-0000-0000-0000-000000000002',
    'workspace-44000000000000000000000000000006','grpo-local',1,
    'sha256:'||repeat('a',64),'sha256:'||repeat('b',64),
    'sha256:'||repeat('c',64),'sha256:'||repeat('d',64),
    jsonb_build_object(
      'schema','company_os.ttsr.invocation.v1',
      'session_id','44000000-0000-0000-0000-000000000005'
    ),
    'sha256:'||repeat('8',64),'proof-session-2','operator'
  );
  BEGIN
    INSERT INTO company_ttsr_sessions(
      id,company_id,run_id,workspace_slug,trainer_key,trainer_revision,
      trainer_policy_digest,student_prompt_receipt_digest,
      teacher_prompt_receipt_digest,dataset_evidence_digest,invocation,
      request_digest,idempotency_key,authenticated_actor
    ) SELECT
      '44000000-0000-0000-0000-000000000008',company_id,run_id,
      'workspace-44000000000000000000000000000009',trainer_key,trainer_revision,
      trainer_policy_digest,student_prompt_receipt_digest,
      teacher_prompt_receipt_digest,dataset_evidence_digest,
      jsonb_build_object(
        'schema','company_os.ttsr.invocation.v1',
        'session_id','44000000-0000-0000-0000-000000000008'
      ),
      'sha256:'||repeat('9',64),idempotency_key,authenticated_actor
      FROM company_ttsr_sessions
     WHERE id='44000000-0000-0000-0000-000000000005';
    RAISE EXCEPTION 'TTSR idempotency key admitted a different request';
  EXCEPTION WHEN unique_violation THEN NULL;
  END;
  BEGIN
    INSERT INTO company_ttsr_sessions(
      id,company_id,run_id,workspace_slug,trainer_key,trainer_revision,
      trainer_policy_digest,student_prompt_receipt_digest,
      teacher_prompt_receipt_digest,dataset_evidence_digest,invocation,
      request_digest,idempotency_key,authenticated_actor
    ) SELECT
      '44000000-0000-0000-0000-000000000007',company_id,run_id,workspace_slug,
      trainer_key,trainer_revision,trainer_policy_digest,
      student_prompt_receipt_digest,teacher_prompt_receipt_digest,
      dataset_evidence_digest,
      jsonb_build_object(
        'schema','company_os.ttsr.invocation.v1',
        'session_id','44000000-0000-0000-0000-000000000007'
      ),
      'sha256:'||repeat('5',64),'proof-workspace-owner-conflict',authenticated_actor
      FROM company_ttsr_sessions
     WHERE id='44000000-0000-0000-0000-000000000005';
    RAISE EXCEPTION 'workspace admitted two outstanding TTSR owners';
  EXCEPTION WHEN unique_violation THEN NULL;
  END;
  SELECT * INTO cancellation_claim
    FROM company_claim_next_ttsr_execution('ttsr-cancel-worker',60);
  UPDATE company_ttsr_sessions
     SET workspace_isolation_receipt_digest='sha256:'||repeat('7',64)
   WHERE id=cancellation_claim.session_id;
  PERFORM * FROM company_request_ttsr_cancellation(
    '44000000-0000-0000-0000-000000000001',cancellation_claim.session_id
  );
  cancellation_receipt := jsonb_build_object(
    'session_id',cancellation_claim.session_id,
    'workspace_isolation_receipt_digest','sha256:'||repeat('7',64),
    'state_ref_digests','[]'::jsonb,
    'destroyed',true,
    'evidence_digest','sha256:'||repeat('6',64)
  );
  IF company_settle_ttsr_success(
       '44000000-0000-0000-0000-000000000001',cancellation_claim.session_id,
       'ttsr-cancel-worker',cancellation_claim.claim_token,
       jsonb_build_object('destruction',cancellation_receipt),cancellation_receipt
     ) THEN
    RAISE EXCEPTION 'committed cancellation raced into success';
  END IF;
  IF NOT company_settle_ttsr_cancellation(
       '44000000-0000-0000-0000-000000000001',cancellation_claim.session_id,
       'ttsr-cancel-worker',cancellation_claim.claim_token
     ) THEN
    RAISE EXCEPTION 'claim owner could not settle committed cancellation';
  END IF;

  BEGIN
    UPDATE company_ttsr_sessions SET invocation='{}'::jsonb WHERE id=claimed.session_id;
    RAISE EXCEPTION 'immutable TTSR invocation accepted an update';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;
  BEGIN
    UPDATE company_ttsr_session_events SET evidence='{}'::jsonb
     WHERE session_id=claimed.session_id;
    RAISE EXCEPTION 'append-only TTSR events accepted an update';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;
END
$proof$;

RESET ROLE;

DO $grants$
BEGIN
  IF NOT has_table_privilege('hsm_company_runtime','company_ttsr_sessions','SELECT,INSERT')
     OR has_column_privilege(
       'hsm_company_runtime','company_ttsr_sessions','heartbeat_at','UPDATE'
     )
     OR has_column_privilege(
       'hsm_company_runtime','company_ttsr_sessions','cleanup_state','UPDATE'
     )
     OR has_column_privilege(
       'hsm_company_runtime','company_ttsr_sessions','destruction_receipt','UPDATE'
     )
     OR NOT has_table_privilege('hsm_company_runtime','company_ttsr_session_events','SELECT,INSERT')
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_claim_next_ttsr_execution(text,integer)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_claim_next_ttsr_cleanup(text,integer,integer)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_heartbeat_ttsr_claim(uuid,uuid,text,text,text,integer)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_arm_ttsr_cleanup(uuid,uuid,text,text,uuid,text,text,text,text,text)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_fail_ttsr_execution(uuid,uuid,text,text,text)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_settle_ttsr_cancellation(uuid,uuid,text,text)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_settle_ttsr_success(uuid,uuid,text,text,jsonb,jsonb)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_settle_ttsr_cleanup(uuid,uuid,text,text,text,jsonb)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_claim_next_ttsr_workspace_release(text,integer)','EXECUTE'
     )
     OR NOT has_function_privilege(
       'hsm_company_runtime','company_settle_ttsr_workspace_release(uuid,uuid,text,text)','EXECUTE'
     )
     OR has_column_privilege(
       'hsm_company_runtime','company_ttsr_sessions','workspace_release_state','UPDATE'
     )
     OR has_table_privilege('hsm_company_readonly','company_ttsr_sessions','INSERT')
     OR NOT has_table_privilege('hsm_company_readonly','company_ttsr_sessions','SELECT') THEN
    RAISE EXCEPTION 'TTSR runtime grants do not match the governed worker contract';
  END IF;
END
$grants$;
ROLLBACK;
SQL

echo "company governed TTSR schema proof: passed"
