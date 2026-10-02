# Production-readiness teardown: Company OS (2026-09-30)

- **Scope:** a read-only review of committed HEAD `c8ca7073` on `main`. Some findings were first cited at `20068b00`, and the cited lines are the same in both commits.
- **Method:** I ran four parallel sweeps: state and migrations, Day-2 ops, telemetry and resource exhaustion, and security. I then re-checked every P0 and the load-bearing P1s myself with `git show HEAD:`.
- **What was not done:** nothing was built, run, deployed or load-tested. `git status` was identical before and after the sweeps. CI run results for HEAD were not checked, because `gh` is on the wrong account and returns 404.
- **Labels:** "Verified" means I read the cited lines at HEAD. "Agent-reported" means one sweep traced it and I did not re-read it. "UNVERIFIED" means nobody confirmed it.

---

## 1. Launch blocker list

### LB-1: The Console HTTP layer is a single shared credential, and one route lends it to anyone (Verified)

- `web/company-console/app/lib/cli-proxy-server.ts:8`
  - It accepts any string that matches `^Bearer [A-Za-z0-9_-]{32,512}$`.
  - Lines 17–20 then attach the host's `HSM_COMPANY_API_BEARER_TOKEN` and forward the caller's string as `x-hsm-principal-token`.
  - No route calls `verifyOperatorToken`, and there is no `middleware.ts`.
- `src/company_os/http_companies.rs:643-668` `list_companies`
  - Reads the raw pool with no principal check.
  - Returns every tenant's `context_markdown`, `webhook_url` and `hsmii_home`.
- Rust validates `x-hsm-principal-token` per handler, not centrally, so a junk token is never rejected on transport-only reads.
  - Agent-reported: roughly 560 `/companies/:company_id` route strings against 54 principal-bound read sites.
  - Agent-reported: `company_memory.rs:277` `list_memory` and `connectors.rs:2213` take no principal.
- `app/api/company/[[...path]]/route.ts:138-174`
  - Per-company scoping runs only if the browser sends the human-company cookie. Without it, the request goes upstream with the host bearer.
  - `operator-session/route.ts:48-60` stores the raw `OPERATOR_SECRET` as the session cookie, so logout cannot revoke anything.
- `next start -p 3050` has no `-H`, so it binds per Next defaults.
- **Attack:** `curl -H 'Authorization: Bearer aaaa…(32)' http://<console>:3050/api/cli-proxy/api/company/companies` returns every tenant. The memory read under `/companies/<id>/memory` then works for any of them.

### LB-2: A tenant-registered stdio MCP server is host code execution (Verified)

- `src/company_os/mcp_registry.rs:721-751`
  - `validate_stdio_command` allows `/bin/sh`: the charset permits `/`, and only `..` and shell metacharacters are refused.
  - `validate_stdio_args` allows `-c "<anything>"`.
- `src/company_os/mcp_transport.rs:104-123`
  - Spawns with `env_clear()`, then re-adds the parent `PATH`.
  - No sandbox, no binary allowlist, no kill switch.
- Register, trust and connect all require only `SCOPE_CONNECTORS` (`mcp_registry.rs:1193,1459`), so one principal does all three.
- `env_refs` is a denylist (`:758-794`) over the single process environment. The test at `:2989` asserts that `GITHUB_TOKEN` is resolvable.
- **Attack:** a tenant owner registers `/bin/sh -c '…'` and runs commands as the `hsm_console` user. That user can read `~/.hsmii/*.bearer` and other tenants' on-disk state.

### LB-3: No reversible production deploy: you cannot ship, roll back or restore with confidence (Verified)

- **No pipeline deploys anything.** `company-os-image.yml` pushes `:latest` and `:main` to GHCR on every push to `main`, gated only by `credential-contracts` (agent-reported).
- **Railway template is broken.**
  - `railway.toml:41` runs `hsm_console` with no `--host`, and `hsm_console_cli.rs:20` defaults the bind to `127.0.0.1`. The service is unreachable from Railway's network.
  - `railway.toml:8,23` health-checks the console at `/api/health`, and no such route exists under `web/company-console/app/api`.
- **Fly template is not production-ready.** `deploy/company-os/fly.toml` has a placeholder app name and `min_machines_running=0` with auto-stop. A stopped machine has no reclaimer or schedulers running, and SIGTERM strands in-flight effects (see S-1).
- **Upgrades take no backup.** `install.sh:1066-1069` `--upgrade` backs up only `.env`, and `install.sh` contains no `pg_dump`.
  - The API container migrates on boot. All 458 migrations are forward-only, with zero `.down.sql`.
  - `crates/company-os-core/src/database.rs:96,192` (`guard_unpublished_migrations`) refuses to start a binary that does not embed every applied version. This holds even with `AUTO_MIGRATE=0`.
  - So `--rollback` to the previous image crash-loops, and `rollback_install` (`install.sh:952-984`) logs "Restored…" without waiting for health.
- **Backups need a source checkout.** The only backup and restore scripts (`scripts/company_os_backup.sh`, `company_os_restore.sh`) shell out to `cargo run`, which needs the checkout and a Rust toolchain. No restore test, PITR drill or WAL check runs in CI.

---

## 2. State vulnerabilities

| # | Where | How state goes bad | Recoverable? | Status |
|---|---|---|---|---|
| S-1 | `tool_catalog.rs:1620→1636→1662`, `governed_effect.rs:269` | A native tool effect is committed as `running/prepared`, executed outside the transaction, then settled in a later transaction. A crash between those steps (SIGTERM, OOM, Fly auto-stop) leaves the row `running/prepared`. Direct calls set no `resume_lease_expires_at`. `reconcile_execution` only accepts `error/reconcile_required` (`reconciliation.rs:170`). No sweep exists. | **No:** stuck forever with an unknown outcome. | Verified (no reaper found by grep) |
| S-2 | `tool_catalog.rs:1620-1634` | The native path passes `idempotency_key: None` and mints a fresh UUID, so a client retry after a lost response runs the effect twice. | Duplicate side effect | Agent-reported |
| S-3 | `agent_chat_queue.rs:313-325`, `http_companies.rs:4922-4968` | An AgentChat turn runs inline in the request future. A browser close or the Next 30s proxy abort drops the future before `settle`/`release`. The `operator-chat` run stays `running`. `claim_tx` then refuses every new turn on that thread with "another AgentChat turn is still running", and claim expiry skips runs that are still `running`. No age-based sweeper covers `operator-chat` (`reconcile_stale_auto_dispatch_runs` covers only `hsm_auto`). | **No:** the thread is wedged until manual SQL. | Verified |
| S-4 | `http_ops.rs:4565`, migration `20260401123000` | `automation_jobs` claims `pending→running` with no lease, owner or `claimed_at`. Nothing resets `running`. The unique `(company_id, kind, idempotency_key)` index blocks a re-enqueue. SLA escalation for that task never fires. | **No** | Verified |
| S-5 | `gateway.rs:998,1058` | An outbox claim on the final attempt is reclaimed only while `attempt_count < max_attempts`. If the worker crashes on attempt 5 of 5, the row stays `claimed` forever and is neither sent nor reported failed. | No | Agent-reported |
| S-6 | `trigger_delivery.rs:396` | After the task-creating transaction commits, `UPDATE … last_delivered_at` is `let _ =`. A failed write re-delivers next tick and creates a duplicate task. Dedupe was not checked. | Duplicates | Verified (`let _` at HEAD) |
| S-7 | `http_companies.rs:5975-5990` | On news-digest failure, `agent_runs→error` and `tasks→blocked` are both `let _`. A failed write leaves the run `running` and the task `open`. | Partial | Agent-reported |
| S-8 | `http_worker.rs:2462-2490` | One transient lease-renewal error (pool timeout, statement timeout) is treated as authority loss, and in-flight work is cancelled. | Retried after the lease expires, but work is lost | Agent-reported |
| S-9 | `cli-auth-provision.ts:57-98`, `cli-auth-broker.ts:37` | CLI login mints an agent, N delegations and a 90-day refresh token across about 6+N separate commits with no compensation. The pending grant lives only in a `globalThis` Map. A failure partway, a Next restart, or a second replica leaves live 90-day credentials that nobody holds and nothing revokes. | **No reaper** | Verified (in-memory Map) |
| S-10 | migrations `20261001010000`, `20261001020000`; commit `c8ca7073` | Two migrations are dated tomorrow. Today's fix back-dates a migration so that fresh installs work, which means fresh-install order already differed from upgraded-DB order. No lint rejects a future-dated version or one below the head. A migration stamped `20260930…` that depends on `task_type_key` passes on migrated DBs and fails on fresh installs. | Fresh installs break | Verified (filenames and commit) |
| S-11 | `database.rs:119` | The migration provenance guard does `.unwrap_or_default()` on the `_sqlx_migrations` read. Any error, not just a missing table, becomes "nothing applied", and the guard silently skips its check. | Silent guard bypass | Agent-reported |
| S-12 | `execution-profiles-server.ts:28,53` | `operator_tier` and `power_mode` come from unsigned cookies mirrored from localStorage and are written into receipt metadata. The client decides what the audit trail records. | Audit integrity | Agent-reported |
| S-13 | 280 migration files, 0 `CONCURRENTLY` | Index builds run inside sqlx transactions, taking SHARE locks on hot tables (`tasks`) during boot-time migration. | Downtime, not corruption | Agent-reported |

**Dual authorities.**
- The Company OS run, task, tool and outbox state has one authority: Postgres.
- The harness-era file stores (`approvals.json`, `resume_sessions.json`, `checkpoints/`) are used only by the `hsm_a2a_adapter`, `investigate` and `coder_assistant` paths, not the `hsm_console` boot path. Keep it that way.
- The Beads Postgres projection reconciles every 120s only under the `beads-bridge` feature. It has no time-based reaper for operations stuck in `executing` (UNVERIFIED).

---

## 3. Maintenance debt

1. **God files.**
   - 17 Rust files exceed 5,000 lines: `src/main.rs` (15,067), `src/tools/registry.rs` (10,040), `src/company_os/http_worker.rs` (9,151), `http_ops.rs` (8,822), `src/tools/company_os_tools.rs` (8,055), `work_package_api.rs` (7,759), and others.
   - `src/company_os` alone is 525 files and about 484k lines.
   - `http_ops.rs` holds the admission bypass lists, the reconcilers, the automation-job runner and `db_err_json`. Every security change and every scheduler change collides in this one file.
2. **Error-handling drift.**
   - A correct helper exists: `http_helpers.rs:27-33` logs the error and returns an opaque message.
   - It is bypassed by the leaky `db_err_json` (`http_ops.rs:6102`, about 115 call sites), more than 10 module-local `db_err` copies, 66 inline `"error": e.to_string()` sites, and 278 `let _ =` in `src/company_os`.
   - Each new handler copies whichever pattern sits nearest.
3. **`scripts/company-os-up.sh`.**
   - 1,680 lines and 121 `HSM_*` variables.
   - The bare `cd web/company-console` at `:1649` leaks into supervisor restarts.
   - `down` kills port holders, and the detached supervisor respawns them.
   - `HSM_OPERATOR_AUTH_OPEN=1` is the default (`:1662`).
   - Dev runs a superuser `hsm:hsm` with no strict-security or fail-closed flags. Prod compose runs five NOINHERIT lane roles with them on. Dev-only bugs and prod-only bugs therefore hide from each other.
4. **Tests that exist but never gate a merge.**
   - 4 of 88 `tests/*.rs` targets run in CI.
   - 53 of 126 console `*.test.*` files are wired to no npm script (including `cli-auth-*`, which encodes the LB-1 bug as expected behaviour at `scripts/cli-auth-routes.test.mjs:87`).
   - 28 of 140 `scripts/*.test.*` files appear in no workflow, including supervision, launcher and backup-restore.
   - The `company-os.yml` path filter omits `src/lib.rs`, `src/llm/**`, `src/memory/**` and `src/eval/**`.
5. **Release gates run beside publishing, not before it.** `company-os-release.yml` runs in parallel with `company-os-image.yml` and `company-os-dist.yml`, and `publish-mcp` needs only the smoke jobs. Images have no `type=sha` tag, so a rollback target is found only in run logs (agent-reported).
6. **The dist publish step is probably dead.** `company-os-dist.yml:35` reads `if: env.DIST_REPO_TOKEN != ''`, but that variable is defined in the same step's `env:`, which is not in scope for the step's `if`. The step is likely always skipped while the job stays green. `install.sh` fetches compose from that repository's `main`, so installs can drift from the image. This is inferred from GitHub Actions semantics, not from a run.
7. **Toolchains are unpinned.** There is no `rust-toolchain.toml`, `.nvmrc` or `engines` field. CI builds on `stable`, clippy is pinned at 1.97.0, the Dockerfile uses `rust:1.93`, and `rust-version` says `1.84`. The console needs Node 22 or later (`--experimental-strip-types`), and nothing says so. There is no Dependabot or Renovate to move the SHA-pinned actions and digest-pinned images.
8. **Hotfix latency.** The release image builds with `CARGO_BUILD_JOBS=1`, which a workflow comment describes as "the better part of an hour". Then smoke runs, then the customer runs `install.sh --upgrade`. There is no fast path and no hot-patch runbook.
9. **Single on-call, unpushed `main`.**
   - `docs/company-os/OPERATIONAL_OWNERS.md` names one person for every role.
   - Local `main` is about 187 commits ahead of the local `origin/main` ref, which was last fetched 2026-09-16 and was not refetched. That work has never been through remote CI.

**Already solid (do not touch):**
- GitHub Actions are pinned by SHA, Docker base images by digest, and `Cargo.lock` has no git sources.
- Native agent runs and harness runs have leases, a reclaimer and a startup reconcile.
- Background loops run under `WorkerSupervisor`, which restarts a panicked loop.
- DB pools set `statement_timeout` and `idle_in_transaction_session_timeout`.
- The LLM client has timeouts, an idle watchdog and a 600s stream cap.
- axum's 2 MB body limit applies everywhere; nothing disables it.
- Migrations contain no `DROP COLUMN`, no `ALTER TYPE` and no duplicate versions.
- Concurrent boots are serialized by the sqlx advisory lock.

---

## 4. Telemetry blind spots and resource exhaustion

- **T-1: `/metrics` has no HTTP, LLM, tool or failure signal.** `hsm_http_requests_total`, `llm_requests_total`, `tool_executions_total` and `failures_total` are registered in `src/observability.rs:22-67` but only incremented in tests. The 60s snapshot log prints zeros.
- **T-2: Errors are not logged where they happen.**
  - `compose_console` has no `TraceLayer` and no request span.
  - `src/company_os` has one `info_span!`, at `http_worker.rs:5416`, carrying no `company_id` or `correlation_id`.
  - Logs are plain-text `fmt`.
  - Most 500s return `e.to_string()` to the client and log nothing server-side.
- **T-3: The trace chain breaks in four places.**
  - Next stamps `x-correlation-id`, and Rust writes it into ledger rows through a GUC. That part works.
  - (a) Rust never echoes the id on the response.
  - (b) No `traceparent` exists anywhere.
  - (c) The worker span lacks the correlation id.
  - (d) `otlp-telemetry` is in neither `default` nor `full`. Even when built, it is a ledger replay behind `HSM_OTEL_LEDGER_PROJECTION=1`, run as an unsupervised `tokio::spawn`.
- **T-4: No request timeout or concurrency limit.**
  - axum has no `TimeoutLayer` or `ConcurrencyLimitLayer`. Next `maxDuration` is 360s, the proxy aborts at 30s, and the LLM stream cap is 600s. These three limits disagree.
  - `code_mode_transport.rs:143` uses `Client::new()` with no timeout. `response.text()` is called with no size cap at `:158,265,282,331`.
  - `app/api/console/[[...path]]/route.ts:70` calls `fetch` with no signal.
- **T-5: Unbounded reads.**
  - `board.rs:447-481` `fetch_snaps` reads every `task_run_snapshots` row for the company on each board refresh, and that table grows with run history.
  - `list_projects`, `list_dri_assignments`, `list_task_handoffs` and `list_spawn_rules` have no LIMIT.
- **T-6: One tenant can starve the rest (Verified).**
  - `src/console/mod.rs:317-322` defines one global `llm_gateway_run_sem` with 4 permits.
  - Callers wait without limit on `acquire_owned().await`, so the "too many concurrent" 503 never fires under contention.
  - There is no per-tenant HTTP rate limit anywhere. The shared pool has 20 connections, and non-handler-owned mutations hold the admission transaction across the handler, which is 2 connections per mutation.
  - `company_capacity.rs:16-20` `available()` ignores `daily_budget_cents`.
- **T-7: Raw Postgres error text reaches the browser.** The Rust handlers return it (`db_err_json`, finding 3 of the security sweep), and the Next proxies stream it unchanged. The 503 from the company proxy also returns `upstream` and `detail: err.message`.

---

## 5. Minimal fixes (shortest path; no rewrites)

### Launch blockers

| Problem | Minimal fix |
|---|---|
| LB-1 cli-proxy | In `cli-proxy-server.ts`, before forwarding, resolve the token with a call to `/api/company/cli-auth/session`. On anything other than 200 return 401, and never attach the host bearer for an unresolved token. Change `cli-auth-routes.test.mjs:87` to expect 401, and add it to `npm test`. |
| LB-1 transport-only reads | In `compose_console`, add one axum layer: if `x-hsm-principal-token` is present and does not resolve, return 401. Make `list_companies`, `list_memory` and `list_trigger_subscriptions` call `require_company_read_principal`, and make `list_companies` filter to the caller's grants. |
| LB-1 operator cookie | Replace `op_token = OPERATOR_SECRET` with a random session id stored server-side (a Postgres row with TTL). Require a human-company principal on every `/api/company` forward instead of making it opt-in. |
| LB-2 stdio MCP | Add `HSM_MCP_STDIO_ALLOWED_BINARIES` (absolute paths), refuse every other binary at registration and at spawn, and default to empty. Require a different principal (owner or human) to `trust` than the one that registered. Replace the env_ref denylist with a `COMPANY_<id>_MCP_*` prefix allowlist. |
| LB-3 deploy | Pick one target. For Railway: `startCommand = "hsm_console --host 0.0.0.0"` and add `app/api/health/route.ts`. For Fly: real app name, `min_machines_running = 1`, `auto_stop_machines = "off"`. Add a `workflow_dispatch` deploy job that takes an image digest. Add `type=sha` to the image tags. |
| LB-3 upgrade and rollback | In `install.sh --upgrade`, run `compose exec -T postgres pg_dump -Fc` into the install directory before `up`, and refuse to continue if it fails. Make `--rollback` restore that dump together with the previous image digest, then wait for `/ready` before logging success. |

### State fixes

| Problem | Minimal fix |
|---|---|
| S-1 prepared effects | Add one supervised tick: `UPDATE company_tool_executions SET status='error', flow=jsonb_set(flow,'{governed_effect,state}','"reconcile_required"') WHERE status='running' AND flow#>>'{governed_effect,state}'='prepared' AND updated_at < now()-interval '10 min'`. This feeds the existing reconcile path. Call it once from the shutdown handler too. |
| S-2 native retry | Require `idempotency-key` on the native execute route, as OpenAPI and MCP already do. |
| S-3 chat wedge | Move the turn body into `tokio::spawn` and have the handler await the `JoinHandle`, so a client drop cannot cancel settle. Add a sweep: `operator-chat` runs `running` with `started_at < now()-15 min` become `error`. |
| S-4 automation_jobs | Migration: `ADD COLUMN lease_expires_at timestamptz`. Set it at claim. At the top of `process_due_automation_jobs`, return expired `running` rows to `pending`. |
| S-5 outbox final attempt | Sweep: expired claims at `attempt_count >= max_attempts` become `failed`, and append the receipt. |
| S-6, S-7 `let _` writes | Move `last_delivered_at` into the delivery transaction. Replace `let _ =` on run and task status writes with `if let Err(e) … tracing::error!` and propagate the error. Add a CI grep gate on `let _ = sqlx::query` in non-test `src/company_os`. |
| S-8 lease renew | Retry `PoolTimedOut` and `Io` until the lease expires. Treat only "not owner" or `RowNotFound` as loss. |
| S-9 CLI grant | Wrap `provisionCliGrant` and `approveDevice` in a try/catch that revokes the agent and tokens on failure. Move the pending grant to a Postgres row with TTL, plus a sweep that revokes unexchanged `companyos-cli-*` agents. |
| S-10 migration order | Add a CI check that every new migration version is at or before `now()` and above the current head on `main`. Back-dating needs an explicit allow-comment. |
| S-11 guard | Map only SQLSTATE `42P01` (undefined table) to "empty", and propagate every other error. |
| S-12 cookies | Stamp receipt metadata from cookies as `client_asserted`, or move power mode to the server-side session from LB-1. |

### Telemetry and abuse fixes

| Problem | Minimal fix |
|---|---|
| T-1, T-2 | In `compose_console`, add `TraceLayer` plus one `from_fn` middleware. It opens a span with `correlation_id` and `company_id`, records `hsm_http_requests_total` and duration by matched route, and echoes `x-correlation-id` on the response. |
| T-2, T-7 error bodies | Make `db_err_json` delegate to `http_helpers::db_err`, so it logs and returns `{"error":"internal","correlation_id":…}`. In the Next proxies, rewrite 5xx bodies and remove `upstream` and `detail`. |
| T-4 timeouts | Add `TimeoutLayer(120s)` on non-streaming routes. Build one shared `reqwest::Client` with connect and total timeouts and use it in `code_mode_transport.rs`. Give the console proxy fetch an `AbortSignal.timeout`. |
| T-5 unbounded reads | `fetch_snaps`: add `AND task_id = ANY($2)` limited to the board's tasks. Give the list endpoints `LIMIT` with the existing clamp pattern from `list_agents`. |
| T-6 fairness | Replace `acquire_owned().await` with `tokio::time::timeout(…, acquire)` that returns 429. Add a per-company sub-semaphore so one tenant holds at most `ceil(N/2)` permits. Add a tower rate limit keyed by principal hash. Include daily spend in `CompanyCapacityGuard::available`. |
| `/ready` starvation | The read-only pool has `statement_timeout=0` and also serves `/ready`. Give the health check its own `SET LOCAL statement_timeout='2s'`. |

### Recommended order

1. LB-1, LB-2. These are security patches of a few lines each and independent of each other.
2. S-3, S-4, S-1. Each is a sweeper: one SQL statement plus a supervised tick.
3. LB-3. Choose the deploy target, add the backup before upgrade, and make rollback health-gated.
4. T-1 and T-2 as one middleware.
5. Wire the dormant tests into CI so these regressions stay fixed.

## Not verified

- Whether any real deployment exposes port 3050 or 3847 off-host.
- CI results at HEAD.
- Whether the GHCR "make public" step in `company-os-image.yml:160-182` fails on every run.
- Whether the external gateway worker dedupes on `outbox_id`.
- PL/pgSQL `RAISE` contents that reach clients.
- `/proc/<ppid>/environ` readability from an MCP child on Linux.
- Load behaviour of T-6.
