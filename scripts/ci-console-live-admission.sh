#!/usr/bin/env bash
# Start a migrated local Company OS API and point the Console at it.
# Used by the Console orphan suite so the live admission browser check can run
# without a shared deployment. The check still requires HTTP 200 from the real
# admission routes.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

db=${HSM_COMPANY_OS_DATABASE_URL:-${DATABASE_URL:-postgres://hsm:hsm@127.0.0.1:5432/hsm_ci}}
export HSM_COMPANY_OS_DATABASE_URL="$db"
export DATABASE_URL="${DATABASE_URL:-$db}"
export HSM_COMPANY_OS_MIGRATION_DATABASE_URL="${HSM_COMPANY_OS_MIGRATION_DATABASE_URL:-$db}"
export HSM_COMPANY_OS_EXECUTOR_DATABASE_URL="${HSM_COMPANY_OS_EXECUTOR_DATABASE_URL:-$db}"
export HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL="${HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL:-$db}"
export HSM_COMPANY_OS_READ_ONLY_DATABASE_URL="${HSM_COMPANY_OS_READ_ONLY_DATABASE_URL:-$db}"
export HSM_COMPANY_API_ALLOW_NO_AUTH="${HSM_COMPANY_API_ALLOW_NO_AUTH:-1}"
export HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH="${HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH:-1}"

if command -v pg_isready >/dev/null 2>&1; then
  pg_isready -d "$HSM_COMPANY_OS_DATABASE_URL" >/dev/null
else
  echo "pg_isready is not installed" >&2
  exit 1
fi

bin=${HSM_CONSOLE_BIN:-}
if [[ -z "$bin" ]]; then
  if [[ -x target/debug/hsm_console ]]; then bin=target/debug/hsm_console
  elif [[ -x target/release/hsm_console ]]; then bin=target/release/hsm_console
  else
    echo "hsm_console is not built" >&2
    exit 1
  fi
fi

"$bin" --migrate-only
port=${HSM_CONSOLE_PORT:-3847}
"$bin" --port "$port" >/tmp/hsm-console-ci.log 2>&1 &
pid=$!
ready=0
for _ in $(seq 1 60); do
  if curl -fsS --max-time 1 "http://127.0.0.1:${port}/api/company/health" >/dev/null 2>&1; then
    ready=1
    break
  fi
  sleep 0.5
done
kill -0 "$pid"
[[ "$ready" == 1 ]] || { echo "hsm_console did not become healthy; see /tmp/hsm-console-ci.log" >&2; exit 1; }

if [[ -n "${GITHUB_ENV:-}" ]]; then
  {
    echo "HSM_COMPANY_OS_API=http://127.0.0.1:${port}"
    echo "HSM_ADMISSION_LIVE=1"
    echo "HSM_CONSOLE_API_PID=$pid"
  } >> "$GITHUB_ENV"
fi
echo "HSM_ADMISSION_LIVE=1"
echo "HSM_CONSOLE_API_PID=$pid"
