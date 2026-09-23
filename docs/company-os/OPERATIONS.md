# Company OS operations

## Local-first startup

The supported operator entrypoint is:

```bash
bash scripts/company-os-up.sh
```

It requires Rust, Node.js/npm, and reachable Postgres or Docker. The default provider is
OpenRouter; without `OPENROUTER_API_KEY` the workspace still starts UI/API-only and agent turns are
unavailable until a key is configured. `HSM_COMPANY_OS_ALLOW_DEGRADED=0` restores the strict
refusal (the container install sets it at its credential boundary); an explicitly selected vLLM
lane still requires a reachable endpoint unless `HSM_COMPANY_OS_ALLOW_DEGRADED=1`.
CI and diagnostics can set `HSM_COMPANY_OS_IGNORE_ENV_FILES=1` to prove behavior without inheriting
developer-machine secrets or overrides.

Anthropic `srt` is optional. Enable it explicitly with
`HSM_SRT=1 HSM_TOOL_SANDBOX=srt`; the default does not require a globally installed npm tool.

## Health and observability

`hsm_console` exposes:

- `/api/company/health`: canonical product readiness, including Postgres.
- `/health` and `/ready`: component health for Postgres and disk capacity.
- `/live`: process liveness.
- `/metrics`: Prometheus text output.

Deployment health checks must use `/api/company/health` or `/ready`, not process liveness.

## Migration rollout

Local startup applies migrations by default. Production should separate migration execution from
application rollout:

```bash
HSM_COMPANY_OS_DATABASE_URL=postgres://... hsm_console --migrate-only
HSM_COMPANY_OS_AUTO_MIGRATE=0 HSM_COMPANY_OS_DATABASE_URL=postgres://... hsm_console --host 127.0.0.1 --port 3847
```

Fly uses this pattern through its release command. Migrations are forward-only; take a database
backup before rollout. Runtime-policy and promotion rollback do not replace database restore.
Bind to `0.0.0.0` only behind a production ingress layer that terminates TLS and enforces auth.

Production database credentials are lane-specific: migration owner, runtime,
trusted executor, reconciler, and read-only. The role matrix, receipt-chain,
tenant-RLS transaction contract, cluster-role provisioning/restore steps,
residual limitation, rollout sequence, and break-glass procedure are defined in
[`DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md`](./DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md).

## Smoke safety

`bash scripts/company-os-harness.sh smoke` refuses to kill existing port listeners and cleans up
only the stack process it starts. The new-operator smoke creates an isolated company/task by
default. Set `HSM_NEW_OPERATOR_REUSE_EXISTING=1` only when intentionally testing existing data.

## Release gate

Before tagging:

```bash
bash scripts/company-os-infra-contracts.sh
bash scripts/company-os-truth.sh
bash scripts/cargo-reliable.sh check -p hyper-stigmergy
bash scripts/company-os-sacred-loops.sh
npx tsc -p web/company-console/tsconfig.json --noEmit
bash scripts/company-os-harness.sh smoke
```

The `Company OS` CI workflow covers infrastructure contracts, routes, Console checks, migrations,
sacred loops, and the deployable Docker image. The OpenRouter smoke is an explicit manual CI lane
because it requires a repository secret.

## Browser harness

Console UI verification uses the Codex in-app browser harness, not a generic external browser
runner. The supported browser id is `iab`, with snapshot-first Playwright locator discipline and
stable `data-testid` anchors on `/workspace/start`.

See **`docs/company-os/BROWSER_HARNESS.md`** before adding browser smoke coverage for first-run,
trust-summary, or beginner-route regression checks.

## Endpoint telemetry

Endpoint security telemetry is optional and separate from product/browser smoke. Use
**`docs/company-os/ENDPOINT_SECURITY_TELEMETRY.md`** and
`bash scripts/security-endpoint-telemetry-smoke.sh` to detect Windows, macOS, or Linux telemetry
capability and write `runs/security/endpoint-telemetry-smoke.json`.

## Agent red-squigglies

Use **`bash scripts/agent-red-squigglies.sh`** as a warning-only PostToolUse check after agent edits.
It keeps common Company OS drift visible in context: package-manager mismatch, source changes without
nearby tests, direct edits to generated files, beginner-path lab leaks, onboarding changes that need
browser smoke, and MCP-before-skill/script overreach.

The design note is **`docs/company-os/AGENT_CONTEXT_AND_RED_SQUIGGLIES.md`**.

## Engineering command runbooks

- [`GOVERNED_BEADS_OPERATIONS.md`](./GOVERNED_BEADS_OPERATIONS.md)
- [`RELIABLE_RUST_VERIFICATION.md`](./RELIABLE_RUST_VERIFICATION.md)
- [`AGENT_CONTEXT_AND_RED_SQUIGGLIES.md`](./AGENT_CONTEXT_AND_RED_SQUIGGLIES.md)
- [`FRONTEND_BUILD_AND_PREVIEW.md`](./FRONTEND_BUILD_AND_PREVIEW.md)
- [`SAFE_LOCAL_POSTGRES_DIAGNOSTICS.md`](./SAFE_LOCAL_POSTGRES_DIAGNOSTICS.md)
- [`CORPUS_QUALITY_BASELINE_2026-08-23.md`](./CORPUS_QUALITY_BASELINE_2026-08-23.md)
- [`CORPUS_DATASET_READINESS.md`](./CORPUS_DATASET_READINESS.md)
- [`CORPUS_PROGRAM_STATUS.md`](./CORPUS_PROGRAM_STATUS.md)

## Execution Harness

Use **`docs/company-os/EXECUTION_HARNESS.md`** as the reliability and ownership discipline for Company OS work. The machine-readable checklist is **`config/company-os-execution-harness.json`**. It keeps success questions, done criteria, value links, proactive communication, shipping cadence, accountability, and anti-pattern responses outside beginner routes while making them reusable by agents and operators.
