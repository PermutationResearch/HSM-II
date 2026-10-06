#!/usr/bin/env bash
# Static infrastructure contracts for the Company OS path.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

fail() {
  echo "infra contract failed: $*" >&2
  exit 1
}

grep -q 'path = "/api/company/health"' deploy/company-os/fly.toml \
  || fail "Fly readiness must use the Postgres-aware Company OS health endpoint"

compose_model="$({
  COMPANY_OS_IMAGE=ghcr.io/permutationresearch/company-os@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
  COMPANY_OS_SUPERUSER_PASSWORD=contract-superuser \
  COMPANY_OS_MIGRATION_PASSWORD=contract-migration \
  COMPANY_OS_RUNTIME_PASSWORD=contract-runtime \
  COMPANY_OS_EXECUTOR_PASSWORD=contract-executor \
  COMPANY_OS_RECONCILER_PASSWORD=contract-reconciler \
  COMPANY_OS_READONLY_PASSWORD=contract-readonly \
  COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=contract-human-exchange \
  COMPANY_OS_VCS_BROKER_PASSWORD=contract-vcs \
  COMPANY_OS_API_TOKEN=contract-api \
    docker compose -f docker-compose.company-os.yml config --format json
} 2>&1)" || fail "canonical Compose config could not be resolved: $compose_model"

compose_errors="$({
  printf '%s' "$compose_model" | node -e '
    let input = "";
    process.stdin.on("data", (chunk) => { input += chunk; });
    process.stdin.on("end", () => {
      const errors = [];
      try {
        const model = JSON.parse(input);
        const services = model.services ?? {};
        const postgres = services.postgres ?? {};
        const api = services.api ?? {};
        const bootstrap = services.bootstrap ?? {};
        const consoleService = services.console ?? {};

        if (!postgres.healthcheck || !postgres.healthcheck.test) {
          errors.push("postgres.healthcheck is missing");
        }
        if (!api.healthcheck || !Array.isArray(api.healthcheck.test) ||
            !api.healthcheck.test.join(" ").includes("/api/company/health")) {
          errors.push("api.healthcheck.test must probe /api/company/health");
        }
        if (api.environment?.HSM_COMPANY_OS_ALLOW_IMAGE_MIGRATIONS !== "1") {
          errors.push("api must enable the release-image migration allowlist");
        }
        if (bootstrap.environment?.COMPANY_OS_HUMAN_EXCHANGE_PASSWORD !== "contract-human-exchange") {
          errors.push("bootstrap must receive a distinct human exchange password");
        }
        const exchangeUrl = api.environment?.HSM_COMPANY_OS_HUMAN_EXCHANGE_DATABASE_URL;
        if (typeof exchangeUrl !== "string" ||
            !exchangeUrl.startsWith("postgres://company_human_exchange_login:contract-human-exchange@postgres:5432/")) {
          errors.push("api must receive the dedicated human exchange database URL");
        }
        if (exchangeUrl === api.environment?.HSM_COMPANY_OS_DATABASE_URL) {
          errors.push("human exchange and runtime database URLs must be distinct");
        }
        if (!bootstrap.depends_on?.postgres ||
            bootstrap.depends_on.postgres.condition !== "service_healthy") {
          errors.push("bootstrap must wait for healthy postgres");
        }
        if (!api.depends_on?.bootstrap ||
            api.depends_on.bootstrap.condition !== "service_completed_successfully") {
          errors.push("api must wait for bootstrap completion");
        }
        if (!consoleService.depends_on?.api ||
            consoleService.depends_on.api.condition !== "service_healthy") {
          errors.push("console must wait for healthy api");
        }
        for (const [name, service, maxPids] of [
          ["api", api, 256],
          ["console", consoleService, 128],
        ]) {
          if (service.read_only !== true) errors.push(`${name} root filesystem must be read-only`);
          if (!Array.isArray(service.cap_drop) || !service.cap_drop.includes("ALL")) {
            errors.push(`${name} must drop all Linux capabilities`);
          }
          if (!Array.isArray(service.security_opt) ||
              !service.security_opt.includes("no-new-privileges:true")) {
            errors.push(`${name} must forbid privilege escalation`);
          }
          if (!Number.isFinite(service.pids_limit) || service.pids_limit <= 0 || service.pids_limit > maxPids) {
            errors.push(`${name} must have a finite PID ceiling no greater than ${maxPids}`);
          }
          if (typeof service.mem_limit !== "string" && !Number.isFinite(service.mem_limit)) {
            errors.push(`${name} must have a finite memory ceiling`);
          }
          if (!Number.isFinite(Number(service.cpus)) || Number(service.cpus) <= 0) {
            errors.push(`${name} must have a finite CPU ceiling`);
          }
          const tmpfs = Array.isArray(service.tmpfs) ? service.tmpfs : [];
          if (!tmpfs.some((mount) => String(mount).startsWith("/tmp"))) {
            errors.push(`${name} must mount /tmp as tmpfs`);
          }
        }
      } catch (error) {
        errors.push(`resolved Compose model is not valid JSON: ${error.message}`);
      }
      process.stdout.write(errors.join("; "));
      process.exitCode = errors.length > 0 ? 1 : 0;
    });
  '
})" || fail "canonical Compose health/dependency model is invalid: $compose_errors"

COMPANY_OS_IMAGE=ghcr.io/permutationresearch/company-os@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
COMPANY_OS_SUPERUSER_PASSWORD=contract-superuser \
COMPANY_OS_MIGRATION_PASSWORD=contract-migration \
COMPANY_OS_RUNTIME_PASSWORD=contract-runtime \
COMPANY_OS_EXECUTOR_PASSWORD=contract-executor \
COMPANY_OS_RECONCILER_PASSWORD=contract-reconciler \
COMPANY_OS_READONLY_PASSWORD=contract-readonly \
COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=contract-human-exchange \
COMPANY_OS_VCS_BROKER_PASSWORD=contract-vcs \
COMPANY_OS_API_TOKEN=contract-api \
  docker compose -f docker-compose.company-os.yml -f docker-compose.build.yml config --quiet \
  || fail "canonical Compose build override does not resolve"

latest_artifact_constraint="$(
  grep -l -E 'company_memory_entries_artifact_type_chk' migrations/*.sql | sort | tail -1
)"
grep -q "'context_map'" "$latest_artifact_constraint" \
  || fail "latest artifact type constraint must preserve context_map"

if grep -q -E 'lsof .*xargs kill' scripts/company-os-harness.sh; then
  fail "canonical harness must not kill arbitrary listeners"
fi

if grep -q -E 'DB URL \(session\).*HSM_COMPANY_OS_DATABASE_URL' scripts/company-os-up.sh; then
  fail "startup output must not print a credential-bearing database URL"
fi

grep -q 'export HSM_SRT="${HSM_SRT:-0}"' scripts/company-os-up.sh \
  || fail "optional global SRT dependency must not be required by default"

grep -q 'HSM_NEW_OPERATOR_REUSE_EXISTING' scripts/company-os-new-operator-smoke.sh \
  || fail "new-operator smoke must require an explicit opt-in before reusing existing data"

grep -q 'PG_SYSROOT' scripts/company_os_postgres_local.sh \
  || fail "local Postgres helper must document the pgvector macOS SDK override"

grep -q 'pg_config_invalid_sysroot' scripts/company_os_postgres_local.sh \
  || fail "local Postgres helper must detect invalid pg_config sysroots"

grep -q 'npm ci' scripts/company-os-up.sh \
  || fail "canonical startup must use lockfile-reproducible npm ci installs"

grep -q 'trap cleanup_owned_stack EXIT INT TERM' scripts/company-os-harness.sh \
  || fail "canonical harness must clean up only its owned stack"

[[ -f .github/workflows/company-os.yml ]] \
  || fail "canonical Company OS CI workflow is missing"

grep -q 'scripts/company-os-sacred-loops.sh' .github/workflows/company-os.yml \
  || fail "canonical Company OS CI must exercise Postgres-backed sacred loops"

grep -q 'web/company-console/tsconfig.json' .github/workflows/company-os.yml \
  || fail "canonical Company OS CI must typecheck the operator console"

grep -q 'observability_router' src/bin/hsm_console.rs \
  || fail "hsm_console must expose operational health and metrics routes"

grep -q -E 'HSM_COMPANY_OS_AUTO_MIGRATE' crates/company-os-core/src/database.rs src/company_os/mod.rs \
  || fail "Company OS must support separating production startup from migration execution"

[[ -x infrastructure/docker/company-os-entrypoint.sh ]] || \
  fail "release image migration entrypoint must be executable"

grep -q -E 'company-os-migration-allowlist' infrastructure/docker/Dockerfile \
  || fail "Dockerfile must package the exact release-image migration allowlist"

grep -q -E 'company-os-entrypoint' infrastructure/docker/Dockerfile \
  || fail "Dockerfile must install the release-image migration entrypoint"

grep -q -E 'HSM_COMPANY_OS_ALLOW_IMAGE_MIGRATIONS' docker-compose.company-os.yml \
  || fail "canonical Compose must expose the release-image migration switch"

grep -q 'migrate-only' src/bin/hsm_console.rs \
  || fail "hsm_console must expose explicit migration-only rollout command"

[[ -x scripts/company-os-agentchat.sh ]] \
  || fail "friendly Company OS AgentChat launcher must exist and be executable"

[[ -x scripts/company-os ]] \
  || fail "scripts/company-os must exist and be executable"

[[ -x company-os ]] \
  || fail "the public source-checkout company-os command must exist and be executable"

[[ -x scripts/company-os-desktop.sh ]] \
  || fail "the Zeron desktop launcher must exist and be executable"

[[ -x scripts/agentchat ]] \
  || fail "scripts/agentchat alias must exist and be executable"

grep -Fq 'WEB_LAUNCHER=' scripts/company-os \
  || fail "company-os must keep a configurable web launcher seam"

grep -Fq 'exec bash "$WEB_LAUNCHER" "$@"' scripts/company-os \
  || fail "company-os must delegate web startup to the friendly AgentChat launcher"

grep -Fq 'DESKTOP_LAUNCHER=' scripts/company-os \
  || fail "company-os must keep a configurable Zeron desktop launcher seam"

grep -Fq 'desktop)' scripts/company-os \
  || fail "company-os must expose the Zeron desktop command"

grep -Fq 'exec bash "$ROOT/scripts/company-os-agentchat.sh" "$@"' scripts/agentchat \
  || fail "scripts/agentchat must delegate to the friendly AgentChat launcher"

grep -q '/api/company/health' scripts/company-os-agentchat.sh \
  || fail "friendly launcher must check Company OS API health"

grep -q 'start_hsm_console_until_ready' scripts/company-os-up.sh \
  || fail "Company OS startup must retry hsm_console until the API is ready"

grep -q 'HSM_CONSOLE_STARTUP_RETRIES' scripts/company-os-up.sh \
  || fail "Company OS startup retry count must be configurable"

grep -q '/api/agent-chat-runtime' scripts/company-os-agentchat.sh \
  || fail "friendly launcher must check AgentChat runtime health"

grep -q '/workspace/start' scripts/company-os-agentchat.sh \
  || fail "friendly launcher must open the canonical Workspace start path by default"

grep -q 'is_repo_pid' scripts/company-os-agentchat.sh \
  || fail "friendly launcher must identify repo-owned listeners before stopping processes"

grep -q 'repo-owned' scripts/company-os-agentchat.sh \
  || fail "friendly launcher must explain repo-owned listener behavior"

if grep -q -E 'lsof .*xargs kill|xargs .*kill|kill .*\$\(lsof' scripts/company-os-agentchat.sh scripts/company-os scripts/agentchat; then
  fail "friendly launcher must not kill arbitrary listeners through broad lsof/xargs patterns"
fi

echo "Company OS infrastructure contracts: PASS"
