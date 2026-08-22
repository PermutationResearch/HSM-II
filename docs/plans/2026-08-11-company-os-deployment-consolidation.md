# Company OS Deployment Consolidation Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Make the canonical Company OS Compose deployment the single verified deployment shape, remove stale infrastructure drift, and prove its build and runtime health when Docker is available.

**Architecture:** Keep the published pull-only stack in `docker-compose.company-os.yml`, with Postgres health gating, one-shot role bootstrap, API health gating, and a console that starts only after the API is healthy. Keep local source builds as an explicit root-level override in `docker-compose.build.yml`; validate the resolved Compose model in the infrastructure contract instead of coupling health semantics to the Dockerfile. Retire the incompatible legacy stack under `infrastructure/docker/` and update operational documentation to name the canonical files.

**Tech Stack:** Docker Compose v2, multi-stage Dockerfile, Bash contract checks, GitHub Actions, Node.js JSON parsing, Rust `hsm_console`, Next.js standalone console, PostgreSQL/pgvector.

---

### Task 1: Capture the deployment contract and reference inventory

**Objective:** Establish exact health, dependency, build-context, and documentation expectations before editing the shared worktree.

**Files:**
- Modify: `.dockerignore`
- Modify: `infrastructure/docker/Dockerfile`
- Read: `docker-compose.company-os.yml`
- Read: `docker-compose.build.yml`
- Read: `infrastructure/docker/Dockerfile`
- Read: `infrastructure/docker/docker-compose.yml`
- Read: `.github/workflows/company-os.yml`
- Read: `scripts/company-os-infra-contracts.sh`

**Step 1: Run the shared-tree and reference checks**

```bash
node scripts/shared-tree-doctor.mjs --attribute
rg -n --hidden --glob '!target/**' --glob '!.git/**' --glob '!docs/bugs/**' \
  'infrastructure/docker/docker-compose\\.yml|compose/company-os-build\\.yml|docker-compose\\.build\\.yml'
```

**Step 2: Record the preflight and risks in `tasks/todo.md`**

Preserve unrelated edits and migrations. Do not stage or reset the shared worktree. If Docker is unavailable, keep the build/runtime gate explicitly open rather than substituting static evidence.

**Step 3: Confirm the canonical model resolves with dummy validation secrets**

```bash
COMPANY_OS_SUPERUSER_PASSWORD=contract-superuser \
COMPANY_OS_MIGRATION_PASSWORD=contract-migration \
COMPANY_OS_RUNTIME_PASSWORD=contract-runtime \
COMPANY_OS_EXECUTOR_PASSWORD=contract-executor \
COMPANY_OS_RECONCILER_PASSWORD=contract-reconciler \
COMPANY_OS_READONLY_PASSWORD=contract-readonly \
COMPANY_OS_VCS_BROKER_PASSWORD=contract-vcs \
COMPANY_OS_API_TOKEN=contract-api \
docker compose -f docker-compose.company-os.yml config --quiet
```

Expected: exit 0; no daemon is required for this model check.

### Task 2: Make infrastructure contracts validate the resolved Compose model

**Objective:** Replace the stale Dockerfile healthcheck grep with executable assertions over the canonical Compose model.

**Files:**
- Modify: `scripts/company-os-infra-contracts.sh`
- Modify: `.github/workflows/company-os.yml`

**Step 1: Add dummy Compose validation inputs**

Use non-secret fixed values only inside the contract command. Resolve `docker-compose.company-os.yml` with `docker compose config --format json` so interpolation and service dependencies are checked together.

**Step 2: Assert the resolved service graph**

The contract must fail unless:

- `postgres.healthcheck` exists;
- `api.healthcheck.test` contains `/api/company/health`;
- `api` depends on `bootstrap` with `service_completed_successfully`;
- `console` depends on `api` with `service_healthy`.

**Step 3: Run the contract**

```bash
bash scripts/company-os-infra-contracts.sh
```

Expected: `Company OS infrastructure contracts: PASS`.

**Step 4: Point CI at the same contract**

Remove the duplicate bare `docker compose ... config --quiet` step or replace it with the contract helper so CI uses the same dummy-secret model validation and static assertions.

### Task 3: Retire the incompatible legacy Compose shape and repair documentation

**Objective:** Prevent operators from selecting a second, broken deployment with the wrong build context, port, exposure defaults, and obsolete sidecars.

**Files:**
- Delete: `infrastructure/docker/docker-compose.yml`
- Modify: `docker-compose.company-os.yml`
- Modify: `documentation/guides/DEPLOYMENT.md`

**Step 1: Replace the nonexistent build override path**

Change the local-build command in `docker-compose.company-os.yml` to:

```text
docker compose -f docker-compose.company-os.yml -f docker-compose.build.yml build
```

**Step 2: Remove live references to the retired file**

Point operational documentation to `docker-compose.company-os.yml` and, where a source build is intended, add `docker-compose.build.yml`. Leave historical audit records unchanged unless they are presented as current instructions.

The dated files under `documentation/reports/` are historical records and are
therefore intentionally not rewritten as part of this cleanup.

**Step 3: Delete only the stale legacy manifest**

The legacy file is not a compatibility wrapper: its `.` context resolves to `infrastructure/docker`, while the Dockerfile needs repository-root sources; it also publishes the API on 8080 and starts unrelated `ollama`, Prometheus, and Grafana services. Delete it after the reference scan confirms no live script depends on it.

**Step 4: Validate documentation and diff hygiene**

```bash
rg -n --hidden --glob '!target/**' --glob '!.git/**' --glob '!docs/bugs/**' \
  'infrastructure/docker/docker-compose\\.yml|compose/company-os-build\\.yml'
git diff --check
```

Expected: no live references and no whitespace errors.

### Task 4: Run the local review and read-only security audit

**Objective:** Review only the deployment slice, check for accidental exposure or secrets, and preserve an auditable report without modifying host state.

**Files:**
- Create: `~/Documents/2026-08-11-company-os-docker-exposure.md`

**Step 1: Run read-only exposure checks**

Inspect the canonical Compose ports, healthchecks, image tags, Dockerfile user/entrypoint, project manifests, and host listeners for ports 3050, 3847, 8080, 9000, 9090, 11434, and 3000. Do not install, start, stop, or remove anything as part of the audit.

**Step 2: Write the report**

Use the cyber-audit template. State the exact observed exposure and the limitation that Docker runtime was not checked if the daemon is unavailable.

**Step 3: Review the local deployment diff**

Use the GitHub code-review checklist against only the files changed for this slice. Check correctness, security, testing, performance, documentation, secret patterns, debug statements, and conflict markers. Do not post a GitHub review or alter unrelated dirty changes.

### Task 5: Prove the build and runtime health gate

**Objective:** Produce real Docker evidence for the same canonical model, without deleting existing volumes or touching unrelated stacks.

**Files:**
- Read: `docker-compose.company-os.yml`
- Read: `docker-compose.build.yml`

**Step 1: Check the daemon**

```bash
docker info
```

If unavailable, report the exact socket error and leave this task open. Do not claim build or health success.

**Step 2: Build the explicit local image**

```bash
COMPANY_OS_IMAGE=company-os:local \
docker compose -f docker-compose.company-os.yml -f docker-compose.build.yml build
```

Expected: the multi-stage API/console image builds successfully.

**Step 3: Start only the canonical project**

```bash
COMPANY_OS_IMAGE=company-os:local \
docker compose -p company-os-audit \
  -f docker-compose.company-os.yml -f docker-compose.build.yml up -d
```

Use an isolated project name and generated validation credentials; do not remove existing volumes or run broad cleanup.

**Step 4: Verify dependency and HTTP health**

```bash
docker compose -p company-os-audit -f docker-compose.company-os.yml ps
curl --fail http://127.0.0.1:3847/api/company/health
curl --fail http://127.0.0.1:3050/
```

Expected: Postgres healthy, bootstrap exited successfully, API healthy, console running, API health reports Postgres configured/ready, and the console returns successfully.

**Step 5: Preserve evidence and stop only the owned project**

```bash
docker compose -p company-os-audit -f docker-compose.company-os.yml logs --tail 200
docker compose -p company-os-audit -f docker-compose.company-os.yml down
```

Record any failure verbatim. The task is complete only after build and runtime evidence both exist; otherwise report the blocker and the exact next command.

## Verification record (2026-08-11)

- Static infrastructure contracts, Compose base/build resolution, shell syntax,
  and `git diff --check` passed.
- The local multi-stage image built successfully as `company-os:local` after
  the release-image migration allowlist and entrypoint were added. The Rust
  release build completed in 15m 40s under `CARGO_BUILD_JOBS=1`.
- A fresh isolated project on ports 3848/3051/55433 passed the full dependency
  chain: Postgres healthy, bootstrap exited 0, API healthy, and console running.
  `/api/company/health` reported `postgres_configured=true` and
  `postgres_ok=true`; the console followed its redirect to HTTP 200.
- An image-level probe confirmed the entrypoint injects exactly 323 versions
  derived from `migrations/*.sql`. Both audit projects were stopped with
  `down` without removing their volumes.
- The original audit volume was preserved and could not be reused with the new
  dummy superuser password; its bootstrap failure was authentication-only, not
  an image/runtime regression. A fresh volume supplied the clean runtime proof.
- Remaining deployment follow-up: pin the mutable published application image
  tag by release tag or digest for reproducible production operation.
