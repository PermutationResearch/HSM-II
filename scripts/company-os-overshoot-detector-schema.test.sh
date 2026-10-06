#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready createdb psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done

WORK="$(mktemp -d /private/tmp/hsm-overshoot-detector-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
LOG="$WORK/postgres.log"
PORT="${HSM_OVERSHOOT_DETECTOR_TEST_PG_PORT:-$((56000 + RANDOM % 3000))}"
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
"$PG_BIN/createdb" -h 127.0.0.1 -p "$PORT" hsm_overshoot_detector_test

export PATH="$PG_BIN:$PATH"
export COMPANY_OS_SUPERUSER_URL="postgres://127.0.0.1:$PORT/hsm_overshoot_detector_test"
export COMPANY_OS_MIGRATION_PASSWORD="migration-fixture-password"
export COMPANY_OS_RUNTIME_PASSWORD="runtime-fixture-password"
export COMPANY_OS_EXECUTOR_PASSWORD="executor-fixture-password"
export COMPANY_OS_RECONCILER_PASSWORD="reconciler-fixture-password"
export COMPANY_OS_READONLY_PASSWORD="readonly-fixture-password"
export COMPANY_OS_HUMAN_EXCHANGE_PASSWORD="human-exchange-fixture-password"
export COMPANY_OS_VCS_BROKER_PASSWORD="vcs-fixture-password"
bash "$ROOT/infrastructure/docker/postgres-init/10-company-os-roles.sh" >/dev/null

MIGRATION_URL="postgres://company_migration_login:${COMPANY_OS_MIGRATION_PASSWORD}@127.0.0.1:$PORT/hsm_overshoot_detector_test"
for migration in "$ROOT"/migrations/*.sql; do
  "$PG_BIN/psql" "$MIGRATION_URL" -v ON_ERROR_STOP=1 -X -q \
    -c "SET ROLE hsm_company_migration_owner" -f "$migration" >/dev/null
done

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -v ON_ERROR_STOP=1 -X -q <<'SQL'
BEGIN;

INSERT INTO companies(id,slug,display_name)
VALUES('42000000-0000-0000-0000-000000000001','overshoot-detector-proof','Overshoot detector proof');
SELECT company_set_tenant_context('42000000-0000-0000-0000-000000000001');

DO $proof$
DECLARE
  company UUID := '42000000-0000-0000-0000-000000000001';
  policy UUID := '42000000-0000-0000-0000-000000000002';
  approval UUID := '42000000-0000-0000-0000-000000000003';
  effective TIMESTAMPTZ := transaction_timestamp()-interval '1 minute';
  expiry TIMESTAMPTZ := transaction_timestamp()+interval '1 day';
  conditions JSONB := '[{"id":"review-backlog","evidenceSource":"company_tasks","metric":"review.backlog_count","operator":"gte","boundary":40}]';
  resolution JSONB := '[{"id":"review-clear","evidenceSource":"company_tasks","metric":"review.backlog_count","operator":"lte","boundary":20}]';
  approval_payload JSONB;
  episode JSONB;
BEGIN
  approval_payload := jsonb_build_object(
    'schema','company_overshoot_detector_policy_approval.v1',
    'policyId',policy,'detectorKey','human-review-backlog','version',1,
    'name','Persistent human review backlog',
    'affectedCapacityDimensions',jsonb_build_array('human_review'),
    'conditions',conditions,'persistenceSeconds',1800,'sampleIntervalSeconds',60,
    'freshnessSeconds',120,'cooldownSeconds',3600,'maxOpenEpisodes',1,
    'missingEvidenceBehavior','do_not_open','resolutionConditions',resolution,
    'effectiveAt',effective,'expiresAt',expiry
  );
  INSERT INTO company_approval_requests(
    id,company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
    request_payload,status,requested_by,decided_by,decided_at,expires_at
  ) VALUES(
    approval,company,'resilience','medium','activate_overshoot_detector_policy',
    'company',company::text,approval_payload,'approved','requester','independent-reviewer',
    effective-interval '1 second',expiry
  );
  INSERT INTO company_overshoot_detector_policies(
    id,company_id,detector_key,version,name,approval_request_id,
    affected_capacity_dimensions,conditions,persistence_seconds,
    sample_interval_seconds,freshness_seconds,cooldown_seconds,max_open_episodes,
    missing_evidence_behavior,resolution_conditions,effective_at,expires_at,
    registered_by,idempotency_key,request_payload
  ) VALUES(
    policy,company,'human-review-backlog',1,'Persistent human review backlog',approval,
    ARRAY['human_review'],conditions,1800,60,120,3600,1,'do_not_open',resolution,
    effective,expiry,'operator','overshoot-detector-policy-proof','{}'
  );

  BEGIN
    UPDATE company_overshoot_detector_policies SET name='mutated' WHERE id=policy;
    RAISE EXCEPTION 'append-only detector policy accepted an update';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;

  episode := company_record_resilience_episode_transition(
    company,'42000000-0000-0000-0000-000000000004','observe',0,'overshoot',
    transaction_timestamp(),jsonb_build_object(
      'schema','company_state_snapshot_envelope.v1','databaseSnapshot',pg_current_snapshot()::text,
      'sourceStreamHeads','[]'::jsonb
    ),NULL,NULL,ARRAY['human_review'],NULL,NULL,NULL,NULL,
    jsonb_build_object(
      'schema','company_overshoot_detector_observation.v1','detectorPolicyId',policy,
      'detectorPolicyVersion',1,'capacityDimension','human_review','used',41,'limit',40,
      'canConfirmEpisode',false,'changesExecution',false
    ),'company_overshoot_detector_reconciler','persistent approved evidence','detector-proof-observe'
  );
  IF episode->>'status'<>'observed' OR (episode->>'aggregate_version')::bigint<>1 THEN
    RAISE EXCEPTION 'detector evidence did not create exactly an observed v1 episode: %',episode;
  END IF;
  IF EXISTS(
    SELECT 1 FROM company_resilience_episode_events
     WHERE company_id=company AND to_status IN ('confirmed','resolved')
  ) THEN
    RAISE EXCEPTION 'evidence-only detector created a confirmation or resolution';
  END IF;
END
$proof$;

DO $grants$
BEGIN
  IF NOT has_table_privilege('hsm_company_readonly','company_overshoot_detector_policies','SELECT')
     OR has_table_privilege('hsm_company_readonly','company_overshoot_detector_policies','INSERT')
     OR NOT has_table_privilege('hsm_company_runtime','company_overshoot_detector_policies','INSERT')
     OR has_table_privilege('hsm_company_runtime','company_overshoot_detector_policies','UPDATE')
     OR NOT has_table_privilege('hsm_company_runtime','company_overshoot_detector_state','UPDATE') THEN
    RAISE EXCEPTION 'overshoot detector grants do not match the evidence-only contract';
  END IF;
END
$grants$;

ROLLBACK;
SQL

echo "overshoot detector schema proof: passed"
