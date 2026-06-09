#!/usr/bin/env bash
# Static infrastructure contracts for the canonical Company OS path.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

fail() {
  echo "infra contract failed: $*" >&2
  exit 1
}

grep -q 'path = "/api/company/health"' deploy/company-os/fly.toml \
  || fail "Fly readiness must use the Postgres-aware Company OS health endpoint"

grep -q 'HSM_DOCKER_HEALTH_URL' infrastructure/docker/Dockerfile \
  || fail "Docker healthcheck must be configurable for the selected binary"

latest_artifact_constraint="$(
  rg -l 'company_memory_entries_artifact_type_chk' migrations/*.sql | sort | tail -1
)"
grep -q "'context_map'" "$latest_artifact_constraint" \
  || fail "latest artifact type constraint must preserve context_map"

if rg -n 'lsof .*xargs kill' scripts/company-os-harness.sh >/dev/null; then
  fail "canonical harness must not kill arbitrary listeners"
fi

if rg -n 'DB URL \(session\).*HSM_COMPANY_OS_DATABASE_URL' scripts/company-os-up.sh >/dev/null; then
  fail "startup output must not print a credential-bearing database URL"
fi
grep -q 'export HSM_SRT="${HSM_SRT:-0}"' scripts/company-os-up.sh \
  || fail "optional global SRT dependency must not be required by default"

grep -q 'HSM_NEW_OPERATOR_REUSE_EXISTING' scripts/company-os-new-operator-smoke.sh \
  || fail "new-operator smoke must require an explicit opt-in before reusing existing data"

if rg -n '\(cd .+ && npm install' scripts/company-os-up.sh >/dev/null; then
  fail "canonical startup must use lockfile-reproducible npm ci installs"
fi

grep -q 'trap cleanup_owned_stack EXIT INT TERM' scripts/company-os-harness.sh \
  || fail "canonical harness must clean up only the stack process it owns"

[[ -f .github/workflows/company-os.yml ]] \
  || fail "canonical Company OS CI workflow is missing"
grep -q 'scripts/company-os-sacred-loops.sh' .github/workflows/company-os.yml \
  || fail "canonical Company OS CI must exercise Postgres-backed sacred loops"
grep -q 'web/company-console/tsconfig.json' .github/workflows/company-os.yml \
  || fail "canonical Company OS CI must typecheck the operator console"

grep -q 'observability_router' src/bin/hsm_console.rs \
  || fail "hsm_console must expose operational health and metrics routes"

grep -q 'HSM_COMPANY_OS_AUTO_MIGRATE' src/company_os/mod.rs \
  || fail "Company OS must support separating production startup from migration execution"
grep -q 'migrate-only' src/bin/hsm_console.rs \
  || fail "hsm_console must expose an explicit migration-only rollout command"

echo "Company OS infrastructure contracts: PASS"
