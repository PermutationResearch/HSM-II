#!/usr/bin/env bash
# Disposable-cluster proof for Company OS role separation, terminal receipts,
# backup/restore, and the explicitly documented owner-rewrite residual.
set -euo pipefail

# macOS: without a pinned locale the postmaster dies during startup with
#   FATAL: postmaster became multithreaded during startup
#   HINT:  Set the LC_ALL environment variable to a valid locale.
# because libc's locale resolution spawns a thread before Postgres forks, and
# Postgres refuses to run multithreaded. Every cluster this script creates uses
# initdb --no-locale (C collation), so pinning LC_ALL=C matches them exactly
# rather than imposing a second, conflicting collation. Without this the whole
# proof exits at its first `pg_ctl ... start` with only "could not start server"
# on stdout, which reads as an environment problem rather than the one-variable
# fix it is — and the tbh.1.2.3 acceptance clause that requires rerunning this
# proof cannot be satisfied at all.
export LC_ALL=C

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
PG_BIN="${HSM_TEST_POSTGRES_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for executable in initdb pg_ctl createdb psql pg_dump dropdb; do
  if [[ ! -x "${PG_BIN}/${executable}" ]]; then
    echo "error: ${PG_BIN}/${executable} is required" >&2
    exit 1
  fi
done

TEST_ROOT="$(mktemp -d /private/tmp/hsm-ledger-roles.XXXXXX)"
DATA_DIR="${TEST_ROOT}/data"
SOCKET_DIR="${TEST_ROOT}/socket"
LOG_FILE="${TEST_ROOT}/postgres.log"
RESTORE_DATA_DIR="${TEST_ROOT}/restore-data"
RESTORE_SOCKET_DIR="${TEST_ROOT}/restore-socket"
RESTORE_LOG_FILE="${TEST_ROOT}/restore-postgres.log"
ROLLBACK_DATA_DIR="${TEST_ROOT}/rollback-data"
ROLLBACK_SOCKET_DIR="${TEST_ROOT}/rollback-socket"
ROLLBACK_LOG_FILE="${TEST_ROOT}/rollback-postgres.log"
PRE_ROLLOUT_BACKUP_FILE="${TEST_ROOT}/pre-rollout.sql"
POST_MIGRATION_BACKUP_FILE="${TEST_ROOT}/post-migration.sql"
OLD_SOURCE_ARCHIVE="${TEST_ROOT}/previous-source.tar"
OLD_SOURCE_DIR="${TEST_ROOT}/previous-source"
OLD_MIGRATOR="${TEST_ROOT}/hsm-company-os-migrate.previous"
OLD_CONSOLE="${TEST_ROOT}/hsm-console.previous"
RUNTIME_LOG="${TEST_ROOT}/hsm-console.log"
ROLLBACK_RUNTIME_LOG="${TEST_ROOT}/hsm-console.previous.log"
ROLE_VALIDATION_LOG="${TEST_ROOT}/unsafe-role-validation.log"
FEEDBACK_RESPONSE_FILE="${TEST_ROOT}/feedback-response.json"
TERMINAL_FAILURE_RESPONSE_FILE="${TEST_ROOT}/terminal-failure-response.json"
PROMOTION_FEEDBACK_RESPONSE_FILE="${TEST_ROOT}/promotion-feedback-response.json"
PROMOTION_RESPONSE_FILE="${TEST_ROOT}/promotion-response.json"
FEEDBACK_RACE_FIRST_LOG="${TEST_ROOT}/feedback-race-first.log"
FEEDBACK_RACE_SECOND_LOG="${TEST_ROOT}/feedback-race-second.log"
RUNTIME_AUTH_ERROR_FILE="${TEST_ROOT}/runtime-auth.error.log"
RUNTIME_PID=""
RUNTIME_PORT="${HSM_LEDGER_ROLE_SMOKE_PORT:-48947}"
RUNTIME_WAIT_ATTEMPTS="${HSM_LEDGER_ROLE_RUNTIME_WAIT_ATTEMPTS:-300}"
TRANSPORT_BEARER="${HSM_LEDGER_ROLE_TRANSPORT_BEARER:-role-proof-transport-bearer}"
ROLE_MIGRATION_PATH="migrations/20260728010000__company_ledger_roles_and_terminal_receipts.sql"
mkdir -p "${SOCKET_DIR}" "${RESTORE_SOCKET_DIR}" "${ROLLBACK_SOCKET_DIR}" "${OLD_SOURCE_DIR}"

cleanup() {
  if [[ -n "${RUNTIME_PID}" ]]; then
    kill "${RUNTIME_PID}" >/dev/null 2>&1 || true
    wait "${RUNTIME_PID}" >/dev/null 2>&1 || true
  fi
  if [[ -f "${DATA_DIR}/postmaster.pid" ]]; then
    "${PG_BIN}/pg_ctl" -D "${DATA_DIR}" -m fast -w stop >/dev/null 2>&1 || true
  fi
  if [[ -f "${RESTORE_DATA_DIR}/postmaster.pid" ]]; then
    "${PG_BIN}/pg_ctl" -D "${RESTORE_DATA_DIR}" -m fast -w stop >/dev/null 2>&1 || true
  fi
  if [[ -f "${ROLLBACK_DATA_DIR}/postmaster.pid" ]]; then
    "${PG_BIN}/pg_ctl" -D "${ROLLBACK_DATA_DIR}" -m fast -w stop >/dev/null 2>&1 || true
  fi
  if [[ "${HSM_LEDGER_ROLE_KEEP_ROOT:-0}" == "1" ]]; then
    echo "role-proof-test-root=${TEST_ROOT}" >&2
  else
    rm -rf "${TEST_ROOT}"
  fi
}
trap cleanup EXIT

"${PG_BIN}/initdb" -D "${DATA_DIR}" -A trust --no-locale \
  -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix >/dev/null
"${PG_BIN}/pg_ctl" -D "${DATA_DIR}" -l "${LOG_FILE}" \
  -o "-k ${SOCKET_DIR} -h ''" -w start >/dev/null
"${PG_BIN}/createdb" -h "${SOCKET_DIR}" role_proof

# Capability roles are cluster-global and therefore provisioned outside the
# transactional SQLx migration.  LOGIN principals are NOINHERIT and each has
# exactly one direct Company OS capability membership.
"${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -v ON_ERROR_STOP=1 <<'SQL' >/dev/null
CREATE ROLE hsm_company_migration_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_runtime NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_executor NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_reconciler NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_readonly NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_human_exchange NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
-- The startup validator checks the complete migration-owner capability graph
-- before it can apply migrations. Review delivery is a later schema migration,
-- but its owner role is therefore a cluster-bootstrap prerequisite just like
-- the VCS owner roles below.
CREATE ROLE hsm_review_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_migration_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_runtime_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_executor_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_reconciler_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_readonly_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_human_exchange_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
GRANT hsm_company_migration_owner TO hsm_migration_probe WITH INHERIT FALSE, SET TRUE;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;
GRANT hsm_review_ledger_owner TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;
GRANT hsm_company_runtime TO hsm_runtime_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_executor TO hsm_executor_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_reconciler TO hsm_reconciler_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_readonly TO hsm_readonly_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_human_exchange TO hsm_human_exchange_probe WITH INHERIT FALSE, SET TRUE;
-- Earlier VCS migrations predate the Company OS owner split. Preprovision
-- their cluster roles so the safe migration LOGIN never needs CREATEROLE.
CREATE ROLE hsm_admin NOLOGIN BYPASSRLS;
CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD NULL;
GRANT hsm_vcs_ledger_owner,hsm_vcs_ledger_client,hsm_vcs_broker TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;
CREATE EXTENSION IF NOT EXISTS vector;
-- Simulate pre-cutover objects owned by the former shared migration LOGIN.
-- Pool bootstrap must transfer them to the NOLOGIN migration owner before
-- applying the new role migration.
CREATE TABLE company_legacy_role_upgrade_probe(id integer PRIMARY KEY);
ALTER TABLE company_legacy_role_upgrade_probe OWNER TO hsm_migration_probe;
CREATE FUNCTION company_legacy_role_upgrade_probe_fn() RETURNS integer
LANGUAGE sql IMMUTABLE AS 'SELECT 1';
ALTER FUNCTION company_legacy_role_upgrade_probe_fn() OWNER TO hsm_migration_probe;
-- Temporary legacy authority needed only to reproduce the former shared
-- migration LOGIN. It is revoked before the role-separated migrator connects.
GRANT hsm_vcs_ledger_owner,hsm_vcs_ledger_client,hsm_vcs_broker
  TO hsm_migration_probe WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_migration_probe;
SQL

MIGRATION_URL="postgresql://hsm_migration_probe@localhost/role_proof?host=${SOCKET_DIR}"

# Before the role migration is committed, HEAD is the pre-cutover tree. After
# it lands, use the parent of the exact migration-introduction commit rather
# than HEAD^: later Gate 6/7 commits must not silently move the rollback source
# forward across the cutover boundary.
PREVIOUS_SOURCE_REF="${HSM_LEDGER_ROLE_PREVIOUS_REF:-}"
if [[ -z "${PREVIOUS_SOURCE_REF}" ]]; then
  ROLE_MIGRATION_COMMIT="$(git -C "${ROOT_DIR}" log --diff-filter=A --format=%H --max-count=1 HEAD -- "${ROLE_MIGRATION_PATH}")"
  if [[ -n "${ROLE_MIGRATION_COMMIT}" ]]; then
    PREVIOUS_SOURCE_REF="${ROLE_MIGRATION_COMMIT}^"
  else
    PREVIOUS_SOURCE_REF="HEAD"
  fi
fi
if ! git -C "${ROOT_DIR}" rev-parse --verify --quiet "${PREVIOUS_SOURCE_REF}^{commit}" >/dev/null; then
  echo "error: previous source ref ${PREVIOUS_SOURCE_REF} does not resolve to a commit" >&2
  exit 1
fi
if git -C "${ROOT_DIR}" cat-file -e "${PREVIOUS_SOURCE_REF}:${ROLE_MIGRATION_PATH}" 2>/dev/null; then
  echo "error: previous source ref ${PREVIOUS_SOURCE_REF} already contains ${ROLE_MIGRATION_PATH}" >&2
  exit 1
fi

# Build the exact pre-cutover binary/schema, migrate the source database with
# the former shared LOGIN, and take the rollback backup before the new
# migration is visible.  A prior proof run may retain byte-identical binaries;
# reusing them avoids rebuilding the whole Rust workspace when the shared
# Cargo target is occupied or the host is under disk pressure.
PREBUILT_OLD_MIGRATOR="${HSM_LEDGER_ROLE_OLD_MIGRATOR:-}"
PREBUILT_OLD_CONSOLE="${HSM_LEDGER_ROLE_OLD_CONSOLE:-}"
if [[ -n "${PREBUILT_OLD_MIGRATOR}" || -n "${PREBUILT_OLD_CONSOLE}" ]]; then
  if [[ ! -x "${PREBUILT_OLD_MIGRATOR}" || ! -x "${PREBUILT_OLD_CONSOLE}" ]]; then
    echo "error: both HSM_LEDGER_ROLE_OLD_MIGRATOR and HSM_LEDGER_ROLE_OLD_CONSOLE must be executable" >&2
    exit 1
  fi
  cp "${PREBUILT_OLD_MIGRATOR}" "${OLD_MIGRATOR}"
  cp "${PREBUILT_OLD_CONSOLE}" "${OLD_CONSOLE}"
else
  git -C "${ROOT_DIR}" archive --format=tar --output="${OLD_SOURCE_ARCHIVE}" "${PREVIOUS_SOURCE_REF}"
  tar -xf "${OLD_SOURCE_ARCHIVE}" -C "${OLD_SOURCE_DIR}"
  RUSTC_WRAPPER= CARGO_TARGET_DIR="${ROOT_DIR}/target" cargo build --quiet \
    --manifest-path "${OLD_SOURCE_DIR}/Cargo.toml" \
    --bin hsm_company_os_migrate --bin hsm_console
  cp "${ROOT_DIR}/target/debug/hsm_company_os_migrate" "${OLD_MIGRATOR}"
  cp "${ROOT_DIR}/target/debug/hsm_console" "${OLD_CONSOLE}"
fi
HSM_COMPANY_OS_DATABASE_URL="${MIGRATION_URL}" "${OLD_MIGRATOR}"
"${PG_BIN}/pg_dump" -h "${SOCKET_DIR}" -d role_proof \
  -f "${PRE_ROLLOUT_BACKUP_FILE}"

# Remove the former LOGIN's temporary direct authority. The current connection
# validator must see exactly one direct Company OS capability plus the three
# intentional VCS edges inherited through the migration-owner role.
"${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -v ON_ERROR_STOP=1 <<'SQL' >/dev/null
REVOKE hsm_vcs_ledger_owner,hsm_vcs_ledger_client,hsm_vcs_broker FROM hsm_migration_probe CASCADE;
REVOKE USAGE, CREATE ON SCHEMA public FROM hsm_migration_probe;
GRANT hsm_vcs_ledger_owner,hsm_vcs_ledger_client,hsm_vcs_broker TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;
SQL

CURRENT_MIGRATOR="${HSM_LEDGER_ROLE_MIGRATOR:-${ROOT_DIR}/target/debug/hsm_company_os_migrate}"
if [[ ! -x "${CURRENT_MIGRATOR}" ]]; then
  echo "error: current migrator is not executable: ${CURRENT_MIGRATOR}" >&2
  exit 1
fi
HSM_COMPANY_OS_MIGRATION_DATABASE_URL="${MIGRATION_URL}" \
  HSM_COMPANY_OS_DATABASE_URL="${MIGRATION_URL}" \
  "${CURRENT_MIGRATOR}"

# Exact membership names are insufficient: an unexpected ADMIN option would
# let the LOGIN delegate migration authority after RESET ROLE. Startup must
# reject the option tuple before running migrations.
"${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -v ON_ERROR_STOP=1 \
  -c "GRANT hsm_company_migration_owner TO hsm_migration_probe WITH ADMIN TRUE, INHERIT FALSE, SET TRUE" >/dev/null
if HSM_COMPANY_OS_MIGRATION_DATABASE_URL="${MIGRATION_URL}" \
  HSM_COMPANY_OS_DATABASE_URL="${MIGRATION_URL}" \
  "${CURRENT_MIGRATOR}" >"${ROLE_VALIDATION_LOG}" 2>&1; then
  echo "error: migration LOGIN with delegable capability authority passed startup validation" >&2
  exit 1
fi
if ! grep -q "admin=t" "${ROLE_VALIDATION_LOG}"; then
  echo "error: unsafe membership-option refusal was not explicit" >&2
  tail -n 40 "${ROLE_VALIDATION_LOG}" >&2 || true
  exit 1
fi
"${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -v ON_ERROR_STOP=1 \
  -c "REVOKE ADMIN OPTION FOR hsm_company_migration_owner FROM hsm_migration_probe" >/dev/null

LEGACY_OWNER_TRANSFERRED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT (SELECT tableowner='hsm_company_migration_owner' FROM pg_tables WHERE schemaname='public' AND tablename='company_legacy_role_upgrade_probe') AND (SELECT pg_get_userbyid(proowner)='hsm_company_migration_owner' FROM pg_proc WHERE proname='company_legacy_role_upgrade_probe_fn')")"
if [[ "${LEGACY_OWNER_TRANSFERRED}" != "t" ]]; then
  echo "error: legacy shared-login objects were not transferred to the migration owner" >&2
  exit 1
fi

"${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof \
  -f "${ROOT_DIR}/tests/fixtures/company_os_ledger_roles_adversarial.sql"

# Exercise each live lane through a real LOGIN principal and an explicit
# transaction-local tenant context.
RUNTIME_ALLOWED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT company_runtime_transition_task_state('91000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000002','open','blocked'); COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${RUNTIME_ALLOWED}" != "t" ]]; then
  echo "error: runtime constrained state transition was not allowed" >&2
  exit 1
fi

TENANT_ISOLATED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_readonly_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_readonly; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000001'); SELECT count(*)=0 FROM company_terminal_receipts WHERE company_id='91000000-0000-0000-0000-000000000002'; COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${TENANT_ISOLATED}" != "t" ]]; then
  echo "error: read-only tenant isolation failed" >&2
  exit 1
fi

# Live lane credentials are intentionally global service principals, not
# per-tenant identities. They may request any existing tenant context; the
# signed context prevents accidental cross-tenant mixing within that selected
# transaction and is not represented as tenant authorization.
GLOBAL_LANE_CONTEXT="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_readonly_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_readonly; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT count(*)>0 FROM company_bead_outbox_operations WHERE company_id='91000000-0000-0000-0000-000000000002'; COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${GLOBAL_LANE_CONTEXT}" != "t" ]]; then
  echo "error: global lane tenant-context contract was not explicit and functional" >&2
  exit 1
fi

GUC_SPOOF_DENIED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_readonly_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_readonly; SET LOCAL app.current_company_id='91000000-0000-0000-0000-000000000001'; SELECT count(*)=0 FROM company_terminal_receipts WHERE company_id='91000000-0000-0000-0000-000000000001'; COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${GUC_SPOOF_DENIED}" != "t" ]]; then
  echo "error: caller-controlled tenant GUC bypassed signed transaction context" >&2
  exit 1
fi

EXECUTOR_ALLOWED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_executor_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_executor; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT created FROM company_executor_begin_outbox('91000000-0000-0000-0000-000000000002','94000000-0000-0000-0000-000000000001','role-proof-attempt','role-owner','v1'); COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${EXECUTOR_ALLOWED}" != "t" ]]; then
  echo "error: executor constrained begin was not allowed" >&2
  exit 1
fi

EXECUTOR_REPLAY="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_executor_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_executor; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT created FROM company_executor_begin_outbox('91000000-0000-0000-0000-000000000002','94000000-0000-0000-0000-000000000001','role-proof-attempt','role-owner','v1'); COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${EXECUTOR_REPLAY}" != "f" ]]; then
  echo "error: executor begin replay did not return the existing immutable attempt" >&2
  exit 1
fi

OWNER_TOKEN_HASH="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT encode(sha256(convert_to('role-proof-owner-token','UTF8')),'hex')")"
RUNTIME_AUTH_QUERY_STATUS=0
RUNTIME_AUTH_RAW="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_runtime; SELECT company_resolve_task_company_for_token('92000000-0000-0000-0000-000000000003','${OWNER_TOKEN_HASH}')='91000000-0000-0000-0000-000000000002'::uuid; SELECT token_id='96000000-0000-0000-0000-000000000001'::uuid FROM company_authenticate_principal_token('91000000-0000-0000-0000-000000000002','${OWNER_TOKEN_HASH}',TRUE); COMMIT" 2>"${RUNTIME_AUTH_ERROR_FILE}")" || RUNTIME_AUTH_QUERY_STATUS=$?
RUNTIME_AUTH="$(printf '%s\n' "${RUNTIME_AUTH_RAW}" | grep -E '^(t|f)$' | tr '\n' ' ')"
if [[ "${RUNTIME_AUTH_QUERY_STATUS}" != "0" || "${RUNTIME_AUTH}" != "t t " ]]; then
  echo "error: runtime token resolver/authenticator did not bind the exact task tenant" >&2
  printf 'runtime-auth-status=%s\n' "${RUNTIME_AUTH_QUERY_STATUS}" >&2
  printf 'runtime-auth-output=%s\n' "${RUNTIME_AUTH_RAW}" >&2
  cat "${RUNTIME_AUTH_ERROR_FILE}" >&2 || true
  exit 1
fi

CROSS_TENANT_RESOLVER="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "SET ROLE hsm_company_runtime; SELECT company_resolve_task_company_for_token('92000000-0000-0000-0000-000000000001','${OWNER_TOKEN_HASH}') IS NULL" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${CROSS_TENANT_RESOLVER}" != "t" ]]; then
  echo "error: owner token resolved a foreign task tenant" >&2
  exit 1
fi

TOKEN_USED_BEFORE="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT last_used_at::text FROM company_principal_tokens WHERE id='96000000-0000-0000-0000-000000000001'")"
READONLY_AUTH="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_readonly_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_readonly; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT token_id='96000000-0000-0000-0000-000000000001'::uuid FROM company_authenticate_principal_token('91000000-0000-0000-0000-000000000002','${OWNER_TOKEN_HASH}',FALSE); COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
TOKEN_USED_AFTER="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT last_used_at::text FROM company_principal_tokens WHERE id='96000000-0000-0000-0000-000000000001'")"
if [[ "${READONLY_AUTH}" != "t" || -z "${TOKEN_USED_BEFORE}" || "${TOKEN_USED_BEFORE}" != "${TOKEN_USED_AFTER}" ]]; then
  echo "error: read-only token verification failed or mutated last_used_at" >&2
  exit 1
fi
if "${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_readonly_probe -d role_proof \
  -v ON_ERROR_STOP=1 -c "BEGIN; SET ROLE hsm_company_readonly; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT * FROM company_authenticate_principal_token('91000000-0000-0000-0000-000000000002','${OWNER_TOKEN_HASH}',TRUE); COMMIT" >/dev/null 2>&1; then
  echo "error: read-only lane stamped principal-token use" >&2
  exit 1
fi

BREAK_GLASS_CREATED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_reconciler_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_reconciler; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT created FROM company_reconciler_break_glass('91000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000003','done','97000000-0000-0000-0000-000000000001','role-owner','${OWNER_TOKEN_HASH}','audited role proof recovery','role-proof-break-glass'); COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${BREAK_GLASS_CREATED}" != "t" ]]; then
  echo "error: reconciler could not create exact token-revalidated break-glass evidence" >&2
  exit 1
fi
BREAK_GLASS_REPLAY="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_reconciler_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_reconciler; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT created FROM company_reconciler_break_glass('91000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000003','done','97000000-0000-0000-0000-000000000001','role-owner','${OWNER_TOKEN_HASH}','audited role proof recovery','role-proof-break-glass'); COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${BREAK_GLASS_REPLAY}" != "f" ]]; then
  echo "error: reconciler break-glass replay was not exact and idempotent" >&2
  exit 1
fi
BREAK_GLASS_PUBLISHED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT task.state='done' AND run.status='success' AND run.finished_at IS NOT NULL AND evidence.receipt_id IS NOT NULL FROM tasks task JOIN agent_runs run ON run.id=task.terminal_run_id AND run.company_id=task.company_id JOIN company_task_terminal_break_glass evidence ON evidence.company_id=task.company_id AND evidence.task_id=task.id WHERE task.id='92000000-0000-0000-0000-000000000003'")"
if [[ "${BREAK_GLASS_PUBLISHED}" != "t" ]]; then
  echo "error: break-glass did not publish the exact task/run/evidence tuple" >&2
  exit 1
fi

RUNTIME_PROTECTED_DML_DENIED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT bool_and(NOT has_table_privilege('hsm_company_runtime', protected.table_name, 'INSERT,UPDATE,DELETE')) FROM (VALUES ('bead_task_correlations'),('company_bead_outbox_operations'),('company_task_terminal_break_glass'),('company_terminal_receipts'),('run_feedback_events'),('run_failure_events')) protected(table_name)")"
if [[ "${RUNTIME_PROTECTED_DML_DENIED}" != "t" ]]; then
  echo "error: runtime retained raw DML on protected authority evidence" >&2
  exit 1
fi

for probe in \
  "INSERT INTO bead_task_correlations(company_id,bead_id,task_id,phase,provenance,created_by) VALUES('91000000-0000-0000-0000-000000000002','forged','92000000-0000-0000-0000-000000000002','linked','forged','forged')" \
  "INSERT INTO company_bead_outbox_operations(company_id,bead_id,task_id,operation,idempotency_key,request_hash,receipt_id,created_by) VALUES('91000000-0000-0000-0000-000000000002','forged','92000000-0000-0000-0000-000000000002','claim','forged',repeat('0',64),'98000000-0000-0000-0000-000000000002','forged')" \
  "INSERT INTO company_task_terminal_break_glass(company_id,task_id,from_state,to_state,expected_run_id,terminal_generation,reason,actor,idempotency_key,request_hash,residual_inconsistency,receipt_id) VALUES('91000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000002','open','done','97000000-0000-0000-0000-000000000001',0,'forged','forged','forged',repeat('0',64),'[{}]'::jsonb,'98000000-0000-0000-0000-000000000002')" \
  "INSERT INTO company_terminal_receipts(company_id,sequence,task_id,terminal_generation,terminal_state,receipt_kind,previous_hash,receipt_hash,payload) VALUES('91000000-0000-0000-0000-000000000002',999,'92000000-0000-0000-0000-000000000002',0,'done','terminal_settled',repeat('0',64),repeat('1',64),'{}'::jsonb)"; do
  if "${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
    -v ON_ERROR_STOP=1 -c "BEGIN; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); ${probe}; COMMIT" >/dev/null 2>&1; then
    echo "error: runtime fabricated protected supporting evidence" >&2
    exit 1
  fi
done

# Every live capability is exercised through its real NOINHERIT LOGIN. None
# may bypass the constrained feedback/failure functions with raw evidence DML.
for lane_spec in \
  "hsm_runtime_probe:hsm_company_runtime" \
  "hsm_executor_probe:hsm_company_executor" \
  "hsm_reconciler_probe:hsm_company_reconciler" \
  "hsm_readonly_probe:hsm_company_readonly" \
  "hsm_human_exchange_probe:hsm_company_human_exchange"; do
  lane_login="${lane_spec%%:*}"
  lane_role="${lane_spec##*:}"
  for evidence_probe in \
    "INSERT INTO run_feedback_events(run_id,company_id,actor,kind,body) VALUES('97000000-0000-0000-0000-000000000002','91000000-0000-0000-0000-000000000002','forged','blocker','forged')" \
    "UPDATE run_feedback_events SET body='forged' WHERE company_id='91000000-0000-0000-0000-000000000002'" \
    "DELETE FROM run_feedback_events WHERE company_id='91000000-0000-0000-0000-000000000002'" \
    "INSERT INTO run_failure_events(company_id,run_id,source,failure_class) VALUES('91000000-0000-0000-0000-000000000002','97000000-0000-0000-0000-000000000002','forged','reasoning_error')" \
    "UPDATE run_failure_events SET evidence='{\"forged\":true}'::jsonb WHERE company_id='91000000-0000-0000-0000-000000000002'" \
    "DELETE FROM run_failure_events WHERE company_id='91000000-0000-0000-0000-000000000002'"; do
    if "${PG_BIN}/psql" -h "${SOCKET_DIR}" -U "${lane_login}" -d role_proof \
      -v ON_ERROR_STOP=1 -c "BEGIN; SET ROLE ${lane_role}; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); ${evidence_probe}; COMMIT" >/dev/null 2>&1; then
      echo "error: ${lane_role} retained raw feedback/failure evidence DML" >&2
      exit 1
    fi
  done
done

TERMINAL_FAILURE_CREATED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT company_runtime_record_terminal_run_failure('91000000-0000-0000-0000-000000000002','97000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000002',NULL,'tool_runtime',0.90,'{\"probe\":\"ordinary-terminal\"}'::jsonb) IS NOT NULL; COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${TERMINAL_FAILURE_CREATED}" != "t" ]]; then
  echo "error: runtime constrained terminal-failure writer was not allowed" >&2
  exit 1
fi
TERMINAL_FAILURE_REPLAY="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT company_runtime_record_terminal_run_failure('91000000-0000-0000-0000-000000000002','97000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000002',NULL,'tool_runtime',0.90,'{\"probe\":\"ordinary-terminal\"}'::jsonb) IS NULL; COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${TERMINAL_FAILURE_REPLAY}" != "t" ]]; then
  echo "error: runtime constrained terminal-failure replay was not idempotent" >&2
  exit 1
fi

# Force two transactions through the same feedback-derived failure writer.
# The first holds the run lock after inserting; the second must wait, then see
# and return the committed event rather than creating a duplicate.
FEEDBACK_SEEDED="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -tAc "BEGIN; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT company_runtime_append_run_feedback('91000000-0000-0000-0000-000000000002','97000000-0000-0000-0000-000000000002',NULL,NULL,'role-reviewer','blocker','forced concurrent derivation') IS NOT NULL; COMMIT" 2>/dev/null | grep -E '^(t|f)$' | tail -n 1)"
if [[ "${FEEDBACK_SEEDED}" != "t" ]]; then
  echo "error: runtime could not seed constrained blocker feedback for race proof" >&2
  exit 1
fi
"${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -c "BEGIN; SET application_name='hsm-feedback-race-first'; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT company_record_published_feedback_failure('91000000-0000-0000-0000-000000000002','97000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000002',NULL,'tool_runtime',0.90,'{\"probe\":\"feedback-race\"}'::jsonb); SELECT pg_sleep(2); COMMIT" >"${FEEDBACK_RACE_FIRST_LOG}" 2>&1 &
FEEDBACK_RACE_FIRST_PID=$!
FEEDBACK_RACE_READY=0
for _ in $(seq 1 100); do
  if [[ "$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc "SELECT count(*)=1 FROM pg_stat_activity WHERE application_name='hsm-feedback-race-first' AND wait_event='PgSleep'")" == "t" ]]; then
    FEEDBACK_RACE_READY=1
    break
  fi
  sleep 0.05
done
if [[ "${FEEDBACK_RACE_READY}" != "1" ]]; then
  echo "error: first feedback derivation did not reach the forced concurrency barrier" >&2
  cat "${FEEDBACK_RACE_FIRST_LOG}" >&2 || true
  wait "${FEEDBACK_RACE_FIRST_PID}" || true
  exit 1
fi
"${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -c "BEGIN; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT company_record_published_feedback_failure('91000000-0000-0000-0000-000000000002','97000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000002',NULL,'tool_runtime',0.90,'{\"probe\":\"feedback-race\"}'::jsonb); COMMIT" >"${FEEDBACK_RACE_SECOND_LOG}" 2>&1 &
FEEDBACK_RACE_SECOND_PID=$!
if ! wait "${FEEDBACK_RACE_FIRST_PID}"; then
  echo "error: first forced feedback derivation failed" >&2
  cat "${FEEDBACK_RACE_FIRST_LOG}" >&2 || true
  exit 1
fi
if ! wait "${FEEDBACK_RACE_SECOND_PID}"; then
  echo "error: second forced feedback derivation failed" >&2
  cat "${FEEDBACK_RACE_SECOND_LOG}" >&2 || true
  exit 1
fi
FEEDBACK_RACE_COUNT="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT count(*) FROM run_failure_events WHERE company_id='91000000-0000-0000-0000-000000000002' AND run_id='97000000-0000-0000-0000-000000000002' AND source='feedback_blocker'")"
if [[ "${FEEDBACK_RACE_COUNT}" != "1" ]]; then
  echo "error: forced concurrent feedback derivation created ${FEEDBACK_RACE_COUNT} events" >&2
  exit 1
fi

for task_probe in \
  "INSERT INTO tasks(company_id,title,state) VALUES('91000000-0000-0000-0000-000000000002','forged terminal task','done')" \
  "UPDATE tasks SET state='done' WHERE company_id='91000000-0000-0000-0000-000000000002' AND id='92000000-0000-0000-0000-000000000002'" \
  "DELETE FROM tasks WHERE company_id='91000000-0000-0000-0000-000000000002' AND id='92000000-0000-0000-0000-000000000002'"; do
  if "${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
    -v ON_ERROR_STOP=1 -c "BEGIN; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); ${task_probe}; COMMIT" >/dev/null 2>&1; then
    echo "error: runtime bypassed constrained terminal task authority" >&2
    exit 1
  fi
done

# A settled row is immutable to raw runtime SQL in both directions. These
# probes would otherwise produce a valid-looking terminal_rewritten receipt or
# silently erase the terminal run/generation binding.
for terminal_rewrite_probe in \
  "UPDATE tasks SET state='open' WHERE company_id='91000000-0000-0000-0000-000000000002' AND id='92000000-0000-0000-0000-000000000003'" \
  "UPDATE tasks SET state='closed' WHERE company_id='91000000-0000-0000-0000-000000000002' AND id='92000000-0000-0000-0000-000000000003'" \
  "UPDATE tasks SET terminal_run_id=gen_random_uuid(),terminal_generation=terminal_generation+1 WHERE company_id='91000000-0000-0000-0000-000000000002' AND id='92000000-0000-0000-0000-000000000003'"; do
  if "${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
    -v ON_ERROR_STOP=1 -c "BEGIN; SET ROLE hsm_company_runtime; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); ${terminal_rewrite_probe}; COMMIT" >/dev/null 2>&1; then
    echo "error: runtime rewrote settled task authority" >&2
    exit 1
  fi
done

TOKEN_METADATA_HIDDEN="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT NOT has_table_privilege('hsm_company_executor','company_principal_tokens','SELECT') AND NOT has_table_privilege('hsm_company_reconciler','company_principal_tokens','SELECT') AND NOT has_table_privilege('hsm_company_readonly','company_principal_tokens','SELECT')")"
if [[ "${TOKEN_METADATA_HIDDEN}" != "t" ]]; then
  echo "error: non-runtime lanes can enumerate principal-token metadata" >&2
  exit 1
fi

# Ordinary governance events remain an application CRUD surface. A forged row
# must not, by itself, create any protected correlation/outbox/break-glass or
# terminal-receipt evidence.
PROTECTED_BEFORE="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT (SELECT count(*) FROM bead_task_correlations WHERE company_id='91000000-0000-0000-0000-000000000002')::text||':'||(SELECT count(*) FROM company_bead_outbox_operations WHERE company_id='91000000-0000-0000-0000-000000000002')::text||':'||(SELECT count(*) FROM company_task_terminal_break_glass WHERE company_id='91000000-0000-0000-0000-000000000002')::text||':'||(SELECT count(*) FROM company_terminal_receipts WHERE company_id='91000000-0000-0000-0000-000000000002')::text")"
"${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -q -v ON_ERROR_STOP=1 -c "BEGIN; SET ROLE hsm_company_runtime; INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id) VALUES('91000000-0000-0000-0000-000000000002','forged','terminal_receipt_appended','task','x'); COMMIT" >/dev/null
PROTECTED_AFTER="$("${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT (SELECT count(*) FROM bead_task_correlations WHERE company_id='91000000-0000-0000-0000-000000000002')::text||':'||(SELECT count(*) FROM company_bead_outbox_operations WHERE company_id='91000000-0000-0000-0000-000000000002')::text||':'||(SELECT count(*) FROM company_task_terminal_break_glass WHERE company_id='91000000-0000-0000-0000-000000000002')::text||':'||(SELECT count(*) FROM company_terminal_receipts WHERE company_id='91000000-0000-0000-0000-000000000002')::text")"
if [[ "${PROTECTED_BEFORE}" != "${PROTECTED_AFTER}" ]]; then
  echo "error: standalone governance fabrication created protected authority evidence" >&2
  exit 1
fi

if "${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_reconciler_probe -d role_proof \
  -v ON_ERROR_STOP=1 -c "BEGIN; SET ROLE hsm_company_reconciler; SELECT company_set_tenant_context('91000000-0000-0000-0000-000000000002'); SELECT company_reconciler_break_glass('91000000-0000-0000-0000-000000000002','92000000-0000-0000-0000-000000000002','done',gen_random_uuid(),'role-owner','96000000-0000-0000-0000-000000000001','reason','key'); COMMIT" >/dev/null 2>&1; then
  echo "error: reconciler converted an enumerable active token id into break-glass authority" >&2
  exit 1
fi

# A LOGIN principal that has only runtime membership cannot escalate to the
# migration-owner capability role. Expected failure is asserted explicitly.
if "${PG_BIN}/psql" -h "${SOCKET_DIR}" -U hsm_runtime_probe -d role_proof \
  -v ON_ERROR_STOP=1 -c "SET ROLE hsm_company_migration_owner" >/dev/null 2>&1; then
  echo "error: runtime probe escalated to migration owner" >&2
  exit 1
fi

# Actual rollback proof: restore the pre-rollout backup into a separately
# initialized cluster and boot the exact previous binary that produced that
# schema. The rollback target must not contain the new constrained procedures.
"${PG_BIN}/initdb" -D "${ROLLBACK_DATA_DIR}" -A trust --no-locale \
  -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix >/dev/null
"${PG_BIN}/pg_ctl" -D "${ROLLBACK_DATA_DIR}" -l "${ROLLBACK_LOG_FILE}" \
  -o "-k ${ROLLBACK_SOCKET_DIR} -h ''" -w start >/dev/null
"${PG_BIN}/createdb" -h "${ROLLBACK_SOCKET_DIR}" role_rollback
"${PG_BIN}/psql" -h "${ROLLBACK_SOCKET_DIR}" -d role_rollback -v ON_ERROR_STOP=1 <<'SQL' >/dev/null
CREATE ROLE hsm_company_migration_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_runtime NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_executor NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_reconciler NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_readonly NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_human_exchange NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_review_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_migration_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_runtime_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_executor_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_reconciler_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_readonly_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_human_exchange_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
GRANT hsm_company_migration_owner TO hsm_migration_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_review_ledger_owner TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;
GRANT hsm_company_runtime TO hsm_runtime_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_executor TO hsm_executor_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_reconciler TO hsm_reconciler_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_readonly TO hsm_readonly_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_human_exchange TO hsm_human_exchange_probe WITH INHERIT FALSE, SET TRUE;
CREATE ROLE hsm_admin NOLOGIN BYPASSRLS;
CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD NULL;
GRANT hsm_vcs_ledger_owner,hsm_vcs_ledger_client,hsm_vcs_broker TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;
CREATE EXTENSION IF NOT EXISTS vector;
SQL
"${PG_BIN}/psql" -h "${ROLLBACK_SOCKET_DIR}" -d role_rollback -v ON_ERROR_STOP=1 \
  -f "${PRE_ROLLOUT_BACKUP_FILE}" >/dev/null
ROLLBACK_SCHEMA_OK="$("${PG_BIN}/psql" -h "${ROLLBACK_SOCKET_DIR}" -d role_rollback -q -tAc \
  "SELECT to_regclass('public.tasks') IS NOT NULL AND to_regprocedure('public.company_runtime_apply_terminal_transition(uuid,uuid,text,text)') IS NULL")"
if [[ "${ROLLBACK_SCHEMA_OK}" != "t" ]]; then
  echo "error: pre-rollout rollback did not restore the previous schema boundary" >&2
  exit 1
fi
ROLLBACK_URL="postgresql://hsm_migration_probe@localhost/role_rollback?host=${ROLLBACK_SOCKET_DIR}"
HSM_COMPANY_OS_AUTO_MIGRATE=0 HSM_COMPANY_API_BEARER_TOKEN="${TRANSPORT_BEARER}" \
  HSM_COMPANY_OS_DATABASE_URL="${ROLLBACK_URL}" \
  "${OLD_CONSOLE}" --host 127.0.0.1 --port "${RUNTIME_PORT}" \
  >"${ROLLBACK_RUNTIME_LOG}" 2>&1 &
RUNTIME_PID=$!
ROLLBACK_READY=0
for _ in $(seq 1 "${RUNTIME_WAIT_ATTEMPTS}"); do
  if curl -fsS "http://127.0.0.1:${RUNTIME_PORT}/api/health" >/dev/null 2>&1 \
    && curl -fsS -H "Authorization: Bearer ${TRANSPORT_BEARER}" \
      "http://127.0.0.1:${RUNTIME_PORT}/api/company/health" >/dev/null 2>&1; then
    ROLLBACK_READY=1
    break
  fi
  if ! kill -0 "${RUNTIME_PID}" >/dev/null 2>&1; then break; fi
  sleep 1
done
if [[ "${ROLLBACK_READY}" != "1" ]]; then
  echo "error: previous binary did not boot the restored pre-rollout schema" >&2
  tail -n 80 "${ROLLBACK_RUNTIME_LOG}" >&2 || true
  exit 1
fi
kill "${RUNTIME_PID}" >/dev/null 2>&1 || true
wait "${RUNTIME_PID}" >/dev/null 2>&1 || true
RUNTIME_PID=""

# Clean post-migration disaster-recovery backup. Tamper detection is exercised
# only after this dump so an invalid chain can never be promoted as a passing
# restore artifact.
CLEAN_CHAIN="$(${PG_BIN}/psql -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT bool_and(valid) FROM companies company CROSS JOIN LATERAL company_verify_terminal_receipt_chain(company.id)")"
if [[ "${CLEAN_CHAIN}" != "t" ]]; then
  echo "error: source receipt chain was invalid before disaster-recovery backup" >&2
  exit 1
fi
"${PG_BIN}/pg_dump" -h "${SOCKET_DIR}" -d role_proof \
  -f "${POST_MIGRATION_BACKUP_FILE}"

# Negative owner/offline tamper scenario. It must be detected and is
# deliberately excluded from the clean backup restored below.
"${PG_BIN}/psql" -h "${SOCKET_DIR}" -d role_proof -v ON_ERROR_STOP=1 <<'SQL' >/dev/null
SET ROLE hsm_company_migration_owner;
ALTER TABLE company_terminal_receipts DISABLE TRIGGER company_terminal_receipts_append_only;
UPDATE company_terminal_receipts
SET payload = payload || '{"offline_rewrite":true}'::jsonb
WHERE company_id = '91000000-0000-0000-0000-000000000001' AND sequence = 1;
ALTER TABLE company_terminal_receipts ENABLE TRIGGER company_terminal_receipts_append_only;
RESET ROLE;
SQL
TAMPER_BLOCKED="$(${PG_BIN}/psql -h "${SOCKET_DIR}" -d role_proof -q -tAc \
  "SELECT valid=false AND first_bad_sequence=1 FROM company_verify_terminal_receipt_chain('91000000-0000-0000-0000-000000000001')")"
if [[ "${TAMPER_BLOCKED}" != "t" ]]; then
  echo "error: owner/offline tamper was not detected" >&2
  exit 1
fi

# Restore the clean post-migration dump into another fresh cluster. Global
# roles, memberships, extensions, and schema grants are provisioned explicitly
# rather than inherited from either source or rollback cluster.
"${PG_BIN}/initdb" -D "${RESTORE_DATA_DIR}" -A trust --no-locale \
  -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix >/dev/null
"${PG_BIN}/pg_ctl" -D "${RESTORE_DATA_DIR}" -l "${RESTORE_LOG_FILE}" \
  -o "-k ${RESTORE_SOCKET_DIR} -h ''" -w start >/dev/null
"${PG_BIN}/createdb" -h "${RESTORE_SOCKET_DIR}" role_restore
"${PG_BIN}/psql" -h "${RESTORE_SOCKET_DIR}" -d role_restore -v ON_ERROR_STOP=1 <<'SQL' >/dev/null
CREATE ROLE hsm_company_migration_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_runtime NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_executor NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_reconciler NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_readonly NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_human_exchange NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_review_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_migration_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_runtime_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_executor_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_reconciler_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_readonly_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_human_exchange_probe LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
GRANT hsm_company_migration_owner TO hsm_migration_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_review_ledger_owner TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;
GRANT USAGE ON SCHEMA public TO
  hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly,hsm_company_human_exchange;
GRANT hsm_company_runtime TO hsm_runtime_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_executor TO hsm_executor_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_reconciler TO hsm_reconciler_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_readonly TO hsm_readonly_probe WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_human_exchange TO hsm_human_exchange_probe WITH INHERIT FALSE, SET TRUE;
CREATE ROLE hsm_admin NOLOGIN BYPASSRLS;
CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD NULL;
GRANT hsm_vcs_ledger_owner,hsm_vcs_ledger_client,hsm_vcs_broker TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;
CREATE EXTENSION IF NOT EXISTS vector;
SQL
"${PG_BIN}/psql" -h "${RESTORE_SOCKET_DIR}" -d role_restore -v ON_ERROR_STOP=1 \
  -f "${POST_MIGRATION_BACKUP_FILE}" >/dev/null

RESTORE_PROOF="$("${PG_BIN}/psql" -h "${RESTORE_SOCKET_DIR}" -d role_restore -v ON_ERROR_STOP=1 \
  -tAc "SELECT bool_and(valid) FROM companies company CROSS JOIN LATERAL company_verify_terminal_receipt_chain(company.id)")"
if [[ "${RESTORE_PROOF}" != "t" ]]; then
  echo "error: clean post-migration restore did not retain valid receipt chains" >&2
  exit 1
fi
# Keep projection drift actionable when a restored event stream and its live
# authority row disagree: the route-level error otherwise only names the
# aggregate version and hides the two snapshots needed to repair the fixture.
AUTHORITY_PROJECTION_DIAGNOSTIC="$(${PG_BIN}/psql -h "${RESTORE_SOCKET_DIR}" -d role_restore -qAt \
  -c "SELECT row_to_json(d) FROM company_principal_token_projection_drift('91000000-0000-0000-0000-000000000002','96000000-0000-0000-0000-000000000001') AS d")"
echo "authority_projection=${AUTHORITY_PROJECTION_DIAGNOSTIC}" >&2

# Boot the restored database through all dedicated runtime lanes and exercise
# the read-only, executor, and reconciler HTTP consumers with real LOGINs.
RUNTIME_URL="postgresql://hsm_runtime_probe@localhost/role_restore?host=${RESTORE_SOCKET_DIR}"
EXECUTOR_URL="postgresql://hsm_executor_probe@localhost/role_restore?host=${RESTORE_SOCKET_DIR}"
RECONCILIATION_URL="postgresql://hsm_reconciler_probe@localhost/role_restore?host=${RESTORE_SOCKET_DIR}"
READ_ONLY_URL="postgresql://hsm_readonly_probe@localhost/role_restore?host=${RESTORE_SOCKET_DIR}"
HUMAN_EXCHANGE_URL="postgresql://hsm_human_exchange_probe@localhost/role_restore?host=${RESTORE_SOCKET_DIR}"
export HSM_COMPANY_OS_AUTO_MIGRATE=0
export HSM_COMPANY_OS_DATABASE_URL="${RUNTIME_URL}"
export HSM_COMPANY_OS_EXECUTOR_DATABASE_URL="${EXECUTOR_URL}"
export HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL="${RECONCILIATION_URL}"
export HSM_COMPANY_OS_READ_ONLY_DATABASE_URL="${READ_ONLY_URL}"
export HSM_COMPANY_OS_HUMAN_EXCHANGE_DATABASE_URL="${HUMAN_EXCHANGE_URL}"
export HSM_COMPANY_API_BEARER_TOKEN="${TRANSPORT_BEARER}"
export HSM_BEADS_OUTBOX_EXECUTOR_TOKEN="role-proof-executor-token"
export HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID="91000000-0000-0000-0000-000000000002"
if [[ -n "${HSM_LEDGER_ROLE_CONSOLE:-}" ]]; then
  if [[ ! -x "${HSM_LEDGER_ROLE_CONSOLE}" ]]; then
    echo "error: restored runtime console is not executable: ${HSM_LEDGER_ROLE_CONSOLE}" >&2
    exit 1
  fi
  "${HSM_LEDGER_ROLE_CONSOLE}" --host 127.0.0.1 --port "${RUNTIME_PORT}" >"${RUNTIME_LOG}" 2>&1 &
else
  cargo run --quiet --manifest-path "${ROOT_DIR}/Cargo.toml" --bin hsm_console -- \
    --host 127.0.0.1 --port "${RUNTIME_PORT}" >"${RUNTIME_LOG}" 2>&1 &
fi
RUNTIME_PID=$!
RUNTIME_READY=0
for _ in $(seq 1 "${RUNTIME_WAIT_ATTEMPTS}"); do
  if curl -fsS "http://127.0.0.1:${RUNTIME_PORT}/api/health" >/dev/null 2>&1 \
    && curl -fsS "http://127.0.0.1:${RUNTIME_PORT}/api/company/health" >/dev/null 2>&1; then
    RUNTIME_READY=1
    break
  fi
  if ! kill -0 "${RUNTIME_PID}" >/dev/null 2>&1; then break; fi
  sleep 1
done
if [[ "${RUNTIME_READY}" != "1" ]]; then
  echo "error: restored role-separated HTTP runtime did not become healthy" >&2
  tail -n 80 "${RUNTIME_LOG}" >&2 || true
  exit 1
fi

OWNER_HEADER="x-hsm-principal-token: role-proof-owner-token"
EXECUTOR_HEADER="x-hsm-beads-outbox-executor: role-proof-executor-token"
TRANSPORT_HEADER="Authorization: Bearer ${TRANSPORT_BEARER}"
TERMINAL_FAILURE_STATUS="$(curl -sS -o "${TERMINAL_FAILURE_RESPONSE_FILE}" -w '%{http_code}' \
  -X PATCH -H 'content-type: application/json' -H "${TRANSPORT_HEADER}" -H "${OWNER_HEADER}" \
  -d '{"status":"error","expected_status":"running","summary":"connection timeout in restored runtime","finished_at":true}' \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000002/agent-runs/97000000-0000-0000-0000-000000000003")"
TERMINAL_FAILURE_HTTP="$(<"${TERMINAL_FAILURE_RESPONSE_FILE}")"
if [[ "${TERMINAL_FAILURE_STATUS}" != "200" || "${TERMINAL_FAILURE_HTTP}" != *'"status":"error"'* ]]; then
  echo "error: restored runtime could not consume the constrained terminal-failure writer" >&2
  echo "status=${TERMINAL_FAILURE_STATUS} body=${TERMINAL_FAILURE_HTTP}" >&2
  tail -n 80 "${RUNTIME_LOG}" >&2 || true
  exit 1
fi
TERMINAL_FAILURES="$(${PG_BIN}/psql -h "${RESTORE_SOCKET_DIR}" -d role_restore -q -tAc \
  "SELECT count(*) FROM run_failure_events WHERE company_id='91000000-0000-0000-0000-000000000002' AND run_id='97000000-0000-0000-0000-000000000003' AND source='run_terminal'")"
if [[ "${TERMINAL_FAILURES}" != "1" ]]; then
  echo "error: restored runtime terminal consumer did not derive exactly one constrained failure event" >&2
  exit 1
fi
PROMOTION_FEEDBACK_STATUS="$(curl -sS -o "${PROMOTION_FEEDBACK_RESPONSE_FILE}" -w '%{http_code}' \
  -H 'content-type: application/json' -H "${TRANSPORT_HEADER}" -H "${OWNER_HEADER}" \
  -d '{"actor":"role-owner","body":"promote this exact feedback","kind":"comment"}' \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000002/agent-runs/97000000-0000-0000-0000-000000000002/feedback")"
if [[ "${PROMOTION_FEEDBACK_STATUS}" != "201" ]]; then
  echo "error: restored runtime could not append promotion feedback" >&2
  cat "${PROMOTION_FEEDBACK_RESPONSE_FILE}" >&2 || true
  exit 1
fi
PROMOTION_FEEDBACK_ID="$(${PG_BIN}/psql -h "${RESTORE_SOCKET_DIR}" -d role_restore -q -tAc \
  "SELECT id FROM run_feedback_events WHERE company_id='91000000-0000-0000-0000-000000000002' AND run_id='97000000-0000-0000-0000-000000000002' AND body='promote this exact feedback' ORDER BY created_at DESC,id DESC LIMIT 1")"
if [[ -z "${PROMOTION_FEEDBACK_ID}" ]]; then
  echo "error: restored runtime promotion feedback id was not persisted" >&2
  exit 1
fi
PROMOTION_STATUS="$(curl -sS -o "${PROMOTION_RESPONSE_FILE}" -w '%{http_code}' \
  -H 'content-type: application/json' -H "${TRANSPORT_HEADER}" -H "${OWNER_HEADER}" \
  -d '{"title":"Promoted role proof task","specification":"exact constrained feedback promotion","owner_persona":"role-owner","priority":1}' \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000002/agent-runs/97000000-0000-0000-0000-000000000002/feedback/${PROMOTION_FEEDBACK_ID}/promote-task")"
PROMOTION_HTTP="$(<"${PROMOTION_RESPONSE_FILE}")"
if [[ "${PROMOTION_STATUS}" != "201" || "${PROMOTION_HTTP}" != *'"title":"Promoted role proof task"'* ]]; then
  echo "error: restored runtime could not consume the constrained feedback-promotion writer" >&2
  echo "status=${PROMOTION_STATUS} body=${PROMOTION_HTTP}" >&2
  tail -n 80 "${RUNTIME_LOG}" >&2 || true
  exit 1
fi
PROMOTION_BOUND="$(${PG_BIN}/psql -h "${RESTORE_SOCKET_DIR}" -d role_restore -q -tAc \
  "SELECT feedback.spawned_task_id=task.id AND task.source_run_id=feedback.run_id AND task.source_feedback_event_id=feedback.id FROM run_feedback_events feedback JOIN tasks task ON task.company_id=feedback.company_id AND task.id=feedback.spawned_task_id WHERE feedback.company_id='91000000-0000-0000-0000-000000000002' AND feedback.id='${PROMOTION_FEEDBACK_ID}'")"
if [[ "${PROMOTION_BOUND}" != "t" ]]; then
  echo "error: restored feedback promotion did not bind one exact task/event/run tuple" >&2
  exit 1
fi
OUTBOX_LIST="$(curl -fsS -H "${TRANSPORT_HEADER}" -H "${OWNER_HEADER}" \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000002/beads/outbox")"
if [[ "${OUTBOX_LIST}" != *'94000000-0000-0000-0000-000000000001'* ]]; then
  echo "error: restored read-only outbox HTTP consumer did not return bounded tenant data" >&2
  exit 1
fi
CROSS_TENANT_STATUS="$(curl -sS -o /dev/null -w '%{http_code}' -H "${TRANSPORT_HEADER}" -H "${OWNER_HEADER}" \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000001/beads/outbox")"
if [[ "${CROSS_TENANT_STATUS}" == "200" ]]; then
  echo "error: restored read-only HTTP consumer accepted a foreign-tenant token" >&2
  exit 1
fi
BEGIN_REPLAY="$(curl -fsS -H 'content-type: application/json' -H "${TRANSPORT_HEADER}" -H "${EXECUTOR_HEADER}" -H "${OWNER_HEADER}" \
  -d '{"execution_key":"role-proof-attempt","executor_identity":"role-owner","executor_version":"v1"}' \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000002/beads/outbox/94000000-0000-0000-0000-000000000001/begin")"
if [[ "${BEGIN_REPLAY}" != *'"created":false'* ]]; then
  echo "error: restored executor HTTP begin did not replay the exact attempt" >&2
  exit 1
fi
OBSERVATION='{"classification":"applied","external_status":"in_progress","exit_code":0,"result_digest":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}'
OBSERVED="$(curl -fsS -H 'content-type: application/json' -H "${TRANSPORT_HEADER}" -H "${EXECUTOR_HEADER}" -H "${OWNER_HEADER}" \
  -d "${OBSERVATION}" \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000002/beads/outbox/94000000-0000-0000-0000-000000000001/observe")"
OBSERVED_REPLAY="$(curl -fsS -H 'content-type: application/json' -H "${TRANSPORT_HEADER}" -H "${EXECUTOR_HEADER}" -H "${OWNER_HEADER}" \
  -d "${OBSERVATION}" \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000002/beads/outbox/94000000-0000-0000-0000-000000000001/observe")"
if [[ "${OBSERVED}" != *'"recorded":true'* || "${OBSERVED_REPLAY}" != *'"recorded":false'* ]]; then
  echo "error: restored executor HTTP settlement/replay did not converge" >&2
  exit 1
fi
BREAK_GLASS_REPLAY_HTTP="$(curl -fsS -H 'content-type: application/json' -H "${TRANSPORT_HEADER}" -H "${OWNER_HEADER}" \
  -d '{"state":"done","reason":"audited role proof recovery","idempotency_key":"role-proof-break-glass","expected_run_id":"97000000-0000-0000-0000-000000000001","actor":"role-owner"}' \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/tasks/92000000-0000-0000-0000-000000000003/terminal-break-glass")"
if [[ "${BREAK_GLASS_REPLAY_HTTP}" != *'"created":false'* ]]; then
  echo "error: restored two-pool HTTP break-glass replay was not authenticated and exact" >&2
  exit 1
fi
FEEDBACK_STATUS="$(curl -sS -o "${FEEDBACK_RESPONSE_FILE}" -w '%{http_code}' \
  -H 'content-type: application/json' -H "${TRANSPORT_HEADER}" -H "${OWNER_HEADER}" \
  -d '{"actor":"role-owner","body":"connection timed out after published error","kind":"blocker"}' \
  "http://127.0.0.1:${RUNTIME_PORT}/api/company/companies/91000000-0000-0000-0000-000000000002/agent-runs/97000000-0000-0000-0000-000000000002/feedback")"
FEEDBACK_HTTP="$(<"${FEEDBACK_RESPONSE_FILE}")"
if [[ "${FEEDBACK_STATUS}" != "201" || "${FEEDBACK_HTTP}" != *'"kind":"blocker"'* ]]; then
  echo "error: restored runtime role could not append constrained run feedback" >&2
  echo "status=${FEEDBACK_STATUS} body=${FEEDBACK_HTTP}" >&2
  tail -n 80 "${RUNTIME_LOG}" >&2 || true
  exit 1
fi
FEEDBACK_FAILURES="$(${PG_BIN}/psql -h "${RESTORE_SOCKET_DIR}" -d role_restore -q -tAc \
  "SELECT count(*) FROM run_failure_events WHERE company_id='91000000-0000-0000-0000-000000000002' AND run_id='97000000-0000-0000-0000-000000000002' AND source='feedback_blocker'")"
if [[ "${FEEDBACK_FAILURES}" != "1" ]]; then
  echo "error: restored runtime feedback did not derive exactly one constrained failure event" >&2
  exit 1
fi
kill "${RUNTIME_PID}" >/dev/null 2>&1 || true
wait "${RUNTIME_PID}" >/dev/null 2>&1 || true
RUNTIME_PID=""

echo "Company OS ledger-role adversarial proof passed (disposable cluster removed)."
