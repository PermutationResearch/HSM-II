#!/usr/bin/env bash
# Run Postgres-backed sacred loop integration tests (Phases 1–6 proof suite).
#
# Usage:
#   bash scripts/company-os-sacred-loops.sh
#
# Prereqs:
#   - Postgres reachable (Docker via company-os-up, or scripts/company_os_postgres_local.sh)
#   - Migrations applied (hsm_console startup or connect_optional in tests)
#
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# This suite seeds throwaway companies. It must never default to the runtime
# database: doing so is how 115 fixture companies came to sit beside the
# operating ones. Bootstrap and target hsm_company_os_test instead, and let the
# caller override only by naming a database explicitly.
if [[ -z "${HSM_COMPANY_OS_DATABASE_URL:-}" ]]; then
  if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
    echo "HSM_COMPANY_OS_DATABASE_URL unset — bootstrapping local test Postgres…" >&2
    HSM_COMPANY_OS_DB_NAME=hsm_company_os_test \
      bash scripts/company_os_postgres_local.sh >/dev/null 2>&1 || true
    export HSM_COMPANY_OS_DATABASE_URL="postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os_test"
  else
    echo "error: set HSM_COMPANY_OS_DATABASE_URL or install/start local Postgres" >&2
    exit 1
  fi
fi

# Fail closed if the target database holds operating companies, however the URL
# was supplied. A fixture suite pointed at production is a data-integrity bug,
# not a preference.
if ! command -v psql >/dev/null 2>&1; then
  echo "error: psql is required to prove the sacred-loop target contains no operating companies" >&2
  exit 1
fi
# Under the five-role posture the runtime LOGIN holds no table privileges of
# its own (NOINHERIT); the runtime assumes hsm_company_runtime with SET ROLE
# before it reads. Do the same here when the login is a member, otherwise the
# probe fails "permission denied" on a correctly provisioned lane and reads
# as "cannot prove" instead of proving anything. A URL whose login already
# owns the tables (a local hsm bootstrap) is left as it is.
if ! production_rows="$(psql "$HSM_COMPANY_OS_DATABASE_URL" -tAc \
  "SELECT set_config('role', CASE WHEN pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER') THEN 'hsm_company_runtime' ELSE current_setting('role') END, false);
   SELECT count(*) FROM companies WHERE lifecycle = 'production'" 2>/dev/null | tail -n 1)"; then
  echo "error: cannot prove the sacred-loop target contains no operating companies" >&2
  exit 1
fi
production_rows="${production_rows//[[:space:]]/}"
if [[ ! "$production_rows" =~ ^[0-9]+$ ]]; then
  echo "error: operating-company safety query returned an invalid count" >&2
  exit 1
fi
if [[ "$production_rows" != "0" ]]; then
  echo "error: refusing to seed fixtures — ${production_rows} operating company/companies in the target database." >&2
  echo "       Point HSM_COMPANY_OS_DATABASE_URL at a test database (e.g. hsm_company_os_test)." >&2
  exit 1
fi

if [[ "${HSM_SACRED_LOOPS_PREFLIGHT_ONLY:-0}" == "1" ]]; then
  echo "sacred-loop database guard: PASS"
  exit 0
fi

export HSM_SACRED_LOOPS_TEST=1
export HSM_TRACE2SKILL_AUTO_PROPOSE=1
export HSM_TASK_MEMORY_AUTO_PROMOTE=1

echo "=== Company OS sacred loops (Postgres integration) ==="
echo "DATABASE: ${HSM_COMPANY_OS_DATABASE_URL%%@*}@…"

bash scripts/cargo-reliable.sh test --test company_os_sacred_loops -- --nocapture

echo "=== sacred loops: PASS ==="
