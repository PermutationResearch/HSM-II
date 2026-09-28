# Company OS market-launch review (2026-09-23)

**Verdict: reshape.** This is SKU (3), a self-hosted, single-company coding and operations harness on a strong Postgres ledger. It is not a Persistent Bot (2). The public install cannot complete for an anonymous user today. The newest kernel primitives have zero production rows, and this environment has no successful agent run in the last 7 days.

**Method.** Read-only review of `main` at `6e38ceb8`, plus 145 uncommitted paths from other sessions (findings say when they depend on those). Five read-only reviewers covered surfaces, kernel, tools/MCP, enterprise/security and the bot surface; I re-verified every verdict-changing claim. Live checks ran against the running stack (`:3050`, `:3847`) and the shared database `hsm_company_os`. Public endpoints got header-only requests. Nothing was built, started or stopped. This builds on `claudedocs/COMPANY_OS_HOSTILE_REVIEW_2026-09-22.md`; its P0 status is re-verified on `main` in §6.

**Usage evidence in this environment:**

| Signal | Value |
|---|---|
| Agent runs, last 7 days | 18 (all `external_adapter`: 13 error, 5 cancelled, 0 success) |
| Last model-gateway call | 2026-08-28 |
| Last run trace | 2026-08-25 |
| Last task event | 2026-09-14 |
| Last AgentChat message | 2026-05-12 |
| Executable plans registered / plan evidence events | 0 / 0 |
| Evidence-backed memory revisions (`memory_revs`) | 0 (707 live memory rows, all unverified assertions) |
| Background jobs / AgentChat queued inputs | 0 / 0 |

---

## 0 Map

### Surfaces vs the Grok split

| Surface | Entry | For | Ships today? | Grok analog |
|---|---|---|---|---|
| CLI launcher | `./company-os` → `scripts/company-os` | developer on a source checkout | **No on `main`.** Root shim is untracked; the multi-verb dispatcher is an uncommitted diff. Both exist on unmerged branch `fix/review-p0s` (`5171cfe6`). | Build (partial) |
| One-line installer | `curl -fsSL https://raw.githubusercontent.com/HSM-II/company-os-install/main/install.sh \| bash` (README.md:24-27) | anyone | **No.** Script answers 200, but the image it pulls, `ghcr.io/permutationresearch/company-os:latest` (install.sh:25), refuses anonymous pulls (403). | Build / self-hosted |
| Web console | `http://127.0.0.1:3050/workspace/start` (`next dev`) + `hsm_console :3847` | operator | Local only. Operator routes run OPEN (launcher sets `HSM_OPERATOR_AUTH_OPEN=1`, company-os-up.sh:1641-1643). | Chat + Admin |
| Zeron desktop | `company-os desktop` | operator, macOS arm64 | Canonical (ADR 0004). Source is `external/company-os-desktop`, not tracked by this repo; signed release gated (CANONICAL_PRODUCT_PATH.md:9). | Bot *client*, no bot computer |
| Electron console desktop | `web/company-console-desktop` | undocumented | Orphan; referenced only by CI. | none |
| AgentChat | console chat routes | operator | Code present. Its completion sweep has failed every tick since 2026-09-22 (§6 row 7). | Chat |
| Company OS MCP server | `npx --yes @hsm/company-os-mcp-server` (services/company-os-mcp-server/README.md) | MCP hosts | **No.** npm returns 404 for the package. Runs from source only. | Tools API (agent side) |
| SDK + OpenAPI | `company-os-sdk` submodule (Python, TypeScript, 1,509-line OpenAPI) | developers | Pinned `9378719`. Route parity with `crates/company-os-api` unverified. | Tools API |
| Chat gateways | `services/company-os-gateway-transports` (Telegram, Slack, Discord) | operator | Real code; not started by the installer; needs a hand-written 0600 bindings file. | Chat plugin |
| Voice | `/workspace/voice` (config/FREEFLOW_COMPANY_OS.md) | operator | Speech-to-text dictation only. No TTS, barge-in, latency work or pricing. Not marketed. | Voice (not claimed) |
| Packs / registry | `company-os pack \| registry` | pack authors | Requires a cargo build. `install`/`deploy` are explicit stubs (crates/company-os-pack-cli/src/main.rs:28-49). | Marketplace (none) |
| Admin / governance | console `costs`, `runtime`, `operate`, `trace` pages; kill switches | operator | Single-tenant. Kill-switch table has never held a row. | Enterprise (partial) |
| Cloud bot VM | none | — | None. `agent-substrate` is opt-in and needs an operator-provided cluster (docs/company-os/AGENT_SUBSTRATE_SANDBOX.md). | Bot (missing) |
| `hsm_api` | `src/bin/hsm_api.rs` | research | Legacy HSM-II research API, not Company OS. Confusable. | none |

### Runtime (source checkout, observed with `ps` and `lsof`)

```
launchd ── postgresql@16 :5432            (Homebrew service; company-os does not start it)

company-os-up.sh (bash supervisor, detached, ppid 1)
├── target/debug/hsm_console --port 3847  API, ledger, every background loop in-process
├── next dev -p 3050                      Company Console; operator routes OPEN
├── services/claude-harness        :3848
├── services/executor              :3849  TS/Python sandbox (Seatbelt on macOS, Landlock/seccomp on Linux)
├── services/agent-chat-harness    :3850
└── scripts/sync-br-bv-company-os.mjs --watch

node services/company-os-host-recovery/server.mjs   (separate process)
Zeron (when launched) reads HSM_COMPANY_ID from a binding file (.env.br-bv.local),
not from the running console, so browser and desktop can point at different companies.

Data: ~/.hsmii (API bearer, keys, credential vault, logs, pg-wal-archive), ~/.hsm/company-packs
Installed profile: docker compose (postgres, runtime, console with NODE_ENV=production)
```

### Function inventory (runner, jobs, memory, auth, billing, CLI)

| Area | Function | Mutates | Returns |
|---|---|---|---|
| runner | `execute_worker_inner_for_surface_timed` (http_worker.rs) | runs, task_events, envelope | dispatch result; default backend `HSM_NATIVE_WORKER_ID` (:5317-5323) → `EnhancedPersonalAgent` (:7019) |
| runner | `execute_coding_worker_in_workspace` (coding_worker_runtime.rs:2623) | subprocess, task_events | `RlmWorkerRun`; TTL 15 min default (:85-87) |
| runner | `run_admitted_agent_chat_inner` (http_companies.rs:4970) | agent_chat_inputs, chat_thread_messages | HTTP response |
| runner | `execute_executable_plan` / `replay_executable_plan` (executable_plan_runtime.rs:451, replay.rs) | task_events | run result / derived cursor |
| runner | `BashTool::execute` (shell_tools.rs:266) | filesystem (Docker copy inside a gateway, host otherwise) | stdout/stderr/code |
| jobs | `background_jobs::create` (background_jobs.rs:198) | company_os_background_jobs | job row |
| jobs | `reconcile_orphans` (background_jobs.rs:558) | job rows → `lost` | count; never resumes |
| jobs | `wake_in_tx` (work_wake.rs:134) | `pg_notify` in caller's transaction | () |
| jobs | deferred job spawn (background_job_tool.rs:279) | in-process `sleep` | lost on restart |
| memory | `admit_and_insert_memory_tx` (memory_arbitrator.rs) | memory, quarantine, admission receipts | stored or candidate |
| memory | `review_candidate_tx` (memory_review.rs) | governance_events, memory_revs, memory | verified revision or refusal |
| memory | `verify_replay_tx` (governance_revisions.rs) | none | predicate result, no model |
| auth | `verifyOperatorToken` (web/company-console/app/lib/auth.ts) | none | open / closed / verified |
| auth | `revoke_principal_token` (work_package_api.rs:2888) | principal tokens | HTTP response |
| auth | `tool_decision_from_contract` (effective_guardrails.rs:324) | none | allow / prompt / deny from a sealed contract |
| auth | `action_safety_mode` (http_onboarding.rs:479) | none | string tier from a hand-kept name list |
| billing | spend summary (web/company-console/app/workspace/costs/page.tsx) | none | spend vs agent budget |
| billing | `llm_gateway_events` writer | llm_gateway_events | 2,696 rows, 35.7M tokens, `cost_usd` total $0 |
| CLI | `company-os up \| desktop \| status \| down` (scripts/company-os) | processes, logs | one URL line; no `--json` |
| CLI | `company-os doctor` | none | text or `--json` |
| CLI | `company-os install \| upgrade \| rollback \| uninstall \| purge` | docker stack, volumes, desktop app | log lines; no `--json` |

---

## 1 Market verdict

**Reshape.** Not ship, not a public beta.

- **What it actually is:** a self-hosted, single-company coding and operations harness with a Postgres governance ledger and a local operator console. That is Grok Build class with an enterprise-leaning ledger, not Grok Bot.
- **Why it is not a Bot:** every agent runs inside one `hsm_console` process on the user's machine and shares one desktop-control adapter (desktop_control/local_adapter.rs:352). Per-bot compute exists only as opt-in `agent-substrate` against an operator-provided cluster. `hsm_daemon` is presence-only (src/bin/hsm_daemon.rs:1-8), and background jobs are lost on restart.
- **What is genuinely strong:** about 60 event-sourced aggregates with version-checked SQL replay (`company_replay_*`), hash-chained terminal receipts, typed effect admission (`tool_decision_from_contract`), deferred tool discovery (a default AgentChat turn discloses only `tool_search`), signed extensions, a gated MCP tool-promotion lane, and a human-reviewed memory publication path.
- **Limited beta possible:** a design-partner, self-hosted, single-company deployment with an operator present, after P0 items 1–7 in §10 land and the evidence claims have one real end-to-end run behind them.

---

## 2 Golden path

| Step | Result | Evidence |
|---|---|---|
| One-line install | **FAIL** | Public command is a `.sh` via `curl \| bash`. Script 200, image 403 anonymously. |
| Source entrypoint on `main` | **FAIL** | `./company-os` untracked; dispatcher uncommitted; lives on unmerged `fix/review-p0s`. |
| `company-os` on a warm stack | **PASS** | Prints exactly `company-os: http://127.0.0.1:3050/workspace/start`. |
| `company-os` cold | **FAIL** (code trace, not re-run) | 30 s wait orphans the build; needs a provider key or `HSM_COMPANY_OS_ALLOW_DEGRADED=1` (company-os-up.sh:987-1002); needs Postgres pre-installed. Unchanged on `main`. |
| Idempotent second start | **PASS** (code trace, not re-run) | `stack_healthy` short-circuit (company-os-agentchat.sh:220-224). |
| `company-os desktop` | **PARTIAL** | Opens Zeron and `--status` prints one URL; workspace comes from a binding file, not the console; macOS arm64 only. |
| `company-os down` | **FAIL** | Kills port listeners; the bash supervisor respawns them (prior review; unchanged on `main`). Fix on branch `e31a434c`. |
| Token in URL / session | **FAIL** | Local: no token, operator routes answer 200 (`/api/company-session`, `/api/human-session`). Installed: `NODE_ENV=production` and no `OPERATOR_SECRET` from the installer, so every operator route refuses. |
| No env ritual | **FAIL** | Key-or-degraded flag; Postgres assumed. |

**Current help (exact):**

```
Company OS

Usage:
  company-os [up]                 Start or reuse the local workspace and open it.
  company-os desktop              Start or reuse Company OS through the Zeron desktop app.
  company-os status               Print the workspace URL when it is ready.
  company-os down                 Stop local services started from this checkout.

The ready output is exactly one workspace URL. `company-os` daemonizes its
local services; use `company-os down` to stop them. `company-os desktop`
focuses the installed Zeron app, which owns its own service lifecycle.

Advanced:
  company-os up --no-open|--force-restart|--smoke
  company-os install|upgrade|rollback|uninstall|purge [options]
  company-os pack|registry|doctor|external-runner [options]
```

The verbs are right. The gap is behavioral: a tokenized first-open URL, degraded start without a key, `down` that stops the process group, a progress line during a cold build, a production console build instead of `next dev`, and `--json` on `status`.

---

## 3 Ready-to-market checklist

| Item | Y/N | Evidence |
|---|---|---|
| One-line install + one-line open | **N** | Image 403; `.sh` is the public command; source shim untracked on `main`. |
| Auth: user owns credentials, bot stores no passwords, 2FA handoff | **PARTIAL** | OAuth PKCE lands tokens in a vault (connector_oauth.rs:888,930); Argon2id + AES-GCM vault (credential_vault.rs). `hsm_creds broker inject` materializes plaintext env vars (creds/broker.rs:77). No 2FA handoff for third-party sign-in. WebAuthn gates approvals, not bot logins. |
| Isolation per user or per bot | **N** | One machine, one desktop adapter, one console process. 263 of 453 scoped tables have no RLS (tenant inventory, head `20260922030000`). Threat model keeps shared hosting closed (TM-03). Not documented as a customer-facing limitation. |
| Plan-and-approve before irreversible writes | **PARTIAL** | Typed `EffectClass` with Financial/Communication/Destructive classes and a sealed-contract decision (extension.rs:445-457, effective_guardrails.rs:324). A second hand-kept string list (http_onboarding.rs:479). Tool approvals on `main` are a JSON file polled every 1.5 s (harness/approval.rs). Browser tools have no approval gate. |
| Diffs for code, screenshots/log for UI | **PARTIAL** | Edit digests exist; edit receipts are uncommitted (file_tools.rs). Desktop observations carry a screenshot digest (desktop_control.rs:1552); browser screenshots are opt-in. No clips. |
| Audit: who, which bot, step, evidence id, timestamp | **PARTIAL** | `governance_events` has actor, action, subject, time (423,883 rows). No sequence column, no step or evidence id columns. `company_governed_execution_admissions` has 0 rows. |
| Action recording off by default, retention cap, scrub | **N** | No screen or command recording exists. Redaction exists (work_package_governance.rs:272,286). No retention cap for command logs. |
| Kill / pause / revoke | **PARTIAL** | Interrupt/Cancel/Stop and six revoke paths exist (runtime_control_protocol.rs:355-374). No pause-and-resume. Kill switches never exercised (0 rows). |
| Billing meter visible in product | **PARTIAL** | Token rows and a costs page exist. Every recorded cost is $0 (free model). No VM-minute or tool-call meter, no invoicing. |
| Status page with one URL | **PARTIAL** | Typed run status (run_status.rs). Two pages (`/workspace/runtime`, `/workspace/operate`), no single status URL. |
| Headless / CI mode | **Y** | `external-runner`, harbor wrappers, `--json` on evaluation binaries. |
| Public limits | **N** | Only code constants (context 272k/32k, manager.rs:113,133; worker TTL 15 min). No fan-out or subagent limits published. |
| ToS + data flow | **N** | No customer ToS. `docs/security/company-os-data-lifecycle.md` is self-marked unapproved. |
| Skills/marketplace signed or hashed; promote is a reviewed write | **Y (code) / unexercised** | Ed25519-signed extensions required in production admission (extension_trust.rs:103-164, extension_platform.rs:590-645); trace-to-skill lane needs a distinct verifier and a rerun (trace_skill_promotion.rs); MCP tools refuse until promoted (mcp_registry.rs:2092). 0 of 9 discovered MCP tools ever promoted. |
| Support: log export, trace id in UI | **PARTIAL** | Trace id per row in `/workspace/trace` (ExecutionTracePanel.tsx:41-46). No single run export on `main` (a read-only `company-os run <id>` exists on the unmerged branch). |

---

## 4 Three claims

**Like at most one: the Postgres event log, for aggregates.** It is the only claim with production weight.

| Claim | Verdict | Why |
|---|---|---|
| **1 Evidence** | **Mechanism implemented; theater as a production claim** | Model-free predicate replay over retained, hash-verified task-event bytes, an offline `replay-evidence` binary, and retained self-improvement outputs all exist and are tested in isolation. In production: 0 plan evidence events, 0 `memory_revs`, 0 registered plans. The predicate proves only its encoded proposition over artifact bytes; binding it to the claim's meaning is left to the human reviewer. Tool output is truncated without a hash (prior review, http_worker.rs:7341-7369). |
| **2 Governance-as-write** | **Implemented for memory, missing elsewhere** | Memory: review by default, labels grant nothing, human owner/admin reviewer distinct from author, parent-digest check, atomic candidate→review→commit events, append-only triggers (verified with trigger probes on a scratch database). Missing: tool approvals are a JSON file; archive needs no reviewer; skills are written from 10+ places; 707 live memory rows predate the lane and stay unverified. |
| **3 Postgres DAG** | **Implemented for aggregates, missing for execution** | About 60 `company_replay_*` folds with version checks; plan recovery now folds events and ignores checkpoints. Missing: `governance_events_stored` has no sequence; jobs, deferrals and approval waits live in process memory; code-mode checkpoints are still authority; plan steps are not rows. |

**Rejected patterns found:** none of vector-governance (vectors are projections, handbook embeddings are fenced by content digest and embedding space) or dump-all schemas. A self-promoting self-improvement path existed (6 daemon-approved applies, 2026-08-19 to 08-26) and was retired on 2026-09-16 (`a9adf7f8`). Extraction memory and fake git-diff edits: none found; the edit gap runs the other way, bash writes outside an admitted gateway are made and not reported.

---

## 5 Scorecard (0–5)

| Area | Score | Reason |
|---|---:|---|
| Open | **1** | Warm reuse and one URL work. Anonymous install fails; shim untracked on `main`; no token; key-or-exit; `down` respawned. |
| Isolation | **1** | Docker bash sandbox and Seatbelt/Landlock exist for admitted runs; everything else shares one machine, one desktop, one process; 263 tables without RLS. |
| Plan-approve | **2** | Typed effect classes and sealed contract decisions are real; approvals on `main` are a polled JSON file; a parallel string list; browser actions ungated. |
| Jobs / async | **2** | Transactional `pg_notify` wake is correct. Jobs lost on restart, deferrals are in-memory sleeps, 15-minute worker TTL, 0 jobs ever run, chat-completion sweep failing 1,650 times. |
| First-class writes | **2** | Digest compare-and-swap in edit tools; receipts uncommitted; bash bypass outside the gateway. |
| IL check | **1** | `ExecutablePlanV1` is bounded, digest-sealed and checked, but opt-in and never used (0 plans). |
| Evidence replay | **2** | Correct, model-free, tested; 0 production rows. |
| Write governance | **2** | Memory lane is real and enforced by triggers; approvals, archive and skill writes are not. |
| Event SoR | **3** | Tested aggregate replay and receipt chain; no global sequence; execution state outside. |
| Cache honesty | **2** | Plan checkpoints derived; handbook vectors fenced; memory-row vectors unfenced; code-mode checkpoints authoritative. |
| Traces | **2** | Rich trace schema and trace ids in the UI; traces 29 days stale; truncated tool output without hashes; OTel opt-in. |
| Skills / MCP | **3** | Search/describe by default, signed extensions, MCP promotion gate, reviewed trace-to-skill; npm package 404; 19 of 23 MCP writes lack a CLI twin. |
| Billing / admin | **1** | $0 recorded cost, no invoicing, unexercised kill switches, no published limits or ToS. |
| Bitter-lesson | **1** | Default task worker parses tool calls from text with keyword gates; four agent loops; about 68K lines of dormant research architecture (prior review). |

**Persona conflicts (each is a finding):**
- **Sandbox default vs bash as instrumented fallback.** The Docker bash sandbox activates only inside an admitted company gateway (pre_write_guardrails.rs:159-161). Outside it, bash is host bash with no edit evidence, so both personas fail on the same path.
- **One IL vs swappable harness.** Three adapter families plus the vendor-CLI shim make the harness swappable, and each lane dispatches tools its own way. That is exactly why no single IL exists.
- **Kernel refuses without an LLM vs the executor's judge.** Effect admission is typed. An uncommitted `services/executor/src/kernel-judge.ts` adds a model-backed stop/continue judge inside code-mode sessions.

---

## 6 Function table

Status on `main` re-verified today unless noted. "Branch" means a fix exists on unmerged `fix/review-p0s` whose Rust tests have not run.

| # | Path | Function | Issue | Persona | P | Done means |
|---|---|---|---|---|---|---|
| 1 | install.sh:25 | `DEFAULT_IMAGE` | Image refuses anonymous pull (403); install cannot complete | vercel | **P0** | `docker pull` of the default image succeeds from a clean CI runner with no credentials. |
| 2 | install.sh + docker-compose.company-os.yml:172 | console env | Production console with no `OPERATOR_SECRET`: every operator route refuses; no doc names the fix | vercel | **P0** | Installer generates the secret and prints a first-open URL that establishes an authenticated session. |
| 3 | scripts/company-os-up.sh:1641-1643 | console start | Local operator auth auto-set OPEN; `/api/company-session` answers 200 without a token | can1357 | **P0** | No operator route answers 200 without a session; test goes red on current code. |
| 4 | company-os, scripts/company-os | launcher | Root shim untracked on `main`; dispatcher uncommitted (branch `5171cfe6`) | vercel | **P0** | `git show main:company-os` succeeds and README steps run on a fresh clone. |
| 5 | scripts/company-os-agentchat.sh:181; up.sh supervisor loop | `stop_repo_listeners` | `down` kills listeners; supervisor respawns them (branch `e31a434c`) | vercel | **P0** | Lifecycle test: no listener and no supervisor 10 s after `down`. |
| 6 | scripts/company-os-up.sh:987-1002 | `ensure_selected_provider` | No key exits 1 unless a flag is set | vercel | P1 | Default start is degraded and the UI offers provider setup. |
| 7 | src/company_os/agent_chat_completion.rs:180-182 | completion sweep discovery | Discovery uses the reconciliation role, which has no grant on `company_os_background_jobs`: `permission denied` on every tick since 2026-09-22 10:08, 1,650 times; completed tool results never reach chat | can1357 | **P0** | Sweep ticks pass on the live database; a test under real role grants goes red first. |
| 8 | src/company_os/http_worker.rs:5317-5323, :7019 | default worker backend | Default `HSM_NATIVE_WORKER_ID` runs `EnhancedPersonalAgent`: tool calls parsed from text, keyword gates, per-turn `MEMORY.md` injection | can1357, tobi | **P0** | Default backend is the native tool-call `ProviderTurnExecutor` with the journal; zero keyword gates. |
| 9 | src/harness/thread_workspace.rs | `resolve_tool_fs_path` | No root means any host path; AgentChat never sets a root (branch `a0f352d8`) | can1357 | **P0** | Missing root refuses; a test reading `~/.hsmii/...` is denied. |
| 10 | src/harness/approval.rs, src/tools/registry.rs | `evaluate_or_queue`, approval wait | Approvals in `approvals.json`, polled in the request, lost on restart (branch moves them to Postgres) | can1357 | **P0** | Approval rows in Postgres with NOTIFY; zero reads of `approvals.json`; survives restart. |
| 11 | src/tools/background_job_tool.rs:279; background_jobs.rs:558 | deferred spawn, `reconcile_orphans` | Deferrals are in-memory sleeps; lease expiry marks jobs `lost`, never resumed | can1357, vercel | **P0** | A restart test shows a deferred job still runs and an interrupted job resumes or re-queues. |
| 12 | src/company_os/rlm_tools_bridge/plan_tool.rs | `execute_plan` | The checked IL is one opt-in tool among many; 0 plans ever registered | tobi | P1 | Every mutating call from an admitted run goes through a checked plan, or the "one IL" claim is removed. |
| 13 | src/tools/shell_tools.rs:266; bash_policy.rs:23 | `BashTool::execute` | Policy defaults Permissive; outside a gateway bash writes the host with no edit evidence | can1357 | P1 | Strict default; classifier verdict gates before spawn; unguarded consumers removed. |
| 14 | src/tools/file_tools.rs | `EditTool`, `WriteTool` | Old/new digest receipts exist only as another session's uncommitted diff | can1357 | P1 | Receipt diff committed with its tests. |
| 15 | src/tools/browser_tools.rs | browser actions | No approval gate for irreversible actions; screenshot evidence opt-in | can1357 | P1 | Irreversible browser actions suspend for approval; screenshots hashed by default. |
| 16 | src/company_os/http_onboarding.rs:479 | `action_safety_mode` | Hand-kept action-name list parallel to `EffectClass` | can1357 | P1 | One classification drives every admission surface; a test rejects names outside it. |
| 17 | services/company-os-mcp-server | write tools | 19 of 23 governed writes have no CLI `--json` twin | vercel | P1 | Every MCP write has a CLI twin with a parity test. |
| 18 | governance_events_stored | audit ledger | No sequence column; order is timestamp plus random uuid | can1357 | P1 | Monotonic per-tenant sequence; replay orders by it. |
| 19 | src/company_os/coding_worker_runtime.rs:85-87 | `resolve_ttl_ms` | 15-minute default kills a 20-minute build | vercel | P2 | Documented default above the stated build target, or durable steps. |
| 20 | company_memory_entries_stored | embeddings | Row embeddings carry no model or content revision | can1357 | P2 | Embedding keyed by model identity and content digest; backfill re-embeds on change. |
| 21 | src/company_os/self_improvement.rs | improvement cycle | Re-evaluates the same 155 proposals about hourly; 0 of 3,142 retained evaluations evaluated (2,890 no target traces, 252 execution failures) | can1357 | P2 | Unchanged (proposal, candidate, dataset) inputs are skipped; the console shows why evaluation cannot run. |
| 22 | code-mode checkpoints | `TaskCodeModeCheckpoints::load` | Checkpoint is the only source of continuation state | can1357 | P2 | Continuation rebuilt from events; checkpoint deletion test passes. |
| 23 | llm_gateway_events | cost recording | Every recorded cost is $0; no invoicing | business | P1 for any paid SKU | A paid-provider run shows nonzero cost on the costs page. |
| 24 | docs | ToS, data flow, limits | None published | enterprise | **P0 before any external customer** | Published ToS/DPA, approved data-flow register, limits page. |

---

## 7 Bandaids and delete list

**Bandaids (exist because the runtime is wrong):**
- Launcher auto-sets `HSM_OPERATOR_AUTH_OPEN=1` instead of issuing a session.
- `HSM_COMPANY_OS_ALLOW_DEGRADED`, `HSM_UNSAFE_HOST_BASH`, `HSM_EXECUTOR_UNSANDBOXED`, `HSM_DOCKER_BASH=0` escape hatches.
- Prompt guidance "never claim an effect that did not return successfully" (prompt_prefix.rs:20) instead of settled receipts.
- `action_safety_mode` string list beside the typed effect classes.
- `approvals.json` with a 1.5 s poll inside the HTTP request.
- Deferred jobs as in-memory sleeps.
- `auto_apply_eligible=true` on 163 proposals whose autonomous apply path is retired.
- Kill-switch table that has never been exercised.

**Delete:**
1. `EnhancedPersonalAgent` as a Company OS backend, after item 8 lands.
2. `web/company-console-desktop` (orphan Electron shell).
3. `src/bin/hsm_api.rs` from product docs and surfaces (research API).
4. README line `npx --yes @hsm/company-os-mcp-server` until the package is published.
5. `pack install` / `pack deploy` from the advertised CLI until they do something.
6. Hourly re-evaluation of unchanged self-improvement proposals.
7. Dormant research architecture (about 68K lines per the prior review) off the product build.
8. Any external claim of one checked IL, per-bot computers, or survives-a-crash jobs until the fixtures in §10 pass.

---

## 8 Minimal ship kernel

| Table | Exists today as | Gap |
|---|---|---|
| `events` | `task_events` (per-task seq), `governance_events_stored` (no seq), about 60 `company_*_events` aggregates | One tenant-scoped sequence the audit and replay order by. |
| `plan_steps` | `company_executable_plans` stores the whole plan as one blob | Step rows: plan digest, step id, parent, depends_on, operation, input hash, bounds, suspend policy. |
| `evidence` | `task_events` rows of type `executable_plan_step_evidence` (0 rows) | Typed rows with artifact hash, retained bytes or reference, receipt hash, attempt. |
| `memory_revs` | Exists, append-only, content-addressed, 0 rows | Predicate bound to the claim, not only to artifact bytes. |
| `approvals` | `company_approval_requests`, `approvals.json`, plan suspend keys | One table, bound to revision, plan step and evidence; JSON file deleted. |
| `jobs` | `company_os_background_jobs` (0 rows) | Survives restart; deferrals persisted; completion event plus wake. |
| `audit_log` | `governance_events` view (423,883 rows) | Bot id, step id, evidence id and sequence columns. |

| Type | Exists today as | Gap |
|---|---|---|
| `Job` | `BackgroundJobRow` | Resume semantics. |
| `Edit` | receipt JSON in `governance_events` | A typed edit with old/new digest on every write path, bash included. |
| `PlanStep` | `ExecutablePlanNode` | Row identity and a mandatory path through it. |
| `Evidence` | `PlanStepEvidenceV1` | Production traffic. |
| `Approval` | `PlanResumeApproval`, approval requests | One type. |
| `Session` | none (runs are `agent_runs`) | A durable session the REPL state hangs off. |
| `BotInstance` | `company_agents` (558 rows, no computer) | Binding to a dedicated environment, schedule and credentials. |

---

## 9 SKU split

| SKU | What exists | Status | Required before selling |
|---|---|---|---|
| **Build (CLI)** | Worker lanes, vendor-CLI shim, executor sandbox, edit tools, ledger, console | **The product.** Private alpha after P0s. | §10 items 1–8. |
| **Admin** | Governance console, typed effect admission, revocation, audit ledger | Bundle with Build for single-company self-hosting. | Audit sequence and ids, exercised kill switch, limits page, ToS. |
| **Tools API** | OpenAPI + Python/TS SDK submodule, MCP server from source, gated customer MCP | Not yet: no hosted search, code or collections; npm 404. | Publish the MCP package, route-parity CI job, hosted tools or an explicit bring-your-own statement. |
| **Chat** | AgentChat with deferred tool discovery | Feature of Build, not a SKU. Completion sweep broken; no citation path. | Item 7; cited answers. |
| **Bot (computer)** | Org-chart agents, OAuth vault, desktop observation with screenshot digests, chat gateways | **Do not sell.** No per-bot computer, no persistence across restart, shared desktop. | Per-bot environment by default, restart-surviving loop per bot, per-bot desktop isolation, working template install. |

---

## 10 Patch order: P0 this week

None of these is a prompt change. Each goes red on a new test before the fix.

1. **Anonymous install works.** Make the default image publicly pullable or ship a signed release artifact; have the installer generate `OPERATOR_SECRET` and print a URL that opens an authenticated session; publish the MCP package or remove the README line. *Done:* a clean CI runner runs the one-line install and reaches an authenticated workspace.
2. **Golden-path launcher on `main`.** Merge the launcher commits from `fix/review-p0s` once their lifecycle test runs in CI: process-group `down`, build-progress line, degraded start without a key, local session instead of OPEN mode. *Done:* fresh clone, `./company-os`, one URL, `down` leaves nothing running.
3. **Chat-completion sweep grant.** Give the discovery query a role that may read `company_os_background_jobs` (a migration plus a regenerated tenant inventory) or move discovery to the runtime role. *Done:* 0 failed ticks on the live database for an hour.
4. **Tool filesystem root and Postgres approvals.** Merge the branch changes after tests run in CI. *Done:* rootless tool paths refuse; approvals survive a restart.
5. **Default worker backend.** Route the default to the native tool-call executor; take the text-JSON agent off the product path. *Done:* a task runs with native tool calls and journal rows, no keyword gates.
6. **Jobs survive restart.** Persist deferrals; resume or re-queue lease-expired jobs. *Done:* restart test passes.
7. **CI runs the root database test suites.** This workstation cannot compile the root test target (verified 2026-09-23: it thrashes swap on 16 GiB), so every merge above needs CI with a Postgres service. *Done:* a CI job runs the `#[sqlx::test]` suites for memory, plans, promotion, worker and self-improvement on each push.
8. **One real end-to-end run.** In this environment: a registered plan, step evidence events, a reviewed `memory_revs` row, a background job with a wake, a successful agent run. *Done:* each table in §8 has at least one production row traceable to that run.

**Next (P1):** CLI `--json` twins for MCP writes; browser approval gate; strict bash default; governance sequence; single effect classification; edit receipts committed; nonzero cost recording; ToS, data-flow and limits pages.
