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

if [[ -z "${HSM_COMPANY_OS_DATABASE_URL:-}" ]]; then
  if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
    echo "HSM_COMPANY_OS_DATABASE_URL unset — bootstrapping local Postgres…" >&2
    bash scripts/company_os_postgres_local.sh >/dev/null 2>&1 || true
    export HSM_COMPANY_OS_DATABASE_URL="${HSM_COMPANY_OS_DATABASE_URL:-postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os}"
  else
    echo "error: set HSM_COMPANY_OS_DATABASE_URL or install/start local Postgres" >&2
    exit 1
  fi
fi

export HSM_SACRED_LOOPS_TEST=1
export HSM_RUNTIME_POLICY_SKIP_VERIFY=1
export HSM_TRACE2SKILL_AUTO_PROPOSE=1
export HSM_TASK_MEMORY_AUTO_PROMOTE=1
export HSM_TRACE_ROUTER_SKIP_VERIFY=1

echo "=== Company OS sacred loops (Postgres integration) ==="
echo "DATABASE: ${HSM_COMPANY_OS_DATABASE_URL%%@*}@…"

bash scripts/cargo-reliable.sh test --test company_os_sacred_loops -- --nocapture

echo "=== sacred loops: PASS ==="
