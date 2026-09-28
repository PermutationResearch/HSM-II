# Company OS: hostile staff review (2026-09-22)

**Scope.** This review covers the whole repository at `HEAD 94699407` plus the dirty shared working tree. Findings describe the working tree. `(U)` marks a file with uncommitted changes that may belong to another session.

**Method.**
- Six read-only reviewers:
  - Opus: execution kernel; memory and governance.
  - Sonnet: database and event log; open path and desktop; skills, tools and MCP; eval and dead code.
- My own re-verification of every P0 before it went into this report.
- Read-only SQL against the local Postgres (`default_transaction_read_only=on`).
- `claudedocs/COMPANY_OS_HOSTILE_REVIEW_2026-09-22_INVENTORY.md` lists all 545 modules with their exported functions.

**Not run.** No cargo builds, tests, launchers or service start/stop. Every "fails at runtime" claim below is a code trace unless it cites SQL output.

**Personas used in §5.** C = @_can1357 (kernel over prompt, evidence, write-path governance). T = @tobi (persistent REPL, one IL, check before run). V = @vercel (swappable harness, sandbox by default, one-command ship loop).

**Scale.** About 805K lines of Rust:

| Area | Lines |
|---|---|
| `src/company_os/` (337 modules) | 462K |
| Other `src/` | 231K |
| `crates/` | 89K |
| `src/bin/` (55 binaries, one of them the product) | 21K |

The database has 444 migrations, 480 base tables and 82 `*_events` tables.

---

## 0. Map

### A. Top-level packages

```
company-os                        node shim → spawnSync bash scripts/company-os
scripts/company-os                bash verb router (up|desktop|status|down|install|pack|registry|doctor)
scripts/company-os-agentchat.sh   waiter: 30s curl poll, prints URL, `open`s browser, `--stop` = lsof kill
scripts/company-os-up.sh          1,660-line bash supervisor: postgres, cargo build, hsm_console, node sidecars, `next dev`
scripts/company-os-desktop.sh     (untracked) opens ~/Applications/Company OS.app or cargo-builds + installs it
company-os-up.sh                  3-line wrapper to scripts/company-os-up.sh
install.sh                        container install: ghcr image + compose, 5-min health poll
src/bin/hsm_console.rs            THE product binary: axum API on 127.0.0.1:3847
src/console/                      console routes, auth layer
src/company_os/                   product: 462K LOC, 337 modules
src/tools/ (49K) src/harness/ (23K) src/personal/ (12.7K, the live task-worker agent) src/llm/ src/lcm/
src/* (77 other top-level modules, ~68K LOC)   unreachable from hsm_console (§7)
crates/company-os-core            db pool+migrate, tenant, command registry (25K)
crates/hsm-api-contract           ExecutablePlanV1 IL, evidence/replay predicate types (12K)
crates/hsm-agent-{runtime,transport,tools,context,cli,core,provider-http,web,...}   agent runtime family
crates/company-os-{command-runner,run-capability,decision-engine,credentials,db-cli,pack-cli,provider-*-cli}
crates/companyos-device           device daemon / pty
migrations/                       444 SQL files; ~60 company_replay_* plpgsql fold functions
web/company-console/              Next.js console (:3050, launched as `next dev`)
external/company-os-desktop/      Zeron GPUI desktop (submodule), apps/zeron/src/main.rs is the supervisor seam
services/                         node: claude-harness :3848, executor :3849, agent-chat-harness :3850, vendor-cli-shim
skills/ .agents/skills/ .claude/skills/   409 files, about 3.5 MB (hermes-* duplicated in two trees)
compose/ docker-compose.*.yml     compose/company-os-postgres.yml is on the source path; root compose files are install.sh only
root clutter                      53 experiments_kura_* (237 MB), runs/ (76 MB), *.bincode, paper.tex: all gitignored
```

### B. Entry points

| Entry | What it actually does |
|---|---|
| `./company-os [up]` | node → bash router → `company-os-agentchat.sh` → backgrounds `company-os-up.sh`, then polls health every 1 s for 30 s |
| `./company-os desktop` | `open` the installed app; if missing, `cargo build` hsm_console and the Zeron desktop, install the bundle, open it, then poll 30 s |
| `./company-os down` | `lsof` on 5 ports, kill any pid whose cwd or command line is under the repo root |
| `./company-os status` | `curl` two health URLs |
| `bash scripts/company-os-up.sh` | the real supervisor; its banner tells humans to run it and to use `bash scripts/company_os_postgres.sh down` |
| `install.sh` (curl) | ghcr image + compose up + 5-minute poll; prints about 6 lines, not one URL |
| `cargo run --bin <x>` | 55 binaries; 19 behind non-default features, 16 default-built with zero script/CI references |
| Zeron `apps/zeron/src/main.rs` | `CompanyOsStack::start` attaches to a healthy stack or spawns the launcher; blocks the window on a 100 ms health poll |

### C. Runtime

```
./company-os ─► company-os-agentchat.sh ──(& , no EXIT trap)──► company-os-up.sh  [bash, while true; kill -0; sleep 2]
                   │ curl every 1s ×30                            ├─ brew services start postgresql@16 | docker compose postgres :5432/:55432
                   └─ prints http://127.0.0.1:3050/workspace/start ├─ cargo build --bin hsm_console   (debug, cold = minutes)
                                                                   ├─ hsm_console :3847  ── Postgres (480 tables, RLS on 190)
                                                                   │    ├─ AgentChat turn (inline in HTTP handler)
                                                                   │    ├─ task worker (EnhancedPersonalAgent text-JSON loop, tokio::spawn)
                                                                   │    ├─ automation tick sleep 15s ─► dream_routing_tick
                                                                   │    ├─ reclaimer 15s, oauth 120s, wait_poller 15s backstop, work_wake LISTEN
                                                                   │    └─ in-memory: background jobs, deferred sleeps, run_steer, approvals.json waits
                                                                   ├─ node claude-harness :3848 / executor :3849 / agent-chat-harness :3850 (optional)
                                                                   ├─ node beads projection sync + outbox worker (pidfiles, no port)
                                                                   ├─ ollama :11434, memory-rerank-bridge (python) (optional)
                                                                   └─ next dev :3050  (HSM_OPERATOR_AUTH_OPEN=1 when OPERATOR_SECRET unset)
Data: ~/.hsmii (bearer 0600, launcher lock, pidfile, MEMORY.md/USER.md/AGENTS.md read into worker prompts, approvals.json)
      ~/.company-os-desktop (desktop runtime target, logs) · /tmp/hsm-*.log · repo cwd = default worker write root
```

### D. Inventory (modules worth reviewing; the full list is in the appendix)

| Path | Key exported fns/types | Role | SoR / cache / UI / glue | Risk |
|---|---|---|---|---|
| `scripts/company-os-agentchat.sh` | `stack_healthy`, `stop_repo_listeners`, `is_repo_pid`, main wait loop | open path, teardown | glue | **P0**: orphaned cold start; `down` doesn't stop the supervisor |
| `scripts/company-os-up.sh` | `ensure_company_os_database_url`, `ensure_selected_provider`, `prepare_hsm_console_binary`, `start_hsm_console_until_ready`, `supervise_company_os_children`, `acquire_company_os_launcher_lock`, `stop_console` | supervisor | glue | **P0**: requires a key; bash poll supervisor |
| `external/company-os-desktop/apps/zeron/src/main.rs` | `CompanyOsStack::start`, `wait_for_readiness`, `shutdown`, `company_os_root` | desktop supervisor | glue (tested) | P2 |
| `src/bin/hsm_console.rs` | `main`, bearer guard, `TcpListener::bind` | API process | glue | — |
| `crates/company-os-core/src/database.rs` | pool + auto-migrate (defaults on) | migrate | kernel | — |
| `src/company_os/http_companies.rs` (U) | `post_agent_chat`, `run_admitted_agent_chat_inner`, `agent_chat_tool_names` | AgentChat loop | kernel + glue | P1: inline turn, runtime events discarded |
| `src/company_os/agent_chat_queue.rs` | `enqueue_tx`, `claim_tx`, `settle` | chat input queue | SoR | P1: lease-less runs block a thread for up to 1 h |
| `crates/hsm-agent-transport/src/executor.rs` | `ProviderTurnExecutor::execute`, `execute_or_detach`, `model_visible_tool_definitions` | model→tool loop #1 | kernel | P2: default allow; a deny aborts the turn |
| `src/company_os/agent_transport_adapter.rs` | journal `admit` / `complete`, `tool_admission_from_records` | encrypted write-ahead tool journal | SoR | good |
| `src/personal/enhanced_agent.rs` | `EnhancedPersonalAgent::initialize`, `process_with_hermes` | **default task worker**, loop #2 | prompt-theater | **P0** |
| `src/company_os/rlm_repl.rs` | `RlmTurnExecutor`, `resolve_execute_worker_backend` | TS-in-`vm` REPL, loop #3 | kernel + prompt | P1 |
| `src/company_os/coding_worker_runtime.rs` (U) | `CodingWorkerTurnExecutor` | vendor-CLI lane, loop #4 | glue | P1: open network egress |
| `src/company_os/http_worker.rs` | `execute_worker_with_authority`, `NativeWorkerLeaseHeartbeat`, tool trace steps | task-run dispatch | glue | P1: live-checkout writes, truncated outputs |
| `src/tools/registry.rs` | `ToolRegistry::execute`, `execute_inner` (~1.3K lines), approval loop, SEB verify | tool dispatch | policy | **P0**: approvals.json poll |
| `src/harness/approval.rs` | `evaluate_or_queue` | approval store | SoR (a JSON file) | **P0** |
| `src/harness/thread_workspace.rs`, `src/tools/security.rs` | `resolve_tool_fs_path`, `deny_sensitive_tool_path`, `activate_thread_workspace` | file-system boundary | policy | **P0**: whole-host reads |
| `src/tools/file_tools.rs` (U), `file_revision.rs` | Write / Edit (digest CAS), `PublicationGuard` | edit primitive | kernel | P1: no edit row outside the coding lane |
| `src/tools/shell_tools.rs`, `bash_policy.rs`, `posix_sandbox.rs`, `docker_bash.rs` | `BashTool::execute`, `execute_staged`, `build_seatbelt_profile` | shell | policy | P1: Permissive default |
| `crates/company-os-run-capability/src/shell_effect.rs` (U) | tree-sitter shell classifier | shell analysis | policy | recorded only, not a gate |
| `src/tools/background_job_tool.rs`, `src/company_os/background_jobs.rs` | job spawn, `transition`, `reconcile_orphans` | jobs | in-memory + row | **P0**: deferrals lost on restart |
| `src/company_os/work_wake.rs`, `wait_poller.rs` | `wake_in_tx`, `listen_forever`, park/resume | wake-on-complete | kernel | good |
| `crates/hsm-api-contract/src/executable_plan.rs` | `ExecutablePlanV1`, `validate` | **checked IL** | kernel | P1: unreachable, no timeout |
| `src/company_os/executable_plan_store.rs`, `executable_plan_runtime*` | `register_executable_plan`, `settle_effect`, replay | plan runtime | SoR (`task_events`) | no production registrar |
| `src/company_os/execution_controller.rs` | `HarnessTerminalAdmission::observe` | harness completion | glue | P1: agent-claimed completion |
| `src/company_os/execution_log.rs` | `append_tx`, `next_seq_tx`, `latest_executable_plan_checkpoint` | per-task event log | SoR | good |
| `src/company_os/memory_arbitrator.rs` | `admit_and_insert_memory_tx`, `write_memory_disposition`, `insert_memory`, `spawn_memory_embed`, `fetch_worker_memory_entries`, `MemoryWriteRequest::dream_episodic` | memory write choke point | SoR | **P0**: latent dream flood |
| `src/company_os/memory_review.rs` | `review_candidate_tx`, `archive_committed`, `attested_human_assertion` | memory governance | policy | P1 |
| `src/company_os/governance_revisions.rs`, `crates/hsm-api-contract/src/evidence.rs` | `verify_replay_tx`, `append_revision_event_tx`, `replay_verification` | replay predicate | kernel | P1: predicate not bound to content |
| `src/company_os/company_memory.rs`, `company_memory_hybrid.rs` | `create_memory`, `patch_memory`, `delete_memory`, `embed_row_after_write` | memory HTTP + retrieval | SoR + cache | P1: vectors stored in the SoR ledger |
| `src/company_os/intelligence_operator.rs` | `dream_routing_tick`, `dream_snapshot_already_recorded` | background aggregate | glue | **P0** |
| `src/company_os/retention_collector.rs` | `collect_memory` | retention | policy | P1: retention is theater |
| `src/company_os/canonical_promotion.rs`, `context_map_promotion.rs`, `trace_skill_promotion.rs`, `self_improvement*` | promotion flows | governance | policy | P1: four flows now always 409 |
| `src/company_os/company_skills*`, `agent_chat_skill_routing.rs` | `CompanySkillContract`, judged selector | skills | SoR + prompt | P2: body pasted raw, no bounds |
| `src/company_os/prompt_prefix.rs`, `governed_prompt.rs` | `AGENT_CHAT_SYSTEM_PROMPT`, `compile_prompt` | prompts | prompt | two prompt systems, not composed |
| `src/company_os/typed_combinator_controller.rs` | `apply_typed_combinator_controller` | lossy prompt filter | prompt-theater | P1: delete |
| `src/company_os/command_dispatch.rs`, `crates/company-os-command-runner` | `dispatch_governed_command`, `Dispatcher::dispatch` | typed command plane | kernel | covers 11 script wrappers only |
| `src/company_os/effective_guardrails.rs` | `tool_decision_from_contract` | sealed per-run tool contract | policy | checks names, ignores arguments |
| `src/company_os/event_signatures.rs`, `ledger_checkpoints.rs` | `verify_signed_event`, `record_checkpoint`, `verify_stream` | tamper evidence | SoR | verifiers have no scheduled caller |
| `migrations/*` | `company_append_terminal_receipt` trigger, `company_replay_*` (~60), `company_set_tenant_context`, `app_current_company_id` | ledger, replay, tenancy | SoR | 24 event tables without RLS |
| `src/company_os/run_story.rs`, `traces.rs`, `trace_store.rs`, `otel_projection.rs` | `get_run_story`, `get_trace`, `known_total_tokens`, `plan_run_spans` | traces | read model | P1: no single run dump |
| `src/company_os/session_kernel.rs`, `crates/hsm-agent-runtime/src/session_kernel` | `SessionAggregate` | typed session | dead | wire in or delete |
| `src/company_os/code_mode_*`, `cow_workspace.rs`, `cow_shell_adapter.rs`, `attended_session.rs` | code-mode KV, CoW diff | — | dead | delete |

---

## 1. Verdict

**What this is.** A consulting-OS monolith. The ledger layer is genuinely good, and it sits under four competing agent loops, a bash process supervisor, and about 68K lines of abandoned research architecture.

- **The good layer is real.** About 60 event-sourced aggregates have database-enforced version checks and tested SQL replay. Task settlement writes hash-chained terminal receipts through a trigger. `memory_revs` is content-addressed and requires evidence ids. There is an encrypted write-ahead tool journal.
- **The stated kernel does not reach the live path:**
  - The checked plan language (`ExecutablePlanV1`) has no production caller.
  - The typed `SessionAggregate` has no caller.
  - The default task worker (`EnhancedPersonalAgent`) parses tool calls from free text with keyword gates and "INVALID RESPONSE" retries, and injects `~/.hsmii/MEMORY.md` into every turn.
- **Recommendation:** reject the default open path, reshape the kernel, and keep the ledger.
  - **Open path: reject.** A cold start fails in three ways (§2).
  - **Kernel: reshape.** Promote AgentChat's `ProviderTurnExecutor` + journal to the only loop. Put approvals and jobs in Postgres. Give every run a workspace root.
  - **Ledger: keep.** Collapse the 82 event tables toward one `events` table only after the P0s.

**Which of the three claims to like.** My instructions said to like at most one. The code overrides the prior that it should be the Evidence claim:
- **Evidence** is designed correctly but narrow:
  - `memory_revs` has **0 rows** in the live DB, and its migration is applied (verified by SQL).
  - Its predicate never references the claim's content.
  - Run completion trusts the harness's own `{"success":true}`.
- **The one claim with production weight is the Postgres DAG, for aggregates.** Even that excludes execution state: approvals live in a JSON file, jobs in memory, and runtime events are discarded.

---

## 2. Golden path: **FAIL**

**Cold machine, source checkout, today.** Each step is a code trace; nothing was executed.
1. The user must already have Homebrew `postgresql@16` or Docker; `company-os` installs neither (`company-os-up.sh:669-719` exits with manual instructions).
2. The user must export `OPENROUTER_API_KEY`, or know about `HSM_COMPANY_OS_ALLOW_DEGRADED=1`. Otherwise the start exits 1 (`company-os-up.sh:987-1002`).
3. `./company-os` backgrounds `company-os-up.sh`, which runs a cold debug `cargo build --bin hsm_console` (`:1220-1222`).
4. The waiter gives up after 30 s (`company-os-agentchat.sh:326-345`) and prints `company-os failed: the workspace did not become ready within 30s`. The trap is `INT TERM` only, so the building supervisor is **orphaned and keeps running**.
5. A second `./company-os` during the build starts another supervisor. It exits with "launcher already owns port 3847" (`company-os-up.sh:465-469`), and the waiter reports "local services exited before the workspace became ready". The second run also truncates the log the first build is writing to (`>"$STACK_LOG"`).
6. Minutes later the orphan finishes. `./company-os` then prints one URL, `http://127.0.0.1:3050/workspace/start`. That is a **`next dev`** server with operator routes in **OPEN mode** (`company-os-up.sh:1641-1643`). No token appears in the URL. The API bearer is added server-side by the Next proxy.

**Warm machine.** One command, one URL, and reuse on the second start works (`stack_healthy` short-circuits). The launcher lock is solid.

**Teardown is broken.**
- `company-os down` kills listeners on 5 ports that `lsof` finds under the repo cwd (`company-os-agentchat.sh:181-197`). It never signals the `company-os-up.sh` supervisor, whose `while true` loop (`:1451-1533`) restarts `hsm_console` and `next` after backoff. The lock file's `owner.pid` names the supervisor but is unused.
- Beads workers, ollama, the rerank bridge and Postgres are never stopped.
- No test covers `down`/`--stop`: neither `company-os-launcher.test.sh` nor `company-os-agentchat-resident.test.sh` mentions it.

**Desktop.**
- `company-os desktop` opens the app. Zeron does start or attach to the stack and blocks its window on readiness (`apps/zeron/src/main.rs:377,511-557`, tested).
- It is macOS arm64 only (`company-os-desktop.sh:105`).
- It prints either the workspace URL or the API health URL (`:50-56`).
- On first run it cargo-builds two workspaces before its 30 s wait starts.

**Other platforms.** There is no Windows story. On Linux, `down` needs `lsof`, and the desktop is gated off.

**Proposed help, exact.** The verbs mostly exist already; the gap is behavioural.

```
$ company-os --help
Company OS

  company-os            Start or reuse the local workspace; print its URL and open it.
  company-os desktop    Same workspace in the Zeron app.
  company-os status     Print the URL if ready; otherwise what is still starting.
  company-os logs       Follow the local log.
  company-os down       Stop everything this checkout started, including the database.

First run builds the runtime and may take several minutes; progress is shown on one line.
No API key is needed to open the workspace; add one from the workspace when you want an agent to run.
```

```
$ company-os desktop --help
Company OS Desktop

  company-os desktop            Start or reuse the workspace and open it in Zeron.
  company-os desktop --status   Print the workspace URL if ready.

Quitting Zeron leaves the workspace running; `company-os down` stops it.
```

**Behaviour needed to make the help true:**
- One supervisor process (not four bash layers) that owns a process group.
- Readiness signalled over a pipe or file descriptor, not polled against a 30 s budget.
- Build progress on one status line.
- Degraded start when no provider key is set.
- `down` = kill the lock owner's process group, plus `pg_ctl stop` when the launcher started Postgres.
- A production `next start` build, not `next dev`.

---

## 3. The three claims

| Claim | Verdict | Evidence |
|---|---|---|
| **Evidence** | **Implemented narrowly; theater as a truth claim; missing for runs** | See below. |
| **Governance on write** | **Implemented for memory create/patch; missing for archive, retention, skills, canonical promotion and tool approvals** | See below. |
| **Postgres DAG** | **Implemented for about 60 aggregates; missing for execution state** | See below. |

**Evidence.**
- `memory_revs` (`migrations/20260922020000`): `CHECK` on the `content_digest` and `parent_revision_digest` formats, non-empty `evidence_ids`, `UNIQUE(company_id, subject_key, parent_revision_digest)`, and a trigger making it append-only. `verify_replay_tx` (`governance_revisions.rs:251`) replays without a model.
- Gaps:
  - **0 live rows** (SQL).
  - The predicate checks artifact digests only and never binds to the claim (`evidence.rs:170-187`); the reviewer supplies it (`memory_review.rs:341-349`).
  - Only `task_event:` evidence resolves; FileSnapshot and PullRequestDiff cannot be replayed (`governance_revisions.rs:278-280`).
  - Tool output is truncated to 2,000 characters with no hash (`http_worker.rs:7341-7369`).
  - Run completion is the harness's self-report (`execution_controller.rs:414-467`).
  - `grounded_answer.rs` string-matches `[evidence:…]` tokens that the model writes.

**Governance on write.**
- Working: one insert choke point (`memory_arbitrator.rs:1093`, all production callers verified). Review by default. The reviewer must be human and distinct from the author, and must supply the parent digest (`memory_review.rs:265`).
- Gaps:
  - `delete_memory` hard-deletes, and archiving needs no reviewer (`company_memory.rs:1140-1153`; `governance_revisions.rs:539-548`).
  - Retention deletes the projection only; the body survives in 4 append-only stores (`retention_collector.rs:243-270`).
  - Skills are written from 10+ places with no choke point (`self_improvement.rs:1498` upserts).
  - Canonical promotion is gated only on an event existing (`canonical_promotion.rs:590-617`).
  - **Tool approvals live in `approvals.json`** (`harness/approval.rs:57-94`).
  - The model's memory tool inherits `HSM_COMPANY_PRINCIPAL_TOKEN` (`company_tool_http.rs:73-77`).

**Postgres DAG.**
- Working: `company_replay_*` fold functions compare `ORDER BY aggregate_version` against `UNIQUE(company_id, aggregate_id, aggregate_version)` and raise on gaps (e.g. `migrations/20260810160000:866-955`; tests in `tests/*_event_sourcing.rs`, not run). Terminal receipts are trigger-derived and hash-chained (`migrations/20260728010000:86-178`). Checkpoints are ignored on plan recovery (`executable_plan_runtime/replay.rs:5`). Graph stores are off the product path.
- Gaps:
  - `governance_events_stored` (423,312 rows) has no sequence column; ordering is `created_at` plus a random uuid.
  - `company_agents` is mutated directly alongside `company_agent_events`, with no trigger tying the two.
  - Memory is projection-first via change-data-capture triggers.
  - Embeddings are written into the append-only ledger.
  - Jobs, deferrals, `run_steer` and approval waits live in process memory.
  - `RuntimeSession` events are dropped (`http_companies.rs:5465`, `native_runtime_adapter.rs:362`: `|_| Ok(())`).

---

## 4. Scorecard (0–5)

| Area | Score | Why |
|---|---|---|
| Open path | **1** | Warm reuse and one URL work. A cold start orphans the build, needs a key, needs Postgres pre-installed, and `down` is respawned by the supervisor. |
| REPL / state | **1** | The live REPL runs a fresh Node `vm` per call. The code-mode KV is dead. AgentChat cannot resume, only reconcile. |
| IL / security check | **2** | `ExecutablePlanV1` is bounded (256 nodes, depth 32, fan-out 10), shell-free and digest-sealed, but unreachable. Pre-run checks are software, but name-only; bash is Permissive by default; SEB certificates are never issued. |
| First-class writes | **2** | Digest CAS and atomic writes everywhere. But the default worker writes into the live checkout with no lease or edit row, and AgentChat `read` covers the whole host. |
| Jobs / async | **2** | Transactional `pg_notify` and `LISTEN` wake-up are good. Jobs and deferrals live in memory; 6+ pure sleep loops remain; approval waits poll a file. |
| Cache honesty | **2** | Plan checkpoints and retrieval caches are honest. Vectors sit in the source-of-truth ledger with no model id. Code-mode checkpoints act as authority. `MEMORY.md` is injected into worker prompts and is not derived from events. |
| Replayable evidence | **2** | The mechanism is real and model-free, but has 0 rows, is not bound to content, and completion is agent-claimed. |
| Write-path governance | **2** | Memory create/patch is governed. Archive, retention, skills, promotion and tool approvals are not. |
| Event log as SoR | **3** | About 60 tested aggregates plus a trigger-derived receipt chain. Execution state and runtime events sit outside it; no global sequence; 24 event tables lack RLS. |
| Prompt vs kernel | **2** | AgentChat is about a 4. The default task worker is about a 0–1 (text-JSON, keyword gates, soft-lock escape). |
| Traces | **2** | Token counts are honest (return `None`, never a guess) and prompts are hashed. No single run dump; runtime events are discarded; outputs are truncated without a hash; OTel is off by default. |
| Harness swap | **2** | One `TurnExecutor` trait over three model-adapter families. AgentChat is locked to OpenAI-wire providers. The vendor-CLI shim is the best seam. |
| Bitter-lesson fitness | **1** | About 68K lines of dead bespoke cognition (Prolog, Kuramoto, council, hypergraph). The live worker uses keyword routing and hand-tuned authority tiers; there are four loops. |

**Where the reviewers disagreed, and how I resolved it.**
- **Replayable evidence.** The DB reviewer scored 4 (replay machinery); the memory reviewer scored 2 (predicate). I scored 2: aggregate replay is state replay, not evidence of a claim.
- **Ollama judges in `src/main.rs`.** The tools reviewer called them live P1. They build only with `legacy-binaries` (`Cargo.toml:294-296`), so they are dead code.
- **`src/personal`.** One kernel delegate said it runs only in the `personal_agent` binary. That is wrong: `http_worker.rs:7019`, `http_ops.rs:4096` and `company_ralph.rs:94` construct it.
- **Migration state.** The memory reviewer inferred that the new migrations were unapplied. SQL shows `20260922020000` applied, with 444 files and 444 rows.
- **The dream-flood P0.** The live DB shows 0 quarantine rows and no admission receipts since 2026-09-21 20:30. The running `hsm_console` binary was built at 03:55 and e118c56a landed at 10:05, so the regression is **latent**: it activates on the next rebuild. The previous flood's residue is still there as 125,117 permanent `system|merge` receipts.

---

## 5. Function findings

| Path | Function | Issue | Persona | Pri | Done when |
|---|---|---|---|---|---|
| `scripts/company-os-agentchat.sh:326-345` | main wait loop | 30 s budget over a cold build; `exit 1` with INT/TERM-only trap orphans the supervisor and reports "failed" | V | **P0** | Cold `./company-os` on a clean checkout ends in exactly one URL line, or a live "building…" line and then the URL. No orphan. A test with a slow fake `STACK_COMMAND` goes red on current code. |
| `scripts/company-os-agentchat.sh:181` | `stop_repo_listeners` | Kills port holders by `lsof` and cwd heuristics. The supervisor at `up.sh:1451` respawns them. Sidecars and DB are left running. Can kill another session's process in the same checkout. | C,V | **P0** | `down` signals the lock `owner.pid` process group. A test shows no listener on the 5 ports 10 s later and no supervisor pid alive. |
| `scripts/company-os-up.sh:987` | `ensure_selected_provider` | No key means exit 1 | V | **P0** | Default start is degraded; the UI shows provider setup; `ALLOW_DEGRADED` is removed. |
| `src/company_os/intelligence_operator.rs:210` + `memory_arbitrator.rs:474` | `dream_routing_tick` / `dream_episodic` | `RequireReview` forces quarantine; `write_memory_disposition` commits the quarantine row and receipt (`:1674-1686`); the guard checks only `_stored` (`:252-273`); the 15 s tick (`http_ops.rs:2486`) writes a permanent row every tick. Latent until rebuild. | C | **P0** | The tick writes no memory (it is derived statistics). The `intelligence_operator.rs:344` test asserts 0 quarantine rows after 3 ticks and fails without the fix. |
| `src/harness/thread_workspace.rs` `resolve_tool_fs_path` | path resolve | No root means any host path minus a home-directory blocklist. AgentChat never sets a root; `read` is baseline-allowed. `~/.claude`, `~/.codex`, `~/.hsmii/release-signing/*.key` and `/etc` are readable. | C,V | **P0** | Strict mode is the default (no root: refuse). Each AgentChat thread gets a root. A test reading `~/.hsmii/…` is denied. |
| `src/tools/registry.rs:3219-3310`, `src/harness/approval.rs:73` | approval wait / `evaluate_or_queue` | Tool approvals are a JSON file, polled every 1.5 s inside the HTTP request, with an unlocked read-modify-write; lost on restart | C,V | **P0** | Approvals are Postgres rows with NOTIFY. Zero reads of `approvals.json`. The approval survives a restart. |
| `src/personal/enhanced_agent.rs:2423` | `process_with_hermes` | The default task backend: JSON parsed from text (`:3183`), keyword gates (`:2637`), passes the call through after 3 corrections (`:2955`), injects `MEMORY.md`/`USER.md`/`AGENTS.md` per turn (`:777-782`) | C,T | **P0** | The default backend is `ProviderTurnExecutor` with native tool calls and the journal. 0 keyword gates. No file-based memory in the prompt. |
| `src/tools/background_job_tool.rs:276` | job spawn | Deferred jobs are an in-memory `sleep` of up to 86,400 s; on restart they become `lost` and are never re-run (`background_jobs.rs:558`) | C,V | **P0** | A test restarts the process and the deferred job still runs. |
| `src/company_os/execution_controller.rs:414` | `HarnessTerminalAdmission::observe` | Completion is taken from the subprocess's own `success`/`harness_state` JSON | C | P1 | Terminal requires the exit status plus a software-observed receipt (diff digest or test run). |
| `src/company_os/http_companies.rs:5465`, `native_runtime_adapter.rs:362` | `run_turn_with_cancel(..., \|_\| Ok(()))` | Runtime events are discarded | V | P1 | Events are persisted to `run_execution_events` and appear in the run dump. |
| `src/company_os/http_companies.rs:4876` | AgentChat turn | Runs inline in the HTTP handler with `ReconcileOnly`; a lease-less run blocks its thread until 3600 s staleness (`agent_runs.rs:45-70`) | C,V | P1 | The turn is a leased job and the handler only enqueues. A disconnect test settles the run. |
| `src/tools/shell_tools.rs:266`, `bash_policy.rs:23` | `BashTool::execute` | `HSM_BASH_POLICY` defaults to Permissive; the tree-sitter verdict is recorded after the run | T | P1 | The classifier verdict gates before spawn; Strict is the default. |
| `src/tools/posix_sandbox.rs:164` | `build_seatbelt_profile` | Read-write on the process cwd; no isolation inside a Linux container | V | P1 | The profile never grants the process cwd; Linux requires a container or bwrap. |
| `src/company_os/http_worker.rs:6194-6241` + `file_tools.rs:272/499` | worker tool root, Write/Edit | The default worker writes into the live checkout with no lease or edit row | C | P1 | Every worker run writes through a leased clone via `workspace_hashline` and gets an edit row. |
| `src/company_os/http_worker.rs:7341-7369` | tool trace steps | Output truncated to 2,000 characters, no hash | C | P1 | Store the sha256 of the full bytes plus a blob reference. |
| `src/company_os/memory_review.rs:341`, `crates/hsm-api-contract/src/evidence.rs:170` | predicate | Not bound to the claim's content | C | P1 | The predicate includes the claim's `content_sha256` and an artifact from the claim's run. |
| `src/company_os/company_memory.rs:1140`, `memory_review.rs:548` | `delete_memory`, `archive_committed` | Retire and hard-delete verified memory without a reviewer | C | P1 | Archiving a committed row requires a distinct human reviewer; soft archive only. |
| `src/company_os/company_tool_http.rs:73-77` | `resolve_company_principal` | The model's tool surface inherits a human principal token, giving `AttestedHumanAssertion` | C | P1 | The tool surface cannot carry an owner/admin token (test). |
| `src/company_os/company_memory_hybrid.rs:323-343` | `embed_row_after_write` | Two UPDATEs write vectors into full-row ledger events; no model id; `updated_at` bump reorders prompts | C | P1 | A side table `(memory_id, content_sha256, model_id, vec)`; the ledger carries no vectors. |
| `src/company_os/retention_collector.rs:243` | `collect_memory` | Deletes the projection only; the body survives in the event ledger, `memory_revs`, quarantine and the governance payload | C | P1 | Crypto-shred or redaction events; a test proves the body is unrecoverable. |
| `src/company_os/typed_combinator_controller.rs:155` | `apply_typed_combinator_controller` | Keyword top-6 filter over prompts above 12K characters, including the user's message; 0 tests; injects "runtime control" text | C | P1 | Delete it. |
| `src/company_os/rlm_repl.rs:165` | `resolve_execute_worker_backend` | Task text under 64 characters overrides an explicit backend choice | C | P1 | An explicit choice always wins (test). |
| `crates/hsm-api-contract/src/executable_plan.rs:523`, `executable_plan_store.rs:49` | `validate`, `register_executable_plan` | The IL has no production registrar and no per-node timeout; the bridge refuses Call, Suspend and ChildPlan | T,C | P1 | Worker tool batches compile to `ExecutablePlanV1` with timeouts. |
| `src/company_os/run_story.rs:226`, `traces.rs:103` | `get_run_story`, `get_trace` | No single run dump; no route from run id to trace id; no CLI | V | P1 | `company-os run <id> --json` emits turns, tool I/O digests, tokens, jobs and evidence ids. |
| migrations (24 event tables) | RLS | No RLS on `llm_gateway_events`, `run_execution_events`, `run_failure_events`, `hitl_override_events` and 20 more | C | P1 | `relrowsecurity` is true on all 82 `*_events` tables (a CI check). |
| `crates/hsm-agent-transport/src/executor.rs:287,1119-1141` | default `tool_policy`, deny path | Default allows everything; a deny aborts the whole turn | V | P2 | Default deny; a deny becomes a tool error result. |
| `src/tools/tool_permissions.rs:17-19` | `from_env` | The environment firewall allows everything when unset | V | P2 | Remove it; the sealed contract is the firewall. |
| `src/tools/registry.rs:2300-2392`, `seb.rs` | SEB certificate verify | `issue_certificate` has no production caller, so this never runs | C | P2 | Wire it or delete about 1.1K lines. |
| `migrations/20260801090000:62-71` | `governance_events_stored` | No sequence; append-only by grant only | C | P2 | A `seq` identity column plus a trigger that forbids mutation. |
| `src/company_os/agents.rs:1339` | agent PATCH | Direct `UPDATE company_agents` next to an event stream | C | P2 | The projection is written only by the replay or append function. |
| `src/company_os/http_ops.rs:2486,2563,2585` | automation, reclaimer and oauth loops | `sleep(15/15/120 s)` polls | C | P2 | Driven by `wait_for_work` or `LISTEN`, or by due-time parks. |
| `src/company_os/workspace_catalog.rs:2127-2277` | `hermes_skill_paths` / import | Repo root taken from `current_dir()`; skill body pasted raw into prompts | T | P2 | Skills are digest-pinned artifacts with max steps and a timeout. |
| `src/company_os/otel_projection.rs:403` | `plan_run_spans` | `otlp-telemetry` is not in `full` | V | P2 | On by default with a local file exporter. |

---

## 6. Bandaids (rules or shims that exist because the runtime is wrong)

**Prompt rules with no code enforcement.** Quoted from `src/company_os/prompt_prefix.rs:20`:
- "use only the managed company account"
- "read the live source message before drafting"
- "never open Outlook as a desktop app"

**Prompt rules that stand in for a structured protocol:**
- "INVALID RESPONSE. You MUST output ONLY a JSON object…" (`enhanced_agent.rs:3183`), plus the soft-lock escape (`:2955`) and "Do not call any more tools" (`:3239`).
- "This is runtime control (not LLM-generated code)", injected by `typed_combinator_controller.rs`.
- "Advice is prose only… never contain commands" (`run_advisor.rs:182`).
- "Treat it as authoritative context" for a 240-character compaction (`agent-chat-server.ts:~4799`).
- The `company_memory_append` tool description steers "policies… decisions" into memory (`company_os_tools.rs:2336-2341`) that the runtime then quarantines.
- The worker memory block prints `source=… by … policy …` for the model to weigh, instead of filtering (`memory_arbitrator.rs:1974-1985`).
- `[evidence:…]` tokens are string-matched (`grounded_answer.rs`).

**Runtime shims:**
- A home-directory blocklist instead of a workspace root.
- `approvals.json` with a 1.5 s poll.
- A 60 s heartbeat doubling as the cancel channel.
- A `Box::pin` added only to avoid a stack overflow (`http_worker.rs:4539-4544`).
- 30 s and 15 s wake-up backstops that the code comments admit to (`work_wake.rs:16-36`).
- `validate_run_pre_write` returns Ok for runs with no contract "during rollout" (`pre_write_guardrails.rs:171-179`).
- Codex runs `danger-full-access` and relies on the outer Seatbelt profile (`services/vendor-cli-shim/src/providers/codex.ts:76`).

**Launcher:**
- A 30 s wait.
- `down` implemented with `lsof`.
- `HSM_OPERATOR_AUTH_OPEN=1` auto-set.
- A banner telling users "Postgres container keeps running" and to run `bash scripts/company_os_postgres.sh down`.

**Repo-process rules for development agents** (`AGENTS.md` "Shared Working Tree", `tasks/lessons.md`): "never stage whole shared files", "inspect existing migration versions", "run shared-tree-doctor". These exist because several agents share one checkout. The fix is one worktree per session (`isolation: worktree`) plus a migration-version lint, not more rules.

---

## 7. Delete list

1. **The text-JSON task loop** (`EnhancedPersonalAgent` as a Company OS backend, about 4.8K lines of `src/personal/enhanced_agent.rs`), after the P0 migration. Also its per-turn `MEMORY.md`/`USER.md` injection, `honcho`, and `autodream` on the console path.
2. **`approvals.json`** (`src/harness/approval.rs`) and the file-poll loop in `registry.rs`.
3. **`typed_combinator_controller.rs`.**
4. **Dead kernel pieces in `src/company_os`:**
   - `cow_workspace.rs` + `cow_shell_adapter.rs` (1,320 lines)
   - `code_mode_{driver,session,transport,receipts}.rs` (about 3.9K)
   - `attended_session.rs` (651)
   - SEB certificate path (about 1.1K)
   - `consolidate_memory` and `write_memory_tx_legacy_receipt_in_transaction`
   - the pool helpers in `governance_revisions.rs:314-473`
   - `session_kernel` in both places (about 4.8K): **wire it in as the one Session or delete it; don't keep both.**
5. **The dream-tick memory write** and the console `saveCompactionToMemory` (derived views being promoted into memory).
6. **77 unreachable top-level modules (about 68K lines).** First the 15 second-architecture modules (about 26.8K lines): `kuramoto`, `prolog_engine`, `prolog_embedding_bridge`, `reasoning_braid`, `rlm`, `rlm_v2`, `mirofish`, `autonomous_team`, `honcho`, `dks`, `metrics_dks_ext`, `agent_core`, `memory`, `social_memory`(+`_demo`), `dream`, `dream_advisor`, `auth`, `stigmergic_policy`. Then the rest, listed in the eval reviewer's table: `delegation`, `tenant`, `gateways`, `hypergraph`, `property_graph`, `cypher_parser`, `hnsw_index`, `embedding_index`, …
7. **`hsm_trace2skill Apply` + `src/skill.rs::ingest_trace2skill_proposal` + `embedded_graph_store`.** An ungated second skill-activation path that writes `world_state.bincode`, which the product never reads.
8. **16 default-built binaries with zero script/CI references.** Move them behind `research-tools` (e.g. `ouroboros_gate`, `runtime_promotion_compare`, `hsm_cc_orchestrate`, `hsm_full_blend_gate`).
9. **`.agents/skills/hermes-*`**, a byte-near duplicate of `.claude/skills/hermes-*` (about 1.3 MB) with no runtime reader.
10. **About 60 near-duplicate `company_replay_*` plpgsql bodies.** Replace them with one parameterised fold behind the existing registry dispatch (`migrations/20260810210000__registry_aware_replay_dispatch.sql`).
11. **Two of the three launcher layers.** Keep one supervisor binary; `company-os-up.sh` becomes an implementation detail or disappears.
12. **Local disk, gitignored:** 53 `experiments_kura_*` directories (237 MB), `runs/` (76 MB), and stale root `eval_results*.json` (one shows a 96% error rate and 0 tokens).

---

## 8. Minimal kernel

Keep what exists: `agent_runs` / `chat_threads` as Session, `company_executable_plans` as Plan, `memory_revs`, `task_events`' per-task sequence, and the terminal-receipt trigger. Add only the missing objects. No new product nouns.

```sql
-- Event: the one append-only log. The 82 *_events tables fold into this (stream_kind = old table).
CREATE TABLE events (
  seq                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,   -- global replay order
  company_id         uuid   NOT NULL REFERENCES companies(id),
  stream_kind        text   NOT NULL,          -- 'run','task','memory','agent','approval','job','plan_step',...
  stream_id          uuid   NOT NULL,
  stream_version     bigint NOT NULL CHECK (stream_version > 0),
  event_type         text   NOT NULL,
  schema_version     int    NOT NULL,
  payload            jsonb  NOT NULL,
  payload_sha256     bytea  NOT NULL CHECK (length(payload_sha256) = 32),
  actor_principal_id uuid,                     -- a principal, never a free-text actor string
  actor_kind         text   NOT NULL CHECK (actor_kind IN ('human','service','model')),
  causation_seq      bigint REFERENCES events(seq),
  created_at         timestamptz NOT NULL DEFAULT clock_timestamp(),
  UNIQUE (company_id, stream_kind, stream_id, stream_version)            -- OCC
);
-- REVOKE UPDATE, DELETE, TRUNCATE; BEFORE UPDATE OR DELETE trigger raises; ENABLE + FORCE RLS on company_id.
-- company_replay(kind, company_id, id) = one fold that reads ORDER BY stream_version, dispatched via the registry.

-- Evidence: bytes that software observed. Content-addressed. Never model-asserted.
CREATE TABLE evidence (
  id              uuid PRIMARY KEY,
  company_id      uuid  NOT NULL,
  kind            text  NOT NULL CHECK (kind IN ('tool_io','file_snapshot','diff','test_run','command_receipt')),
  content_sha256  bytea NOT NULL CHECK (length(content_sha256) = 32),   -- hash of the FULL bytes
  blob_ref        text  NOT NULL,                                        -- blob_artifacts key; truncation lives only in views
  observed_seq    bigint NOT NULL REFERENCES events(seq),               -- the tool/step event whose runtime produced it
  created_at      timestamptz NOT NULL DEFAULT now()
);

-- PlanStep: projection of plan_step events; one row per ExecutablePlanV1 node attempt.
CREATE TABLE plan_steps (
  run_id        uuid   NOT NULL REFERENCES agent_runs(id),
  plan_digest   bytea  NOT NULL,                 -- company_executable_plans digest
  node_id       text   NOT NULL,
  attempt       int    NOT NULL DEFAULT 1,
  company_id    uuid   NOT NULL,
  state         text   NOT NULL CHECK (state IN ('admitted','running','suspended','settled','failed','reconcile')),
  input_sha256  bytea  NOT NULL,
  timeout_ms    int    NOT NULL CHECK (timeout_ms > 0),
  admitted_seq  bigint NOT NULL REFERENCES events(seq),   -- the policy decision, made before exec
  settled_seq   bigint REFERENCES events(seq),
  PRIMARY KEY (run_id, node_id, attempt)
);
CREATE TABLE plan_step_evidence (run_id uuid, node_id text, attempt int, evidence_id uuid REFERENCES evidence(id),
  PRIMARY KEY (run_id, node_id, attempt, evidence_id),
  FOREIGN KEY (run_id, node_id, attempt) REFERENCES plan_steps);

-- Edit: every file mutation, with pre/post digests. Replaces "digest in ToolOutput metadata".
CREATE TABLE edits (
  id            uuid PRIMARY KEY,
  company_id    uuid NOT NULL,
  run_id        uuid NOT NULL REFERENCES agent_runs(id),
  workspace_id  uuid NOT NULL,                   -- the leased clone; never the host checkout
  path          text NOT NULL,
  pre_sha256    bytea,                           -- NULL = create
  post_sha256   bytea NOT NULL,
  lease_seq     bigint NOT NULL REFERENCES events(seq),
  evidence_id   uuid NOT NULL REFERENCES evidence(id)   -- kind='diff'
);

-- Approval: replaces approvals.json and the 5 other approval tables. Single-use, bound to the exact bytes approved.
CREATE TABLE approvals (
  id              uuid PRIMARY KEY,
  company_id      uuid  NOT NULL,
  subject_kind    text  NOT NULL CHECK (subject_kind IN ('tool_call','plan_step','memory_rev','skill','command')),
  subject_sha256  bytea NOT NULL,
  requested_seq   bigint NOT NULL REFERENCES events(seq),
  decision        text  CHECK (decision IN ('allow','deny')),
  decided_by      uuid,                           -- human principal; CHECK decided_by <> requester via trigger
  decided_seq     bigint REFERENCES events(seq),
  consumed_seq    bigint REFERENCES events(seq),  -- single use
  expires_at      timestamptz NOT NULL
);   -- waiters LISTEN approvals_<company>; no file, no poll

-- Job: replaces in-memory tokio sleeps and the 3 job tables. Durable time-slices.
CREATE TABLE jobs (
  id               uuid PRIMARY KEY,
  company_id       uuid  NOT NULL,
  run_id           uuid  REFERENCES agent_runs(id),
  kind             text  NOT NULL,
  input_sha256     bytea NOT NULL,
  state            text  NOT NULL CHECK (state IN ('queued','leased','running','parked','done','failed')),
  not_before       timestamptz NOT NULL DEFAULT now(),     -- replaces sleep(delay)
  lease_owner      text,
  lease_generation bigint NOT NULL DEFAULT 0,
  lease_expires_at timestamptz,
  last_seq         bigint REFERENCES events(seq)
);   -- claim: UPDATE ... WHERE id = (SELECT id FROM jobs WHERE state='queued' AND not_before<=now()
     --        ORDER BY not_before FOR UPDATE SKIP LOCKED LIMIT 1); pg_notify on insert; a restart re-claims expired leases.

-- Memory: keep memory_revs; bind its predicate to the claim and its evidence to real rows.
ALTER TABLE memory_revs ADD COLUMN claim_sha256 bytea NOT NULL;   -- predicate must reference this
CREATE TABLE memory_rev_evidence (revision_id uuid REFERENCES memory_revs(revision_id),
  evidence_id uuid REFERENCES evidence(id), PRIMARY KEY (revision_id, evidence_id));
```

**Rules the schema enforces, not the prompt:**
- A model-kind actor can append events but never `decided_by` an approval.
- `memory_revs` requires ≥1 `memory_rev_evidence` row whose `evidence.observed_seq` belongs to a settled `plan_step`.
- Vectors, checkpoints and community summaries live in separate tables keyed by `content_sha256` and are safe to drop.

---

## 9. Patch order

**P0: tomorrow.** Each item must go red on a new test before the fix.

1. **`src/company_os/intelligence_operator.rs:210-220`.** Delete the dream-tick `write_memory` call (keep the governance event only if it is deduped). Fix the stale test `:344-357` to assert 0 quarantine rows after 3 ticks. **This must land before anyone rebuilds `hsm_console`.**
2. **`scripts/company-os-agentchat.sh`:**
   - Add an EXIT trap that owns `STACK_PID`.
   - Replace the 30 s budget with a readiness file descriptor written by `company-os-up.sh` after `wait_console_health`, plus a one-line "building…" status.
   - `--stop` reads `<HSMII_HOME>/company-os-<port>.launcher.lock/owner.pid` and TERMs that process group (the `stop_console` EXIT trap at `up.sh:1185` already stops the children).
   - Stop truncating `STACK_LOG` from a second invocation.
   - Add the tests to `scripts/company-os-launcher.test.sh`.
3. **`scripts/company-os-up.sh:987-1002`.** Start degraded by default when there is no key.
4. **`src/harness/thread_workspace.rs` + `src/tools/security.rs:555-640`.** No root means refuse (strict by default). Create a per-thread root for AgentChat in `http_companies.rs` before `run_admitted_agent_chat_inner`. Extend the blocklist to cover `.claude`, `.codex`, `.config/gh` and `.hsmii` regardless of root.
5. **`src/tools/registry.rs:3219-3310` + `src/harness/approval.rs`.** Tool approvals become `company_approval_requests` rows plus NOTIFY. Delete `approvals.json`.
6. **`src/tools/background_job_tool.rs:276` + `src/company_os/background_jobs.rs`.** Replace `sleep(delay)` with a `not_before` column plus a claim; add a restart test.

**P1: this week.**

7. **Default task backend.** Change the default in `rlm_repl.rs:165-180` and `native_runtime_adapter.rs:347` to `ProviderTurnExecutor`. Make an explicit backend choice win. Remove `MEMORY.md`/`USER.md`/`AGENTS.md` injection from the Company OS path (`enhanced_agent.rs:777-782`).
8. **Persist runtime events.** Replace `|_| Ok(())` with a sink into `run_execution_events` (`http_companies.rs:5465`, `native_runtime_adapter.rs:362`). Add `company-os run <id> --json`, joining `run_story.rs` and `traces.rs`.
9. **`execution_controller.rs:414`.** Completion requires an exit status plus an observed receipt.
10. **`http_worker.rs:7341-7369`.** Store the sha256 of the full tool output plus a blob reference.
11. **Memory.**
    - Bind the predicate to the claim (`evidence.rs`, `memory_review.rs`, `governance_revisions.rs`).
    - Archiving requires a reviewer (`memory_review.rs:548`, `company_memory.rs:1140`).
    - Scope principal tokens away from the tool surface (`company_tool_http.rs:73-139`).
    - Move vectors to a side table with a model id (`company_memory_hybrid.rs:323-343`, plus a migration stripping `embedding_*` from the ledger snapshot).
    - Retention redaction (`retention_collector.rs`).
12. **Shell.** Gate on the `shell_effect` tree-sitter verdict before spawn, and make Strict the default (`shell_tools.rs`, `bash_policy.rs`). Stop Seatbelt granting the process cwd (`posix_sandbox.rs:164`).
13. **Worker writes** go through `workspace_hashline` on a leased clone (`http_worker.rs:6194-6241`).
14. **RLS** on the 24 event tables (new migration), plus a CI check over `pg_class`.
15. **Delete** `typed_combinator_controller.rs` and the dead kernel files listed in §7 item 4.

**P2: later.**

16. **One `events` table** (§8) with registry-dispatched replay. Move the ~82 tables into it one aggregate kind at a time. Add a `seq` column to `governance_events_stored`. Make the `company_agents` projection replay-only.
17. **`ExecutablePlanV1`** gets node timeouts and becomes the compile target for worker tool batches and the RLM REPL.
18. **Replace sleep loops** (`http_ops.rs:2486,2563,2585`, ttsr, external-adapter) with due-time parks plus `LISTEN`.
19. **Delete the 77 unreachable modules** and gate the 16 unreferenced binaries. Remove the `.agents/skills/hermes-*` duplicate.
20. **Skills** become digest-pinned artifacts with max steps, a timeout and suspend (`company_skills.rs`, `agent_chat_skill_routing.rs:439-455`).
21. **Operability:**
    - Production `next start` build.
    - `otlp-telemetry` in `full` with a file exporter.
    - Linux `down` without `lsof`.
    - A Windows story, or an explicit refusal.

---

**Not verified in this session:**
- No Rust or JS tests or builds were run.
- The launcher's first-run and `down`-respawn behaviour is code-traced, not executed.
- The dream flood is traced from code; the live DB shows it has not happened with the running binary.
- The `EnhancedPersonalAgent` shared `ACTIVE_ROOT` race is inferred.
- RLS counts, migration counts, row counts and the quarantine/receipt figures are from live read-only SQL on 2026-09-22.
