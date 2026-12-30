#!/usr/bin/env bash
# Prove that what is COMMITTED *starts* — not merely that it compiles.
#
# Why this exists (bead hsm-nc6j's own closing note, and hsm-q9sc): compiling is
# necessary but not sufficient, and this repo has the receipts.
# hsm-head-does-not-compile-arity-igeo was fixed and verified — a clean worktree at
# the branch tip compiled, exit 0. A binary built from that same verified-compiling
# tree then REFUSED TO START against the live database, twice over:
#
#   - crates/company-os-core/src/database.rs fails closed on an unexpected role
#     membership, and the expectation update was uncommitted.
#   - the database carried migration 20260805130000, absent from that binary's
#     embedded set: "previously applied but is missing in the resolved migrations".
#
# A green compile gate passed the entire time the system was unrunnable, which is
# precisely the condition that caused the outage: the only working console was a
# working-tree artifact nobody could reconstruct.
#
#   scripts/check-committed-tree-starts.sh            # HEAD
#   scripts/check-committed-tree-starts.sh <rev>
#
# Run scripts/check-committed-tree-compiles.sh first — it fails in seconds on the
# cheap cases, where this one pays for a full binary link before learning anything.
#
# Needs a reachable PostgreSQL the connecting role may CREATE DATABASE on. In CI
# that is the pgvector/pgvector:pg16 service company-os.yml already runs.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

REV="${1:-HEAD}"
PG_BASE="${HSM_STARTUP_GATE_PG_BASE:-postgres://hsm:hsm@127.0.0.1:5432}"
TREE="$(git rev-parse "$REV^{tree}")"
LABEL="$REV ($(git rev-parse --short "$REV"))"

if [[ -n "${HSM_VERIFIED_CONSOLE:-}" ]]; then
  # On a failed-jobs rerun the producer's embedded migration path still
  # names the attempt that built the verified binary.
  WORK="$(GITHUB_RUN_ATTEMPT="${HSM_CONSOLE_BUILD_ATTEMPT:-$GITHUB_RUN_ATTEMPT}" bash "$ROOT/scripts/ci-committed-source.sh")"
else
  WORK="$(mktemp -d "${TMPDIR:-/tmp}/committed-starts-XXXXXX")"
fi
TARGET="${HSM_STARTUP_GATE_TARGET_DIR:-$WORK/target}"
SCRATCH_DB="hsm_startup_gate_$$_${RANDOM}"
SUFFIX="$$_${RANDOM}"
CAPABILITIES=(migration_owner runtime executor reconciler readonly)
CONSOLE_PID=""
BROWSER_PID=""

cleanup() {
  [[ -n "$CONSOLE_PID" ]] && kill "$CONSOLE_PID" 2>/dev/null && wait "$CONSOLE_PID" 2>/dev/null || true
  if [[ -n "$BROWSER_PID" ]]; then
    kill "$BROWSER_PID" 2>/dev/null || true
    wait "$BROWSER_PID" 2>/dev/null || true
  fi
  # Terminate stragglers before DROP, or it fails 55006 "is being accessed by
  # other users" and leaves the scratch database behind on every run.
  psql "$PG_BASE/postgres" -qAt -c \
    "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '$SCRATCH_DB'" \
    >/dev/null 2>&1 || true
  psql "$PG_BASE/postgres" -q -c "DROP DATABASE IF EXISTS $SCRATCH_DB" >/dev/null 2>&1 || true
  # Roles are cluster-global and survive DROP DATABASE, so a gate that only drops
  # the database leaks a LOGIN principal per run — and the validator refuses to
  # start once duplicates accumulate on a lane. Drop them after the database, or
  # DROP ROLE fails on objects still owned inside it.
  #
  # Names are rebuilt from CAPABILITIES/SUFFIX rather than collected as the lanes
  # are created: lane_url runs inside $( ), so anything it appends to an array
  # lives and dies in that subshell and cleanup would silently drop nothing.
  for cap in "${CAPABILITIES[@]}"; do
    psql "$PG_BASE/postgres" -q -c "DROP ROLE IF EXISTS gate_${cap}_login_${SUFFIX}" >/dev/null 2>&1 || true
  done
  rm -rf "$WORK"
}
trap cleanup EXIT

command -v psql >/dev/null || { echo "FAIL: psql is not on PATH"; exit 2; }
psql "$PG_BASE/postgres" -qAt -c 'SELECT 1' >/dev/null 2>&1 || {
  echo "FAIL: cannot reach PostgreSQL at ${PG_BASE%%:*}://…  (set HSM_STARTUP_GATE_PG_BASE)"; exit 2; }

echo "==> extracting $LABEL into a clean tree"
git archive "$TREE" | tar -x -C "$WORK"
# No .env is extracted — it is gitignored — so the gate cannot inherit a developer's
# credentials or, worse, their HSM_COMPANY_API_ALLOW_NO_AUTH=1. Every setting the
# binary sees below is one this script chose.

if [[ -n "${HSM_VERIFIED_CONSOLE:-}" ]]; then
  [[ "$GITHUB_SHA" == "$(git rev-parse "$REV")" && -x "$HSM_VERIFIED_CONSOLE" ]] || {
    echo "FAIL: missing committed console or revision mismatch" >&2
    exit 1
  }
  CONSOLE="$HSM_VERIFIED_CONSOLE"
else
  echo "==> building hsm_console from committed content"
  ( cd "$WORK" && CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_TARGET_DIR="$TARGET" \
      cargo build --bin hsm_console --quiet ) || {
    echo; echo "FAIL: $LABEL does not build. Run check-committed-tree-compiles.sh for the diagnosis."
    exit 1; }
  CONSOLE="$TARGET/debug/hsm_console"
fi

echo "==> provisioning capability roles and scratch database $SCRATCH_DB"

# ── Provision the five authority lanes ───────────────────────────────────────
# Startup rejects a missing executor, reconciliation or read-only URL, shared
# runtime credentials, and auto-migration without a separate migration URL. There
# is no single-URL mode: a runtime connection cannot execute executor-only
# procedures, so cloning it advertises a lane that is actually broken. Every
# connection also rejects a LOGIN that is INHERIT, superuser, create-role,
# create-database, replication or bypass-RLS.
#
# Capability roles are cluster-global and deliberately live OUTSIDE migrations —
# a transactional restore does not recreate them — so the gate creates any that
# are missing and reuses the rest. Its LOGIN principals are per-run and dropped
# on exit, so the gate never borrows an operator's credentials and never leaves
# one behind. Contract: docs/company-os/DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md.
GATE_PW="g$(head -c 18 /dev/urandom | od -An -tx1 | tr -d ' \n')"
adm() { psql "$PG_BASE/postgres" -q -v ON_ERROR_STOP=1 -c "$1"; }
admdb() { psql "$PG_BASE/$SCRATCH_DB" -q -v ON_ERROR_STOP=1 -c "$1"; }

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
# A fresh cluster lacks the broker principal expected by migration 20260719030000.
# Match the locked login in that migration without giving the migration lane
# CREATEROLE or changing an existing broker's password or memberships.
adm "DO \$\$ BEGIN
       IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_vcs_broker_login') THEN
         CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT $NOAUTH CONNECTION LIMIT 4 PASSWORD NULL;
         GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;
       END IF;
     END \$\$;"
# These four edges are the ONLY intentional admin/inherit/set edges in the graph.
# The validator hardcodes exactly this set (company-os-core database.rs) and fails
# closed on any extra or any missing one, so the options are spelled out rather
# than left to defaults — that mismatch is precisely the hsm-q9sc refusal-to-start.
adm "GRANT hsm_vcs_ledger_owner, hsm_vcs_ledger_client, hsm_vcs_broker, hsm_review_ledger_owner
     TO hsm_company_migration_owner WITH ADMIN OPTION, INHERIT TRUE, SET TRUE;"

# The migration owner owns the database, so it owns `public` through
# pg_database_owner. Migration 20260803200000 grants CREATE on that schema to
# hsm_review_ledger_owner, which only its owner may do.
psql "$PG_BASE/postgres" -q -v ON_ERROR_STOP=1 \
  -c "CREATE DATABASE $SCRATCH_DB OWNER hsm_company_migration_owner" >/dev/null

lane_url() { # capability -> a fresh NOINHERIT login principal bound to it
  local cap="$1" login="gate_${1}_login_${SUFFIX}"
  adm "CREATE ROLE $login LOGIN NOINHERIT $NOAUTH PASSWORD '$GATE_PW';" || return 1
  # Live LOGIN edges are non-delegable, non-inheriting and set-role-only. The
  # validator checks admin/inherit/set on every edge, so these are not defaults.
  adm "GRANT hsm_company_$cap TO $login WITH INHERIT FALSE, SET TRUE;" || return 1
  echo "postgres://$login:$GATE_PW@${PG_BASE#postgres://*@}/$SCRATCH_DB"
}
HSM_COMPANY_OS_MIGRATION_DATABASE_URL="$(lane_url migration_owner)"
HSM_COMPANY_OS_DATABASE_URL="$(lane_url runtime)"
HSM_COMPANY_OS_EXECUTOR_DATABASE_URL="$(lane_url executor)"
HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL="$(lane_url reconciler)"
HSM_COMPANY_OS_READ_ONLY_DATABASE_URL="$(lane_url readonly)"
export HSM_COMPANY_OS_MIGRATION_DATABASE_URL HSM_COMPANY_OS_DATABASE_URL
export HSM_COMPANY_OS_EXECUTOR_DATABASE_URL HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL
export HSM_COMPANY_OS_READ_ONLY_DATABASE_URL

admdb "GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;"
admdb "GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;"
admdb "CREATE EXTENSION IF NOT EXISTS vector;"
export HSM_COMPANY_OS_AUTO_MIGRATE=1
gate_token() { head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n'; }
HSM_COMPANY_API_BEARER_TOKEN="$(gate_token)"
HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN="$(gate_token)"
export HSM_COMPANY_API_BEARER_TOKEN HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN
export HSM_COMPANY_OS_PLATFORM_PRINCIPAL="startup-gate"
unset HSM_COMPANY_API_ALLOW_NO_AUTH HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH   # the bypass fails OPEN; never let it decide this gate
export HSMII_HOME="$WORK/.hsmii"

# The archive has no .git. Give only the two console invocations the checkout's
# refs and the archived working tree so both can verify SQL against origin/main.
SOURCE_GIT_DIR="$(git rev-parse --absolute-git-dir)"
unset HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS

# ── 1. Migrations apply to an empty database, and the role validator accepts ──
# This is the half that a compile gate can never reach. It fails on a migration
# the database has but the binary lacks, on a duplicate version, and on the
# fail-closed role-membership check whose expectation list lives in Rust.
echo "==> applying migrations from empty (--migrate-only)"
if ! MIGRATE_LOG="$( GIT_DIR="$SOURCE_GIT_DIR" GIT_WORK_TREE="$WORK" "$CONSOLE" --migrate-only 2>&1 )"; then
  echo; echo "FAIL: $LABEL cannot migrate a fresh database."
  echo "$MIGRATE_LOG" | tail -20 | sed 's/^/    /'
  exit 1
fi
echo "    migrations applied"

# ── 2. It actually boots and serves ──────────────────────────────────────────
port_free() { ! (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }
PORT=""
for _ in $(seq 1 40); do
  candidate=$(( 20000 + RANDOM % 20000 ))
  if port_free "$candidate"; then PORT="$candidate"; break; fi
done
[[ -n "$PORT" ]] || { echo "FAIL: no free port found"; exit 2; }

# Each worker lease includes a browser, even for a file-listing turn.
# Give only the disposable chat gate a real loopback Chromium service.
if [[ "${2:-}" == --console-admission && "${HSM_ADMISSION_CHAT_ONLY:-}" == 1 ]]; then
  [[ "${OLLAMA_URL:-}" == http://127.0.0.1:11434 && "${HSM_LLM_PROVIDER_ORDER:-}" == ollama &&
     "${HSM_AGENT_CHAT_PROVIDER:-}" == ollama && -n "${OLLAMA_MODEL:-}" ]] || exit 2
  browser_secret="$(gate_token)"
  (
    export BROWSERBASE_API_KEY="$browser_secret"
    unset NODE_OPTIONS HSM_COMPANY_API_BEARER_TOKEN HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN
    unset HSM_COMPANY_OS_DATABASE_URL HSM_COMPANY_OS_MIGRATION_DATABASE_URL
    unset HSM_COMPANY_OS_EXECUTOR_DATABASE_URL HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL
    unset HSM_COMPANY_OS_READ_ONLY_DATABASE_URL
    exec node "$ROOT/web/company-console/scripts/ci-browser-lease.mjs"
  ) >"$WORK/browser.url" &
  BROWSER_PID=$!
  for _ in $(seq 1 100); do
    kill -0 "$BROWSER_PID" 2>/dev/null || exit 1
    [[ -s "$WORK/browser.url" ]] && break
    sleep .1
  done
  read -r browser_url < "$WORK/browser.url"
  [[ "$browser_url" =~ ^http://127[.]0[.]0[.]1:[0-9]+/v1$ ]] || exit 1
fi

echo "==> booting hsm_console on 127.0.0.1:$PORT"
(
  if [[ -n "$BROWSER_PID" ]]; then
    # Match offline certification. Only this local model has no token fee.
    export HSM_BROWSER_PROVIDER=browserbase HSM_BROWSERBASE_API_BASE="$browser_url"
    export BROWSERBASE_API_KEY="$browser_secret"
    export OLLAMA_HOST="$OLLAMA_URL" HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD=0
    export HSM_AGENT_CHAT_MODEL="$OLLAMA_MODEL" HSM_WORKER_LLM_MODEL="$OLLAMA_MODEL"
    export DEFAULT_LLM_MODEL="$OLLAMA_MODEL"
    # Use the short native worker profile for the local CPU model. Keep the
    # mandatory operator rules, workspace tools and finalization evidence.
    export HSM_COMPANY_WORKER_RETRIEVAL_PLAYBOOK=0 HSM_COMPANY_WORKER_SUPERVISOR_PLAYBOOK=0
    export HSM_TOOL_PROMPT_CAP=11 HSM_OLLAMA_MAX_TOKENS=256 HSM_HERMES_MAX_TURNS=2
    # Keep the journal and run keys out of Next, Chromium and the tests.
    HSM_COMPANY_CREDENTIALS_KEY="base64:$(head -c 32 /dev/urandom | base64)"
    HSM_RUN_CAPABILITY_SIGNING_KEY="base64:$(head -c 32 /dev/urandom | base64)"
    export HSM_COMPANY_CREDENTIALS_KEY HSM_COMPANY_CREDENTIALS_KEY_ID=admission-chat
    export HSM_RUN_CAPABILITY_SIGNING_KEY
    # Mutating tools need separate checkpoint and receipt destinations.
    # Both are private to this console and removed with the admission tree.
    export HSM_HARNESS_CHECKPOINT_DIR="$HSMII_HOME/checkpoints"
    export HSM_HARNESS_TOOL_CHECKPOINT_DIR="$HSMII_HOME/tool-receipts"
    mkdir -p -m 700 "$HSM_HARNESS_CHECKPOINT_DIR" "$HSM_HARNESS_TOOL_CHECKPOINT_DIR"
  fi
  export GIT_DIR="$SOURCE_GIT_DIR" GIT_WORK_TREE="$WORK"
  exec "$CONSOLE" --port "$PORT"
) >"$WORK/console.log" 2>&1 &
CONSOLE_PID=$!

READY=0
for _ in $(seq 1 60); do
  if ! kill -0 "$CONSOLE_PID" 2>/dev/null; then
    echo; echo "FAIL: hsm_console exited during startup."
    tail -25 "$WORK/console.log" | sed 's/^/    /'
    exit 1
  fi
  if curl -fsS -m 2 "http://127.0.0.1:$PORT/health" >/dev/null 2>&1; then READY=1; break; fi
  sleep 1
done
[[ "$READY" == "1" ]] || {
  echo; echo "FAIL: hsm_console never became healthy within 60s."
  tail -25 "$WORK/console.log" | sed 's/^/    /'; exit 1; }
echo "    /health responded"

# ── 3. The bearer is actually enforced, not merely configured ────────────────
# hsm-cjq0 shipped a correct fix that was inert in practice because the bypass was
# on. Asserting only the happy path would have passed then too.
code() { curl -s -o /dev/null -w '%{http_code}' -m 5 "$@"; }
companies="http://127.0.0.1:$PORT/api/company/companies"
transport="Authorization: Bearer $HSM_COMPANY_API_BEARER_TOKEN"
principal="x-hsm-principal-token: $HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN"
expect_refusal() {
  local label="$1" status
  shift
  status="$(code "$@" "$companies")"
  case "$status" in
    401|403) echo "    $label read refused ($status)" ;;
    *) echo "FAIL: $label read returned $status, expected 401 or 403"; exit 1 ;;
  esac
}
expect_refusal unauthenticated
expect_refusal transport-only -H "$transport"
expect_refusal principal-only -H "$principal"
AUTHED="$(code -H "$transport" -H "$principal" "$companies")"
if [[ "$AUTHED" != "200" ]]; then
  echo; echo "FAIL: an authenticated read of /api/company/companies returned $AUTHED, expected 200."
  tail -25 "$WORK/console.log" | sed 's/^/    /'
  exit 1
fi
echo "    authenticated read served (200)"

# Keep the authenticated process, roles and migrated database alive for the
# browser proof. The EXIT trap owns teardown even when a test fails.
if [[ "${2:-}" == --console-admission ]]; then
  shift 2
  (( $# > 0 )) || { echo "Missing admission suite command" >&2; exit 2; }
  HSM_ADMISSION_API="http://127.0.0.1:$PORT" bash "$ROOT/scripts/ci-console-live-admission.sh" "$@" || {
    status=$?
    # Only the fixed refusal stage can leave the private console log.
    sed -E $'s/\033\\[[0-9;]*m//g' "$WORK/console.log" |
      grep -F 'native worker admission refused before execution_start' |
      grep -oE 'admission_stage="?[a-z_]+"?' | sort -u || true
    exit "$status"
  }
fi

echo
echo "OK: $LABEL migrates a fresh database, boots, and serves an authenticated read."
exit 0
