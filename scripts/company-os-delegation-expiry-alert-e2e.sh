#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready createdb psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done

WORK="$(mktemp -d /private/tmp/hsm-delegation-expiry-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
LOG="$WORK/postgres.log"
PORT="${HSM_DELEGATION_EXPIRY_TEST_PG_PORT:-$((55000 + RANDOM % 5000))}"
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
"$PG_BIN/createdb" -h 127.0.0.1 -p "$PORT" hsm_delegation_expiry_e2e

export PATH="$PG_BIN:$PATH"
export COMPANY_OS_SUPERUSER_URL="postgres://127.0.0.1:$PORT/hsm_delegation_expiry_e2e"
export COMPANY_OS_MIGRATION_PASSWORD="migration-fixture-password"
export COMPANY_OS_RUNTIME_PASSWORD="runtime-fixture-password"
export COMPANY_OS_EXECUTOR_PASSWORD="executor-fixture-password"
export COMPANY_OS_RECONCILER_PASSWORD="reconciler-fixture-password"
export COMPANY_OS_READONLY_PASSWORD="readonly-fixture-password"
export COMPANY_OS_HUMAN_EXCHANGE_PASSWORD="human-exchange-fixture-password"
export COMPANY_OS_VCS_BROKER_PASSWORD="vcs-fixture-password"
bash "$ROOT/infrastructure/docker/postgres-init/10-company-os-roles.sh" >/dev/null

MIGRATION_URL="postgres://company_migration_login:${COMPANY_OS_MIGRATION_PASSWORD}@127.0.0.1:$PORT/hsm_delegation_expiry_e2e"
for migration in "$ROOT"/migrations/*.sql; do
  "$PG_BIN/psql" "$MIGRATION_URL" -v ON_ERROR_STOP=1 -X -q \
    -c "SET ROLE hsm_company_migration_owner" -f "$migration" >/dev/null
done

"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -v ON_ERROR_STOP=1 -X -q <<'SQL'
BEGIN;

INSERT INTO companies(id, slug, display_name) VALUES
  ('31000000-0000-0000-0000-000000000001', 'expiry-alert-a', 'Expiry Alert A'),
  ('31000000-0000-0000-0000-000000000002', 'expiry-alert-b', 'Expiry Alert B');

SELECT company_agent_seed_owner('31000000-0000-0000-0000-000000000001', 'owner-a');
SELECT company_agent_seed_owner('31000000-0000-0000-0000-000000000002', 'owner-b');
INSERT INTO company_agents(id, company_id, name, role, reports_to) VALUES
  ('31000000-0000-0000-0000-000000000012', '31000000-0000-0000-0000-000000000001', 'manager-a', 'worker', (SELECT id FROM company_agents WHERE company_id='31000000-0000-0000-0000-000000000001' AND name='owner-a')),
  ('31000000-0000-0000-0000-000000000013', '31000000-0000-0000-0000-000000000001', 'worker-a', 'worker', '31000000-0000-0000-0000-000000000012');

-- One live root/child chain and one already-revoked root/child chain.
INSERT INTO company_delegations(
  id, company_id, grantor, grantee, action_scope, status, expires_at,
  grantor_kind, grantor_id, grantee_kind, grantee_id, depth, redelegable,
  parent_delegation_id
) VALUES
  ('31000000-0000-0000-0000-000000000101', '31000000-0000-0000-0000-000000000001', 'owner-a', 'manager-a', 'work_packages:daemon', 'active', now()+interval '1 hour', 'company_agent', (SELECT id FROM company_agents WHERE company_id='31000000-0000-0000-0000-000000000001' AND name='owner-a'), 'company_agent', '31000000-0000-0000-0000-000000000012', 0, true, NULL),
  ('31000000-0000-0000-0000-000000000102', '31000000-0000-0000-0000-000000000001', 'manager-a', 'worker-a', 'work_packages:daemon', 'active', now()+interval '30 minutes', 'company_agent', '31000000-0000-0000-0000-000000000012', 'company_agent', '31000000-0000-0000-0000-000000000013', 1, false, '31000000-0000-0000-0000-000000000101'),
  ('31000000-0000-0000-0000-000000000103', '31000000-0000-0000-0000-000000000001', 'owner-a', 'manager-a', 'work_packages:review', 'active', now()+interval '1 hour', 'company_agent', (SELECT id FROM company_agents WHERE company_id='31000000-0000-0000-0000-000000000001' AND name='owner-a'), 'company_agent', '31000000-0000-0000-0000-000000000012', 0, true, NULL),
  ('31000000-0000-0000-0000-000000000104', '31000000-0000-0000-0000-000000000001', 'manager-a', 'worker-a', 'work_packages:review', 'active', now()+interval '30 minutes', 'company_agent', '31000000-0000-0000-0000-000000000012', 'company_agent', '31000000-0000-0000-0000-000000000013', 1, false, '31000000-0000-0000-0000-000000000103');

SELECT company_delegation_revoke(
  '31000000-0000-0000-0000-000000000001',
  '31000000-0000-0000-0000-000000000103',
  'owner-a', 'parent revoked before alert sweep'
);

-- The first sweep must emit exactly the live root and live child, not the
-- orphaned child whose parent was revoked. The second sweep is idempotent.
DO $proof$
DECLARE first_emitted BIGINT; second_emitted BIGINT; alert_count BIGINT; receipt_count BIGINT;
BEGIN
  first_emitted := company_delegation_expiry_alert_sweep('31000000-0000-0000-0000-000000000001');
  second_emitted := company_delegation_expiry_alert_sweep('31000000-0000-0000-0000-000000000001');
  SELECT count(*) INTO alert_count FROM company_delegation_expiry_alerts
   WHERE company_id='31000000-0000-0000-0000-000000000001';
  SELECT count(*) INTO receipt_count FROM governance_events_stored
   WHERE company_id='31000000-0000-0000-0000-000000000001'
     AND action='company_delegation_expiry_alert';
  IF first_emitted <> 2 OR second_emitted <> 0 OR alert_count <> 2 OR receipt_count <> 2 THEN
    RAISE EXCEPTION 'expiry proof mismatch: first %, second %, alerts %, receipts %', first_emitted, second_emitted, alert_count, receipt_count;
  END IF;
  IF EXISTS (SELECT 1 FROM company_delegation_expiry_alerts WHERE delegation_id='31000000-0000-0000-0000-000000000104') THEN
    RAISE EXCEPTION 'revoked parent incorrectly produced an actionable child alert';
  END IF;
END
$proof$;

-- Tenant B has no alerts and the alert rows carry the canonical tenant id.
DO $tenant$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM company_delegation_expiry_alerts WHERE company_id='31000000-0000-0000-0000-000000000001') THEN
    RAISE EXCEPTION 'tenant A alert rows missing';
  END IF;
  IF EXISTS (SELECT 1 FROM company_delegation_expiry_alerts WHERE company_id='31000000-0000-0000-0000-000000000002') THEN
    RAISE EXCEPTION 'tenant B unexpectedly received tenant A alerts';
  END IF;
END
$tenant$;

COMMIT;

SELECT json_build_object(
  'schema', 'hsm.company_os.delegation_expiry_alert.e2e.v1',
  'tenant_a_first_sweep', 2,
  'tenant_a_repeat_sweep', 0,
  'tenant_a_alerts', 2,
  'tenant_a_governance_receipts', 2,
  'tenant_b_alerts', 0,
  'revoked_parent_suppressed', true,
  'idempotent', true
) AS expiry_alert_e2e_proof;
SQL

RUNTIME_URL="postgres://company_runtime_login:${COMPANY_OS_RUNTIME_PASSWORD}@127.0.0.1:$PORT/hsm_delegation_expiry_e2e"
RUNTIME_ROWS="$($PG_BIN/psql "$RUNTIME_URL" -v ON_ERROR_STOP=1 -X -At <<'SQL'
BEGIN;
SET ROLE hsm_company_runtime;
SELECT company_set_tenant_context('31000000-0000-0000-0000-000000000001');
SELECT count(*) FROM company_delegation_expiry_alerts;
COMMIT;
SQL
)"
[[ "$(printf '%s\n' "$RUNTIME_ROWS" | rg -x '2' | tail -n 1)" == "2" ]] || { echo "runtime tenant readback was not 2: $RUNTIME_ROWS" >&2; exit 1; }

if $PG_BIN/psql "$RUNTIME_URL" -v ON_ERROR_STOP=1 -X -q <<'SQL' >/dev/null 2>&1; then
BEGIN;
SET ROLE hsm_company_runtime;
SELECT company_set_tenant_context('31000000-0000-0000-0000-000000000001');
UPDATE company_delegation_expiry_alerts SET remaining_seconds=0;
ROLLBACK;
SQL
  echo "runtime UPDATE unexpectedly succeeded" >&2
  exit 1
fi

echo "delegation expiry alert e2e: PASS (isolated PostgreSQL cluster)"
