#!/usr/bin/env bash
# End-to-end smoke of the Beads outbox worker (hsm-r1bi) against a throwaway
# Company OS: a real hsm_console binary, a scratch database with per-run lane
# logins, a scratch Beads ledger, and the real worker script over HTTP.
#
#   HSM_SMOKE_CONSOLE_BINARY=/path/to/hsm_console \
#   HSM_SMOKE_PG_BASE=postgres://hsm:hsm@127.0.0.1:5499 \
#   bash scripts/beads-outbox-worker-smoke.sh
#
# It proves, with no person in the loop:
#   1. the worker opens an enrollment request with only the executor credential;
#   2. a throwaway owner device (scripts/lib/beads-outbox-smoke-device.mjs)
#      lists and approves it with a device-signed request;
#   3. the worker redeems once, claims a scratch bead behind --if-revision, and
#      the outbox operation settles `applied`;
#   4. after its access token is aged out, the worker renews it by single-use
#      rotation and closes the bead, which also settles `applied`;
#   5. the Beads projection sync (hsm-ym6r) runs as that same worker, with no
#      owner token: it gives a new bead a task and cancels it once the bead closes.
#
# It never touches the operating database (5432), the live API, or the real
# ledger: the cluster admin URL must not be 5432, and BEADS_DIR, HSMII_HOME and
# the identity file all point into a temporary work directory that is removed,
# with the scratch database and its login roles, on exit.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
CONSOLE="${HSM_SMOKE_CONSOLE_BINARY:?set HSM_SMOKE_CONSOLE_BINARY to an hsm_console built from this tree}"
PG_BASE="${HSM_SMOKE_PG_BASE:-postgres://hsm:hsm@127.0.0.1:5499}"
PSQL="${HSM_SMOKE_PSQL:-$(command -v psql || echo /opt/homebrew/opt/postgresql@16/bin/psql)}"
[[ -x "$CONSOLE" ]] || { echo "FAIL: $CONSOLE is not executable"; exit 2; }
[[ -x "$PSQL" ]] || { echo "FAIL: psql not found; set HSM_SMOKE_PSQL"; exit 2; }
[[ "$PG_BASE" != *":5432"* ]] || { echo "FAIL: refusing the operating cluster on 5432"; exit 2; }

SUFFIX="$(date +%s)_$RANDOM"
SCRATCH_DB="outbox_smoke_${SUFFIX}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/outbox-smoke.XXXXXX")"
CONSOLE_PID=""
LOGINS=()

adm() { "$PSQL" "$PG_BASE/postgres" -q -v ON_ERROR_STOP=1 -c "$1" >/dev/null; }
db() { "$PSQL" "$PG_BASE/$SCRATCH_DB" -q -At -v ON_ERROR_STOP=1 -c "$1"; }

cleanup() {
  local status=$?
  [[ -n "$CONSOLE_PID" ]] && kill "$CONSOLE_PID" 2>/dev/null && wait "$CONSOLE_PID" 2>/dev/null || true
  if (( status != 0 )) && [[ -f "$WORK/console.log" ]]; then
    echo "--- hsm_console log (tail) ---"; tail -25 "$WORK/console.log"
  fi
  "$PSQL" "$PG_BASE/postgres" -q -c "DROP DATABASE IF EXISTS $SCRATCH_DB WITH (FORCE)" >/dev/null 2>&1 || true
  for login in "${LOGINS[@]}"; do "$PSQL" "$PG_BASE/postgres" -q -c "DROP ROLE IF EXISTS $login" >/dev/null 2>&1 || true; done
  rm -rf "$WORK"
  exit "$status"
}
trap cleanup EXIT

step() { printf '==> %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*"; exit 1; }

# ── Throwaway Company OS: five lanes, migrate from empty, boot ───────────────
# Same contract as scripts/check-committed-tree-starts.sh: capability roles are
# reused, LOGIN principals are per-run, the migration owner owns the database.
step "provisioning scratch database $SCRATCH_DB"
NOAUTH="NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS"
for cap in migration_owner runtime executor reconciler readonly; do
  adm "DO \$\$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_$cap')
       THEN CREATE ROLE hsm_company_$cap NOLOGIN $NOAUTH; END IF; END \$\$;"
done
for r in hsm_vcs_ledger_owner hsm_vcs_ledger_client hsm_vcs_broker hsm_review_ledger_owner; do
  adm "DO \$\$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='$r')
       THEN CREATE ROLE $r NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT; END IF; END \$\$;"
done
adm "DO \$\$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin')
     THEN CREATE ROLE hsm_admin NOLOGIN BYPASSRLS; END IF; END \$\$;"
adm "DO \$\$ BEGIN
       IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_vcs_broker_login') THEN
         CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT $NOAUTH CONNECTION LIMIT 4 PASSWORD NULL;
         GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;
       END IF;
     END \$\$;"
adm "GRANT hsm_vcs_ledger_owner, hsm_vcs_ledger_client, hsm_vcs_broker, hsm_review_ledger_owner
     TO hsm_company_migration_owner WITH ADMIN OPTION, INHERIT TRUE, SET TRUE;"
adm "CREATE DATABASE $SCRATCH_DB OWNER hsm_company_migration_owner"
LANE_PW="s$(head -c 18 /dev/urandom | od -An -tx1 | tr -d ' \n')"
lane_url() {
  local login="smoke_${1}_${SUFFIX}"
  adm "CREATE ROLE $login LOGIN NOINHERIT $NOAUTH PASSWORD '$LANE_PW';"
  LOGINS+=("$login")
  adm "GRANT hsm_company_$1 TO $login WITH INHERIT FALSE, SET TRUE;"
  echo "postgres://$login:$LANE_PW@${PG_BASE#postgres://*@}/$SCRATCH_DB"
}
# Assigned one at a time (not through command substitution) so LOGINS records
# every role for cleanup.
lane_url migration_owner >"$WORK/lane"; export HSM_COMPANY_OS_MIGRATION_DATABASE_URL="$(cat "$WORK/lane")"
lane_url runtime >"$WORK/lane"; export HSM_COMPANY_OS_DATABASE_URL="$(cat "$WORK/lane")"
lane_url executor >"$WORK/lane"; export HSM_COMPANY_OS_EXECUTOR_DATABASE_URL="$(cat "$WORK/lane")"
lane_url reconciler >"$WORK/lane"; export HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL="$(cat "$WORK/lane")"
lane_url readonly >"$WORK/lane"; export HSM_COMPANY_OS_READ_ONLY_DATABASE_URL="$(cat "$WORK/lane")"
rm -f "$WORK/lane"
"$PSQL" "$PG_BASE/$SCRATCH_DB" -q -v ON_ERROR_STOP=1 -c "GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner; GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner; CREATE EXTENSION IF NOT EXISTS vector;" >/dev/null

export HSM_COMPANY_OS_AUTO_MIGRATE=1
export HSM_COMPANY_OS_IGNORE_ENV_FILES=1
export HSMII_HOME="$WORK/.hsmii"
export HSM_COMPANY_OS_AUTH_HOME="$WORK/.hsmii"
unset HSM_COMPANY_API_ALLOW_NO_AUTH HSM_BEADS_OUTBOX_EXECUTOR_PRINCIPAL_TOKEN
TRANSPORT="smoke-transport-$RANDOM$RANDOM"
EXECUTOR="smoke-executor-$RANDOM$RANDOM"
export HSM_COMPANY_API_BEARER_TOKEN="$TRANSPORT"

step "applying migrations from empty"
"$CONSOLE" --migrate-only >"$WORK/migrate.log" 2>&1 || { tail -20 "$WORK/migrate.log"; fail "migrations did not apply"; }

PORT=""
for _ in $(seq 1 40); do
  candidate=$(( 20000 + RANDOM % 20000 ))
  if ! (exec 3<>"/dev/tcp/127.0.0.1/$candidate") 2>/dev/null; then PORT="$candidate"; break; fi
done
[[ -n "$PORT" ]] || fail "no free port"
API="http://127.0.0.1:$PORT"

# The company comes from the runtime's own bootstrap, which returns its owner
# principal token. Start once without an executor binding to create it.
step "booting hsm_console on $API"
boot() {
  "$CONSOLE" --port "$PORT" >>"$WORK/console.log" 2>&1 &
  CONSOLE_PID=$!
  for _ in $(seq 1 120); do
    kill -0 "$CONSOLE_PID" 2>/dev/null || fail "hsm_console exited during startup"
    curl -fsS -m 2 "$API/health" >/dev/null 2>&1 && return 0
    sleep 0.5
  done
  fail "hsm_console never became healthy"
}
stop() { kill "$CONSOLE_PID" 2>/dev/null; wait "$CONSOLE_PID" 2>/dev/null || true; CONSOLE_PID=""; }
boot
curl -fsS -m 15 -X POST "$API/api/company/companies" -H "authorization: Bearer $TRANSPORT" \
  -H 'content-type: application/json' \
  -d "{\"slug\":\"outbox-smoke-$SUFFIX\",\"display_name\":\"Outbox smoke\",\"hsmii_home\":\"$WORK\"}" >"$WORK/company.json" \
  || fail "company bootstrap failed"
COMPANY="$(node -e 'const c=require(process.argv[1]);process.stdout.write(c.company.id)' "$WORK/company.json")"
OWNER_TOKEN="$(node -e 'const c=require(process.argv[1]);process.stdout.write(c.bootstrap?.governance?.principal_token??"")' "$WORK/company.json")"
[[ -n "$OWNER_TOKEN" ]] || fail "company bootstrap returned no owner principal token"
stop

export HSM_BEADS_OUTBOX_EXECUTOR_TOKEN="$EXECUTOR"
export HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID="$COMPANY"
boot

# ── Seed: a scratch bead linked to an open task, and a throwaway owner device ─
step "seeding company $COMPANY"
mkdir -p "$WORK/ledger"
( cd "$WORK/ledger" && br init --prefix smoke >/dev/null 2>&1 )
export BEADS_DIR="$WORK/ledger/.beads"
BEAD="$(cd "$WORK/ledger" && br create "outbox smoke bead" --silent 2>/dev/null)"
[[ -n "$BEAD" ]] || fail "could not create the scratch bead"
OWNER_AGENT="$(db "SELECT id FROM company_agents WHERE company_id='$COMPANY' AND lower(role)='owner' AND adapter_type IS NULL ORDER BY created_at LIMIT 1")"
TASK="$(db "INSERT INTO tasks(company_id,title,display_number) VALUES('$COMPANY','outbox smoke task',1) RETURNING id")"
# A claim needs company capacity: autonomy on, no kill switch (column defaults).
db "INSERT INTO company_autonomy_policies(company_id,updated_by) VALUES('$COMPANY','outbox-smoke') ON CONFLICT (company_id) DO NOTHING" >/dev/null
db "SELECT company_set_tenant_context('$COMPANY'); SELECT correlation_id FROM company_runtime_link_bead_to_task('$COMPANY','$BEAD','$TASK','smoke','owner')" >/dev/null
# Current bead evidence with every required gate passed, as the projection
# sync (scripts/sync-br-bv-company-os.mjs) records it; claims refuse without it.
RECEIPT="$(db "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES('$COMPANY','outbox-smoke','flywheel_bead_evidence_recorded','bead','$BEAD','{}','system') RETURNING id")"
db "INSERT INTO company_flywheel_bead_evidence(company_id,bead_id,task_id,snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id,canonical_status)
    VALUES('$COMPANY','$BEAD','$TASK',encode(sha256('outbox-smoke'::bytea),'hex'),now(),now()+interval '15 minutes',
           '{\"all_required_passed\":true,\"critical\":0}','{}','outbox-smoke','outbox-smoke','$RECEIPT','open')" >/dev/null
read -r DEVICE_PUBLIC DEVICE_THUMB < <(node scripts/lib/beads-outbox-smoke-device.mjs keygen "$WORK/device-key.json")
HUMAN="$(db "INSERT INTO human_identities(display_name) VALUES('Smoke Owner') RETURNING id")"
MEMBERSHIP="$(db "INSERT INTO company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES('$COMPANY','$HUMAN','owner','company_agent','$OWNER_AGENT') RETURNING id")"
DEVICE="$(db "INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES('$HUMAN','Smoke device','$DEVICE_PUBLIC','$DEVICE_THUMB') RETURNING id")"
db "INSERT INTO company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES('$COMPANY','$MEMBERSHIP','$DEVICE','company_agent','$OWNER_AGENT','owner_approval')" >/dev/null

owner_post() { # path body -> JSON, failing on HTTP errors
  curl -sS -m 15 -X POST "$API$1" -H "authorization: Bearer $TRANSPORT" -H 'content-type: application/json' \
    -H "x-hsm-principal-token: $OWNER_TOKEN" -H "x-hsm-principal-company-id: $COMPANY" -d "$2" -w '\n%{http_code}'
}
prepare() { # operation [run_id]; claims must come through the governed claim-offer route
  local path body
  if [[ "$1" == "claim" ]]; then
    path="/api/company/companies/$COMPANY/flywheel/claim-offers"
    body="{\"bead_id\":\"$BEAD\",\"task_id\":\"$TASK\",\"idempotency_key\":\"smoke-claim-$SUFFIX\"}"
  else
    path="/api/company/companies/$COMPANY/beads/outbox/prepare"
    body="{\"bead_id\":\"$BEAD\",\"task_id\":\"$TASK\",\"operation\":\"$1\",\"idempotency_key\":\"smoke-$1-$SUFFIX\",\"run_id\":\"$2\"}"
  fi
  local response; response="$(owner_post "$path" "$body")"
  [[ "$(tail -1 <<<"$response")" =~ ^20 ]] || fail "prepare $1 refused: $response"
}

# ── The worker, exactly as the launcher runs it, pointed at the scratch world ─
worker() {
  HSM_COMPANY_ID="$COMPANY" HSM_CONSOLE_URL="$API" HSM_BR_BV_BINDING_FILE="$WORK/no-binding" \
    HSM_BEADS_OUTBOX_WORKER_IDENTITY_FILE="$WORK/identity/$COMPANY.json" \
    HSM_BEADS_OUTBOX_WORKER_HOST_LABEL="smoke-host" \
    node scripts/company-os-beads-outbox-worker.mjs --once 2>>"$WORK/worker.log"
}
outcomes() { node -e 'const r=JSON.parse(require("fs").readFileSync(0,"utf8")).results;process.stdout.write(r.map((x)=>x.outcome).join(","))'; }
op_status() { db "SELECT status FROM company_bead_outbox_operations WHERE company_id='$COMPANY' AND operation='$1' ORDER BY created_at DESC LIMIT 1"; }
bead_field() { (cd "$WORK/ledger" && br show "$BEAD" --json 2>/dev/null) | node -e "const i=JSON.parse(require('fs').readFileSync(0,'utf8'))[0];process.stdout.write(String(i['$1']??''))"; }

step "claim prepared for $BEAD; first worker pass must ask for enrollment"
prepare claim
first="$(worker | outcomes)"
[[ "$first" == "enrollment_pending" ]] || fail "expected enrollment_pending, got '$first'"
grep -q "enrollment required. Approve code" "$WORK/worker.log" || fail "worker did not print an approval code"

step "throwaway owner device approves the request"
node scripts/lib/beads-outbox-smoke-device.mjs approve-pending "$API" "$COMPANY" "$DEVICE" "$WORK/device-key.json" "$TRANSPORT" >"$WORK/approve.json" \
  || fail "approval refused: $(cat "$WORK/approve.json")"

step "second worker pass: redeem, claim behind --if-revision"
second="$(worker | outcomes)"
[[ "$second" == "applied" ]] || fail "expected the claim to be applied, got '$second' ($(tail -3 "$WORK/worker.log"))"
[[ "$(op_status claim)" == "applied" ]] || fail "claim operation is $(op_status claim)"
[[ "$(bead_field status)" == "in_progress" ]] || fail "bead status is $(bead_field status)"
PRINCIPAL="$(node -e 'const s=require(process.argv[1]);process.stdout.write(s.credentials.principal)' "$WORK/identity/$COMPANY.json")"
[[ "$PRINCIPAL" == beads-outbox-worker-* ]] || fail "unexpected worker principal $PRINCIPAL"
[[ "$(db "SELECT count(*) FROM company_delegations WHERE company_id='$COMPANY' AND grantee='$PRINCIPAL'")" == "0" ]] \
  || fail "the worker holds delegations"

step "stage a successful correlated run and prepare the close"
RUN="$(db "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES('$COMPANY','$TASK','settlement_pending','smoke') RETURNING id")"
db "SELECT company_set_tenant_context('$COMPANY'); SELECT company_runtime_stamp_linked_successes('$COMPANY','$TASK','$RUN','owner')" >/dev/null
db "INSERT INTO task_run_snapshots(task_id,company_id,run_status,finished_at,run_id) VALUES('$TASK','$COMPANY','settlement_pending',NULL,'$RUN')" >/dev/null
db "UPDATE tasks SET state='close_pending',terminal_run_id='$RUN' WHERE id='$TASK'" >/dev/null
prepare close "$RUN"

step "age the access token out; third worker pass must renew it and close"
node -e '
  const fs=require("fs"),p=process.argv[1],s=JSON.parse(fs.readFileSync(p,"utf8"));
  s.credentials.access_expires_at=new Date(Date.now()-60000).toISOString();
  fs.writeFileSync(p,JSON.stringify(s),{mode:0o600});' "$WORK/identity/$COMPANY.json"
before_refresh="$(node -e 'process.stdout.write(require(process.argv[1]).credentials.refresh_token)' "$WORK/identity/$COMPANY.json")"
third="$(worker | outcomes)"
[[ "$third" == "applied" ]] || fail "expected the close to be applied, got '$third' ($(tail -3 "$WORK/worker.log"))"
after_refresh="$(node -e 'process.stdout.write(require(process.argv[1]).credentials.refresh_token)' "$WORK/identity/$COMPANY.json")"
[[ "$before_refresh" != "$after_refresh" ]] || fail "the refresh token was not rotated"
[[ "$(op_status close)" == "applied" ]] || fail "close operation is $(op_status close)"
[[ "$(bead_field status)" == "closed" ]] || fail "bead status is $(bead_field status)"

step "projection sync as the same worker: a new bead gets a task, a closed one loses it"
db "INSERT INTO company_agents(company_id,name,role,status) VALUES('$COMPANY','codex','engineer','active') ON CONFLICT DO NOTHING" >/dev/null
project() {
  env -u HSM_PRINCIPAL_TOKEN HSM_COMPANY_ID="$COMPANY" HSM_CONSOLE_URL="$API" HSM_BR_BV_BINDING_FILE="$WORK/no-binding" \
    HSM_BEADS_OUTBOX_WORKER_IDENTITY_FILE="$WORK/identity/$COMPANY.json" HSM_COMPANY_OS_WORKSPACE_ROOT="$WORK" \
    node scripts/sync-br-bv-company-os.mjs >>"$WORK/sync.log" 2>&1 || fail "projection sync: $(tail -3 "$WORK/sync.log")"
}
projected_state() { db "SELECT string_agg(state, ',') FROM tasks WHERE company_id='$COMPANY' AND title LIKE '$PROJECTED: %'"; }
health() { curl -fsS -m 5 "$API/api/company/companies/$COMPANY/flywheel/projection-health" -H "authorization: Bearer $TRANSPORT" | node -e 'process.stdout.write(JSON.parse(require("fs").readFileSync(0,"utf8")).status)'; }
PROJECTED="$(node scripts/br-governed.mjs create "projected smoke bead" --silent 2>>"$WORK/worker.log")"
[[ -n "$PROJECTED" ]] || fail "could not create the projected bead"
project; project
[[ "$(projected_state)" == "open" ]] || fail "expected one open task for $PROJECTED, got '$(projected_state)'"
node scripts/br-governed.mjs close "$PROJECTED" --reason "smoke" >>"$WORK/worker.log" 2>&1 || fail "could not close $PROJECTED"
project
[[ "$(projected_state)" == "cancelled" ]] || fail "expected a cancelled task, got '$(projected_state)'"
[[ "$(health)" == "healthy" ]] || fail "projection health is $(health)"

echo
echo "PASS: outbox worker enrolled as $PRINCIPAL (zero delegations), approved by a device-signed owner,"
echo "      claimed and closed $BEAD with both operations applied, and renewed its access by rotation."
echo "      The projection sync used the same identity for $PROJECTED, with no owner token."
