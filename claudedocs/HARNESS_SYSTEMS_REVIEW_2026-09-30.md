# Harness systems review, HEAD re-verification: postmortem and redesign blueprint (2026-09-30)

**Target:** the production Company OS agent harness at `main` **9bbde2c6**. It runs two lanes.

AgentChat:

```
POST /api/company/companies/:id/agent-chat
  -> post_agent_chat -> run_admitted_agent_chat_inner   (src/company_os/http_companies.rs)
  -> hsm_agent_transport::ProviderTurnExecutor          (crates/hsm-agent-transport)
  -> hsm_agent_runtime::RuntimeSession                   (crates/hsm-agent-runtime)
  -> HttpChatService (OpenAI-chat, non-streaming)        (src/company_os/agent_transport_adapter.rs)
```

The `hsm` worker lane, which is the busiest by recorded gateway traffic:

```
http_worker.rs -> EnhancedPersonalAgent::process_with_hermes (src/personal/enhanced_agent.rs)
  -> OllamaClient::chat -> OpenRouter
```

**Relation to the previous review:** this document supersedes the *status* in `claudedocs/HARNESS_SYSTEMS_REVIEW_2026-09-29.md`, which is still the reference for principles and mechanism detail. Since then, `fix/harness-systems-review` merged into `main` at `190c7524`. Its five commits are `f35634e7`, `7b90c211`, `984452f0`, `c60a41c1` and `7f00027c`. This pass asks four questions:
1. What did those fixes actually fix?
2. What did they break, or leave half-done?
3. Which of yesterday's claims were wrong?
4. What did yesterday miss, chiefly the worker lane and the settle path?

**Method:**
- Five read-only sweeps (state, runtime, control, inference/tools, interface/tenancy), all run against `git show HEAD:` and `git grep HEAD`. The working tree is shared and dirty, so it was never read as if it were HEAD.
- The reviewer then directly re-verified every new P0 and P1 at HEAD, and read the worker lane directly.

**Status of claims:**
- Nothing was built, run or tested in this pass.
- `f35634e7` says "UNCOMPILED" in its own message. `984452f0` and `c60a41c1` were never compiled in the root crate.
- **[verified]** means the reviewer read the cited HEAD line. **UNVERIFIED** means not confirmed.

**Missing pieces, stated rather than invented:**
- *The Harness Playbook* text is not in this repository. The principles below are the review brief's.
- The Zeron desktop fork (`external/company-os-desktop`) was not re-read.
- Runtime behaviour such as hyper dropping handlers on disconnect, or the Console approve button returning 404, was not probed.

---

## 0. Verdict

The merge made the **effects layer** more honest:
- A refusal no longer aborts the turn.
- Spawned tools are aborted on drop.
- The env tool can no longer mutate the host.
- Edits require a unique match.
- Containers have cgroup limits.

It did not touch the **session layer**. `session_kernel` still has zero production callers. Turn N+1 is still rebuilt from 20 text rows. The canonical route still discards its typed event stream.

Three of the fixes landed *half-wired*, and each creates a new failure mode:

1. **Refusal as data.** A `Prompt` now tells the model to wait for an approval that no code path can ever create.
2. **The loop guard.** It counts refusals as failures, so the third identical denied call still aborts the turn.
3. **Truncation.** The fix was written against `crates/hsm-agent-provider-http`, but that crate is **not on the production AgentChat path**. Production gets one `finish_reason == "length"` check.

This pass also finds a new availability P0. The route has no settle-on-drop. A client disconnect therefore leaves the run `running`, and the per-thread queue refuses every new turn for about an hour.

Correctness is still architectural at the tool-admission boundary and conventional everywhere above it. The fixes added more convention (text fences, advisory refusal prose) rather than more construction.

---

## 1. Design envelope and the four architecture tests

| Test | 09-29 | HEAD | Strongest evidence at HEAD |
|---|---|---|---|
| Multiplexed workspace | PARTIAL | **PARTIAL** | See below |
| Remote driver | FAILS for chat | **FAILS for chat** | See below |
| Spectator | PARTIAL | **PARTIAL** | See below |
| Factorio (autonomous, hostile) | PARTIAL | **PARTIAL, marginally better** | See below |

**Multiplexed workspace — PARTIAL.** The multiplexing hazards are all process-global:
- One `broadcast::channel(1024)` for every tenant (`runtime_control.rs:602`).
- A global `ACTIVE_ROOT` (`harness/thread_workspace.rs:65`).
- A run-key-less `ACTIVITY` record (`runtime_control.rs:406-408`) that concurrent runs overwrite: last tool name, call id and phase.
- A process-wide `MemoryDetachHost` (`detached_work.rs:38-41`) sitting beside a `DurableDetachHost` (`http_companies.rs:5429-5434`), which gives two detach authorities.

**Remote driver — FAILS for chat.**
- `post_agent_chat` is blocking request/response. It has no `Sse`, and the observer is a no-op (`http_companies.rs:5474` **[verified]**).
- The content-safety classifier exists only in TypeScript (`chat-safety-policy.ts`).
- Correction to 09-29: the Rust route *does* own enqueue idempotency, through a DB unique key (`agent_chat_queue.rs:128-160`). `respond` accepts an optional key and falls back to a generated one, which gives no replay protection.

**Spectator — PARTIAL.**
- The mux is correct, but it is fed only by the coding-worker and attended-PTY lanes (`coding_worker_runtime.rs:2962`, `attended_session.rs:455`).
- SSE frames carry no `id:`.
- It is single-host: attach returns 409 when the run is live on another host (`run_steer.rs:1180-1196`).

**Factorio (autonomous, hostile) — PARTIAL, marginally better.**
- Detached landings are now fenced, but still delivered as **user-role** text (`executor.rs:1426-1429`).
- `ToolPolicy::decide(tool_name, arguments)` has no taint input (`tool_policy.rs:190-192`).
- The worker lane executes JSON objects it scrapes from anywhere in model prose (§3a).

---

## 2. Authoritative state

**Principle.** There is one append-only journal. Every session fact is a fold of it, and rewind, fork, resume, replicate and inspect are all "replay to seq N". Views and extensions emit intents and hold no truth.

| ID | Finding | HEAD status | Evidence |
|---|---|---|---|
| S1 | Canonical fold (`SessionAggregate`, `DirectorStack`, `JobRegistry`) unwired | **OPEN, P0** | The only non-kernel references are `runtime/src/lib.rs:24` (`pub mod`), `company_os/mod.rs:89` and the adapter `company_os/session_kernel.rs:49,59`, which has no callers. The kernel docs (`session_kernel/mod.rs:1-8`) still claim a host "can persist" events, and nothing marks the module unwired. |
| S2 | Turn N+1 = `chat_thread_messages … LIMIT 20`, user and assistant text only | **OPEN, P0** | `http_companies.rs:5051-5065` (now `ORDER BY created_at DESC` then re-sorted, which is an improvement), fed at `:5437`. Tool items, reasoning and compaction state still die with the request. |
| S3 | Typed `AgentEvent` stream discarded | **OPEN, P0** | `http_companies.rs:5474` **[verified]**. Correction: `native_runtime_adapter.rs` takes `observe` as a parameter (`:405-430`). The no-ops survive only in the `run_native_worker_turn` (`:362`) and `run_managed_model_turn` (`:395`) wrappers. |
| S4 | Cross-request resume impossible | **OPEN, P0** | The only production `DurableTurnCursor::fresh()` is `http_companies.rs:5424`. Correction: the 09-29 cite `agent_transport_adapter.rs:1795` is test code. `from_last_allocated` is used only by the CLI (`hsm-agent-cli/src/lib.rs:534,777`). |
| S5–S7 | 4–5 session stores, 2 journals per run, CRUD+CDC lifecycle | **OPEN** (no commit touched them) | Unchanged at the stat level. Not re-inventoried line by line. |
| S8 | Rewind and fork are `PreviewOnly` lineage records | **OPEN** | `crates/company-os-api/src/operator.rs:364-376` |
| S9 | Process globals escaping the journal | **OPEN** | `LAST_BROWSER_SESSION` (`browser_tools.rs:27`, opt-in). `HashMap<String, Child>` (`coding_primitives_tools.rs:51`). `init_task_state` is test-only (`registry.rs:1873`; every caller is inside `mod tests`). So `task_state` is always `None` in production, `sandbox_decision()` returns `FullAccess` (`registry.rs:2129-2135`), and seven reader sites (`:2305`, `:3156`, `:3501`, `:3562`, `:3653`, `:4041`, `:4106-4119`) read a field that is never populated. |

### New findings

**S10 — P1. Two session identities for one turn.**
- The runtime and WAL session is `company-chat-{company}-{run}` (`http_companies.rs:5293`).
- The harness envelope's `lead_thread` is `company-chat-{company}-{thread}` (`:5308`).
- Anything keyed on the harness id is thread-scoped, while the transcript and tool WAL are run-scoped. There is no join key that survives turns.

**S11 — P1. Seven more process-local maps hold run authority or run state.**
- `run_steer.rs:134,147,971` (`SESSIONS`, `BOUNDARIES`, `OUTPUTS`)
- `runtime_control.rs:424` (`control_registry`)
- `rlm_tools_bridge.rs:61` (an **authority** table: `RlmBridgeCapability` keyed by company and run)
- `mcp_lifecycle.rs:95`
- `desktop_control.rs:175`

Each fails closed on restart, which is good. None of them is foldable, and a second instance cannot serve any of them.

**S12 — P2. Two tool-output caches with unaudited tenancy.** `company_web_extract.rs:118` and `company_memory_hybrid.rs:853,1146` (`BM25_CORPUS_CACHE`, `DENSE_CORPUS_CACHE`) are process-global. Whether their keys include the tenant is **UNVERIFIED**.

### Minimal correct redesign

Unchanged from 09-29 §2: one `session_journal(session_id, seq, kind, payload, digest_prev)`, with the loop appending `SessionEvent`. Add one requirement:
- **The session id is the thread id**, and run ids are sub-keys.
- The adapter must use one identity for the envelope, the runtime and the WAL, or `fold(journal)` has nothing stable to fold over.

---

## 3. Runtime and execution model

**Principle.**
- The sandbox executes and never decides.
- Tool, job and subagent are one cancellable stream with a central kill boundary and central limits.
- The lifecycle lives in the authoritative state.

| ID | Finding | HEAD status | Evidence |
|---|---|---|---|
| R1a | Tool `JoinHandle` detached on cancel | **FIXED, no test** | `AbortOnDrop` (`executor.rs:1465,1505-1525`). The kill reaches child processes: `run_owned_command` cancel oneshot, then the process-group kill (`harness/owned_process.rs:168+`); Docker does `docker rm -f` (`docker_bash.rs:196-215`). No test asserts that a tool task is aborted. `7b90c211` only proves the execute future is dropped. |
| R1b | Driver `drop(self.handle.spawn(future))` | **PARTIAL** | Still at `runtime/src/lib.rs:56`, but `drive` does `select(cancelled, execution)` and `ProviderTurnExecutor` has a zero drain timeout, so cancel drops execution at any await point. |
| R1c | Route-future drop | **PARTIAL, and it exposes P0 R9** | `CancelTurnOnDrop` (`runtime/src/lib.rs:440-444,479`) now cancels the turn. The route's settle and release code still does not run. |
| R1d | Chat runs not registered with `run_steer` | **OPEN, P1** | There are no `run_steer` references in `http_companies.rs`. The only registrar is `coding_worker_runtime.rs:2954`. Operator Interrupt (`runtime_control_http.rs:~1209`) can only abort already-detached tools. |
| R2 | Subagents outside the cancel tree; `wait_timeout_s` ≤ 900 vs a 60s registry deadline | **OPEN** | `company_os_tools.rs:3185-3215`, `registry.rs:1755,2785`. `set_timeout` has no production caller. |
| R3 | Ambiguous mutating timeout reported as a plain error | **OPEN, P1** | `agent_tools_facade.rs:118-133`. `ToolExecution::unknown` exists (`hsm-agent-tools/src/execution.rs:178`) and the facade never uses it. |
| R4 | No production consumer of dangling tool claims | **OPEN, P1, now worse** | See R10 |
| R5 | About twelve "run a thing" APIs | **OPEN** | `JobRegistry` still exists only in `session_kernel` |
| R6 | Docker limits | **PARTIAL** | Now has `--memory 2g`, `--memory-swap 2g`, `--pids-limit 512`, `--cpus 2`, `no-new-privileges`, five dropped capabilities, and network `none` (`docker_bash.rs:14-35,130`). Still has **root**, no `--read-only`, no `--cap-drop ALL`, and an `rw` workspace bind. The image is the mutable tag `alpine:3.20`. `apple_container_tool.rs:13` still uses `alpine:latest`. |
| R7 | `ToolContext` = `{session_id, call_id}` | **OPEN** | `hsm-agent-tools/src/lib.rs:251-254`. There is no token, so abort-on-drop is the *only* cancellation. Work in `spawn_blocking` (for example `registry.rs:1831`) and nested spawns outlive it. |
| R8 | Fire-and-forget spawns | **OPEN** | `detached_work/durable.rs:276`, `model_gateway.rs:1057`, `runtime/src/lib.rs:56` |

### New findings

**R9 — P0 (availability). No settle-on-drop, and one disconnect wedges the thread for about an hour [verified code path].**
- Settlement is plain `.await` code *after* the turn. This covers `agent_chat_queue::settle` and `release` (`http_companies.rs:5491,4952`), `settle_agent_chat_run` (`:5496,5557`), `record_terminal_outcome` and `record_governance_refusal`.
- No `tokio::spawn` or drop guard anywhere in `http_companies.rs` protects that code.
- If axum or hyper drops the handler future, the run row stays `status='running'`, and `claim_tx` then refuses every new turn on that thread with `Conflict("another AgentChat turn is still running")` (`agent_chat_queue.rs:313-324` **[verified]**).
- Only `reconcile_leaseless_running_runs` clears the row, after at least 3600s (`agent_runs.rs:~45`).
- `f35634e7` made the *turn* cancel cleanly on drop, which makes this path easier to reach.
- **UNVERIFIED:** that hyper 1.8 or axum 0.7.9 drops the handler on client disconnect in this setup. It is the documented default behaviour, and nothing here prevents it.
- *Redesign:* the handler spawns `turn + settle` as one task and holds its handle. Dropping the handler no longer affects settlement. Or, at minimum, add a drop guard that schedules `settle(… cancelled)`.

**R10 — P1. Abort-on-drop increases the rate of claim-without-result, and nothing reads them.**
- An aborted mutating tool leaves a journaled claim with no result and no cancellation record.
- R4 means no production code reads it, and a fresh cursor per request (S4) means the next turn cannot see it.
- The fix converted an orphaned-but-running tool into a killed-mid-effect tool. That is the right trade, but it creates an unreconciled partial effect.
- *Redesign:* on abort, the `AbortOnDrop` guard journals `ToolCancelled { call_id, effect: Unknown }` and the next admission's `plan_resume` must surface it.

**R11 — P2. Detached tools survive the route drop.** The new guards do not cancel work already handed to the detach host. `detached_work::cancel_run` is called only from runtime-control, so landings accumulate in the process-global host.

**R12 — P2. Gap before the guard.** `CancelTurnOnDrop` is armed only after `Executor::submit(...).await` returns (`runtime/src/lib.rs:~437`). A drop during the submit await can leave an accepted turn with no guard.

### 3a. The worker lane, which the 09-29 review did not cover

The worker is the busiest lane, and it is a different harness. It is a hand-rolled `for turn in 0..max_turns` loop (`enhanced_agent.rs:2787`) with an in-memory `Vec<ChatTurn>` conversation and a text-JSON, one-tool-per-turn protocol with no schemas. It runs under `with_company_llm_scope` (`http_worker.rs:7439`), so the sealed contract recheck in the registry does apply.

What it does well:
- `call_id = stable_tool_call_identity(msg.id, turn, tool, params)` (`:3243`).
- `recover_private_provider_turn(turn)` runs before every provider call and refuses on `ReconciliationRequired` (`:2806-2830`).

So its **effects** replay deterministically. In that narrow sense it is closer to a fold than AgentChat.

**W1 — P1. Tool calls are scraped from anywhere in model prose [verified].**
- `extract_tool_call_json` (`enhanced_agent.rs:4477-4505`) tries whole-text JSON, then a fenced block, and then **any** brace-balanced `{…}` containing `"tool"`, found anywhere in the response.
- A model summarising a hostile page or file that contains `{"tool":"company_create_task","parameters":{…}}` executes it. Echoing tool output is ordinary summarisation behaviour, so an injection becomes an execution even when the model "meant" to quote.
- Policy still gates the call, but a tool the contract allows (for example `company_memory_append`) would run.
- *Redesign:* accept a tool call only when the *entire* response is one JSON object. Better still, move the worker onto the transport's native tool-call protocol.

**W2 — P1. Tool output and harness nudges arrive as user speech.**
- Tool results become `current_query = "Tool '{name}' returned:\n{output}\n\nContinue…"` (`:3367`).
- Harness policy messages ("System: Tool 'x' is not available", "INVALID RESPONSE…") are also user turns (`:3031`, `:3398`).
- There is no fence and no role separation. The model cannot distinguish operator, harness and hostile content.
- The AgentChat adapter's `fence_tool_result` (`agent_transport_adapter.rs:1255`) is not reused here.

**W3 — P1. Policy is in the loop body as string matches.**
- Worker-only tool blocklists (`:3013-3025`) and alias rewrites (`company_task_create` → `company_create_task`, `:2991`) are hard-coded.
- An intent-regex "collaborative planning" block on `company_create_task` (`:3044-3066`) also lives there.
- Required-field nudges (`due_at`, `priority`) are hard-coded too.
- None of this is in the sealed contract or journaled, and it is invisible to the transport lane. It is a tenth policy decider.

**W4 — P2. Conversation state is in-memory only.** Effects replay from the WAL, but the prompt that produced them does not. A resumed worker rebuilds `conversation` from turn 0, and the result depends on the recovered responses matching. Whether a production resume path exercises this is **UNVERIFIED**.

**W5 — P2. Budgets come from env reads in the hot path.** `HSM_HERMES_MAX_TURNS` is read with `std::env::var` per call (`:2587`), not sealed at admission.

### Minimal correct redesign

Unchanged from 09-29 §3 (collapse onto `JobRegistry`, and put a `CancellationToken` in `ToolContext`), plus three additions:
- Spawn `turn + settle` together (R9).
- Journal `ToolCancelled` from the abort guard (R10).
- Register chat runs with `run_steer` (R1d).

The worker lane should be retired onto `ProviderTurnExecutor` rather than hardened in place. It is a second loop that re-solves parsing, policy, loop-guarding and recovery by hand.

---

## 4. Control plane

**Principle.**
- Policy is host-side: one arbiter, one answer per candidate.
- Settings are in-band, inherited by narrowing only, and journaled.
- Plan mode, steer and loops are journaled director frames.

| ID | Finding | HEAD status | Evidence |
|---|---|---|---|
| C1 | About nine policy deciders | **OPEN, now 10+** | New `active_agent_suspension_decision` (`model_gateway.rs:~225`). The contract is evaluated at `executor.rs:1108` and `:1144`, rechecked at `registry.rs:2811` and `:3476`, then the firewall, approvals, scope, credentials, reputation and five constant engines. Add W3 for the worker lane. |
| C2a | Refusal kills the turn | **FIXED in the direct path; reintroduced via C11** | `executor.rs:1144-1173` **[verified]** |
| C2b | Route pins tools the contract denies | **OPEN, P1** | `PINNED` is 22 names (`http_companies.rs:4543-4566`), and the baseline allows 8 (`effective_guardrails.rs:~131`). `bash`, `web_fetch`, `background_job`, `company_create_task` and the rest are advertised and then refused. With refusals now spending model calls instead of failing fast, this guarantees refusal churn. |
| C3 | Approval request and expiry are not events; JSON fallback; body `actor` | **OPEN / PARTIAL** | Request is a bare INSERT and expiry a bare UPDATE (`tool_call_approvals.rs:234-247`, `:73-90`). The JSON store is now flock'd, but `decide` still writes a permanent global rule (`harness/approval.rs:109-130`). **Resolved from UNVERIFIED:** `api_router` is mounted only by `hsm_api` and `personal_agent` (`api/mod.rs:515`), behind one shared `HSM_API_BEARER_TOKEN` (`:608`), and `actor` comes from the body (`:734`). The Console's `/api/approvals/decide` forward (`agent-runs/interaction/route.ts:113`) targets `hsm_console`, which does not mount that path, so the approve button probably 404s (**UNVERIFIED** at runtime). |
| C4 | Task-local fail-open | **OPEN** | `model_gateway.rs:218-224`. AgentChat and the worker are scoped. Unscoped callers lose the contract check and fall back to the JSON file. |
| C5a | Model-callable `env set` mutates host env | **FIXED** | `system_tools.rs:76-140`. `set` is refused, and `get`/`list` read only `sealed_env_pairs()` (PATH, HOME, TMPDIR, LANG and similar), so no `HSM_*` knob is exposed. |
| C5b | Env sprawl | **OPEN** | Rough counts: `src/harness` 42, `src/tools` 124, `src/company_os` 357. The transport and runtime crates have 0. |
| C6 | No Director in production | **OPEN** | `DirectorStack` is referenced only in its module and the aggregate |
| C7 | Tool grants can widen through layers | **OPEN (09-29 cited the wrong file)** | `company-os-core/src/guardrail_contract.rs:280-287`: `or_insert` plus `max` lets a runtime or task layer insert `bash: allow` that the baseline lacks. Only a wildcard Allow is rejected (`:1109`). `"*": deny` is never consulted. Whether task creators can write `step_policy` is UNVERIFIED. |
| C8 | No plan mode; steer is process-local | **OPEN** | No `plan_mode` symbol anywhere. `run_steer.rs:131` |
| C9 | AgentChat prompt receipt excludes system prompt and tool surface | **OPEN** | `prompt_receipts.rs:254` digests the message and history only |

### New findings (defects in the `f35634e7` refusal fix)

**C10 — P1. A contract `Prompt` is a dead end [verified].**
- `tool_decision_from_contract` builds the approval reference `guardrail:{digest}:{tool}` (`effective_guardrails.rs:342`).
- That string is constructed nowhere else and consumed nowhere (`git grep '"guardrail:'` shows one hit).
- The transport refuses before the registry, so no `company_approval_requests` row is ever created. The registry's own approval key (`approval_identity`, `registry.rs:3165`) is different.
- The model is told "do not retry until it is granted", and nothing can grant it. In this route, Prompt is an undocumented Deny that tells the model to wait.

**C11 — P1. The loop guard turns repeated refusals back into a turn abort [verified].**
- `tool_loop.admit` runs *before* policy (`executor.rs:1070`).
- A refused call is then recorded as `complete(false)` (`:1314`), because `not_started.success() == false`.
- With `max_repeated_failures = 2`, the third identical denied call returns `Err(AgentError::Turn(tool_loop_detected))`. That is the failure mode the fix targeted, one step later.
- With C2b advertising 14 or more denied tools, this is reachable in ordinary use.
- *Redesign:* a policy refusal is not a tool failure. Either the loop guard ignores `not_started(policy)`, or, better, refused tools are removed from the advertised set once refused.

**C12 — P2. Refusal evidence is not journaled, and events contradict each other.**
- The refusal path emits `status:"blocked"` (`executor.rs:1156`). The shared tail then emits `status:"failed"` for the same `call_id` (`:~1316`), so consumers keyed by call id see two results.
- Both go through `drop(events.emit_lazy(...))`, and the observer is a no-op (S3), so the refusal is recorded nowhere durable.
- The `tool_search` refusal and "not activated" paths still use `ToolExecution::error`.

### Minimal correct redesign

This is the same as 09-29: `DirectorStack` becomes the single arbiter. One rule is now non-negotiable: **advertise exactly the contract-executable set, with Prompt tools marked, and nothing else.** That single change makes C2b, C10 and C11 structurally impossible:
- A tool that is not advertised cannot be called.
- A Prompt tool's call parks a journaled continuation whose approval key the ledger actually issues.

---

## 5. Inference layer

**Principle.**
- Provider quirks are data: one capability table with precedence and an explicit `Unknown`, consulted by codecs before encoding.
- Stop reasons are typed outcomes.
- Compaction is scheduled and journaled.
- Small local models do harness-internal work.

### Scope correction (the most important inference finding)

The root crate does **not** depend on `hsm-agent-provider-http` (`Cargo.toml` members list only; the dependents are `hsm-agent-cli` and `hsm-agent-web`) **[verified]**. Production AgentChat decodes in `agent_transport_adapter.rs::HttpChatService`, a non-streaming OpenAI-chat client. That client:
- sends **no `max_tokens`** and **no `tool_choice`**;
- has its only stop-reason handling at `agent_transport_adapter.rs:1174`: `output_truncated = finish_reason == "length"` **[verified]**.

So several 09-29 inference findings targeted the CLI and web codecs, not production:
- the Anthropic `max_tokens = 4096` (`anthropic.rs:48`);
- Anthropic replay (`anthropic.rs:134`);
- the Responses `reasoning_effort = "low"` (`responses.rs:49`);
- `984452f0`'s codec work.

They are real defects of the standalone agent, and irrelevant to Company OS chat.

| ID | Finding | HEAD status | Evidence |
|---|---|---|---|
| I1 | Capability registry unpopulated; no `tool_choice` | **OPEN, P1** | `ProviderCapabilityRegistry::new` appears only in tests (`session_kernel/capability.rs:122,265`). `tool_choice` has zero hits across provider-http, transport and the adapter. |
| I1 | String-matching quirk sites | **OPEN, severity revised** | `agents.rs:550` o1/o3 only sizes a thread-digest cap (not temperature: 09-29 was wrong). `llm/client.rs:1119` window inference feeds only logs and telemetry (09-29 was wrong on impact). The silent `qwen3.5:4b` swap is now ungoverned-only (`llm/client.rs:1936-1965`). The `x-ai/` vs `xai/` drift is still open (`ollama_client.rs:391` vs `llm/client.rs:1955`). |
| I2 | Truncation | **PARTIAL** | Production detects only `length`. `content_filter` and every other reason is committed as complete. Detection is a flag (`ChatResponse.output_truncated`): the executor appends `TRUNCATED_RESPONSE_MARKER` to a final answer (`executor.rs:1006-1008`) and refuses every tool call in a truncated response (safe). Nothing retries or continues, and `BoundaryOutcome` never sees it. |
| I2 | Context overflow handler | **OPEN, P1** | None in the adapter, transport or context. Overflow becomes provider rejection, then a turn error, then a lost turn, and the pending transcript is discarded. |
| I3 | Window constant and estimates | **OPEN / PARTIAL** | Global `272_000` (`context/manager.rs:113`). bytes/4 is used only until the first provider-reported total (P2). |
| I4 | In-flight turn is outside compaction | **OPEN, P1** | `context/manager.rs:718`. A 32-call agentic turn cannot compact itself. |
| I5 | Nondeterministic tool order | **FIXED** | `BTreeSet` (`tool_search.rs:220`), with a test at `:585`. Residual P2: the ranked tail of `agent_chat_tool_names` depends on the prompt, and sorted insertion places each new activation mid-array. Both bust the cache prefix every turn. |
| I6 | Arguments not validated against JSON Schema; wire-malformed call fails closed; `Value::String` replay | **OPEN** | No validator crate anywhere. The adapter still returns `TransportError::ambiguous` for malformed calls (`agent_transport_adapter.rs:1312-1317`). Replay sends `"input": "<raw string>"` (`anthropic.rs:134-135` **[verified]**), which is CLI/web only. |
| I7 | Judge fallback `confidence: 1.0` | **OPEN** | `llm/judge.rs:422` |

### New findings

**I8 — P1 (CLI/web path). Truncated tool-call arguments poison replay.**
- A truncated response's tool calls, with partial-JSON arguments, are still pushed into `pending_messages` and `pending_transcript` (`executor.rs:~1031-1060`).
- On the Anthropic codec, replay turns them into `Value::String`, so the next request likely fails with a 400. That defeats the truncation fix on exactly the path it was written for.
- The tests use valid JSON arguments. Anthropic streamed tool calls with no arguments may also replay as `input: ""` (`anthropic.rs:~285`), which is **UNVERIFIED** against the live API.

**I9 — P2. "Re-issue in a shorter response" can be unsatisfiable.** With a fixed output cap, a large `write` payload can never fit, so the loop runs until the loop guard or the 32-call cap.

**I10 — P2. Unhandled stop outcomes are committed as success.** On the codecs these are Anthropic `refusal`, `pause_turn` and `model_context_window_exceeded`, OpenAI `content_filter`, and any Responses `incomplete` reason other than `max_output_tokens`. A Responses `response.failed` event loses its error detail.

### Minimal correct redesign

This is unchanged from 09-29, with one precondition added: **there must be one provider codec.** Today there are two:
- the production `HttpChatService`;
- the CLI/web `hsm-agent-provider-http`.

Every inference fix lands on one and not the other. Make `HttpChatService` a thin transport over the `provider-http` codecs, then wire `ProviderCapabilityRegistry` into that single `encode`, and map stop reasons to a typed `BoundaryOutcome::Truncated` or `Refused` or `ContextExceeded`. Before anything is journaled, normalise tool arguments that are not an object to `{}` plus a model-visible error.

---

## 6. Tool surface

| ID | Finding | HEAD status | Evidence |
|---|---|---|---|
| T1 | `object_schema()` declares every property as a string | **OPEN, P1** | `tools/mod.rs:996` has about 80 call sites. `read` declares `offset` and `limit` as strings, then parses them with `as_u64()` (`file_tools.rs:~156`). A model that obeys the schema and sends `"10"` silently gets the default. |
| T2 | `edit` first-match | **FIXED** | `file_tools.rs:430-447`: exactly one overlapping-safe match, empty `old_string` refused, digest required |
| T3 | Bash effect is not derived from `classify()` | **OPEN** | `shell_tools.rs:360`: the classification only annotates the receipt. `bash_policy` defaults to `Permissive`. This is mitigated by the read-only Docker copy described for Company runs. |
| T4 | Name-keyed metadata tables | **OPEN** | `tools/mod.rs:429` |
| T4′ | TS MCP server lists nonexistent tools | **WRONG as stated** | `services/company-os-mcp-server/src/tool-definitions.ts` contains neither name. The phantom names live in **Console** allowlists (`agent-chat-company-harness.ts:60` `company_search_memory`, `agent-chat-server.ts:3066` `company_get_task`), so the `HIGH_VALUE` evidence set never matches the real `company_memory_search` (P2). |
| T5 | Tool activations not journaled | **OPEN** | They exist only in the in-memory catalog |
| T6 | `read` is not a resource materialiser; papercut not pinned | **OPEN** | UTF-8 only. "File too large" is raised before offset/limit slicing. `company_papercut` is absent from `PINNED`. |

### New findings

**T8 — P1. `edit_resolve_apply` bypasses the uniqueness fix.**
- `coding_primitives_tools.rs:~570` is registered at `tools/mod.rs:1404` and reachable through `company_tool_call` and ranking.
- It does `contains` then `replacen(…,1)`, accepts an empty `old_text` (which prepends), and writes with a plain `tokio::fs::write`, with no `atomic_write` or `PublicationGuard`.
- `pi_edit` (`pi_tools.rs:375`) has the same weakness. It is believed to be off the AgentChat path (**UNVERIFIED**).
- This is the "fixed one instance, not the class" pattern. Two edit primitives with different invariants is itself the bug.

### Minimal correct redesign

Unchanged from 09-29 §6: required descriptor fields, schemars-generated schemas validated at the registry, and a test that fails on any unclassified tool. Add one rule: **one edit primitive.** Every edit-shaped tool becomes a thin schema over `governed_edit`.

---

## 7. Interface and presentation

| ID | Finding | HEAD status | Evidence |
|---|---|---|---|
| V1 | No foldable stream | **OPEN, P0** | The route returns `Json({reply})` (`http_companies.rs:~5531`). `trace_stream.rs` projects span metadata only. |
| V2 | Console accumulator | **OPEN** | `WorkspaceRightRail.tsx`: 3,354 lines, 43 `useState`, client-invented `timelineSeqRef` (`:1534`), `.slice(-140)` (`:1779`), `.slice(0,24)` (`:1983`, `:2428`, `:2923`), a 2s poll (`:2266`), a 40-character dedup key (`:2325`) |
| V3 | Global runtime feed is tenant-unscoped | **RESOLVED: P1 (P0 in multi-tenant hosting)** | See below |
| V4 | Three loose item kinds plus regex; no Rust→TS codegen | **OPEN** | `WorkspaceAgentTranscript.tsx:41-43`. `isLikelyCompanionNarration` (`use-agent-chat-session-controller.ts:134`). No ts-rs, specta or typeshare in any `Cargo.toml`. |
| V5 | Second LLM narrates in the transcript | **OPEN** | `agent-chat-stream-server.ts:969`, call sites `:1914` and `:2581` |
| V6 | Safety only in Next.js | **PARTIAL (09-29 partly wrong)** | Enqueue idempotency is in Rust. The safety classifier is TS-only. |
| V7 | `stream_task_events` | **OPEN** | `http_ops.rs:4886-4925`: replays from 0, has no principal check, `unwrap_or_default()` swallows errors, and it reads a bare pool (under FORCE RLS it may silently return empty, **UNVERIFIED**) |

### V3 resolved

`GET /api/company/runtime/events/stream` (`http_ops.rs:4928`) is guarded only by `require_company_api_transport`, a constant-time compare against one process-wide `HSM_COMPANY_API_BEARER_TOKEN`. It has no `Path`, no principal and no `require_company_read_principal`.

The payload (`CompletionEvent`, `runtime_control.rs:44`) carries:
- tool `input` arguments;
- model `stream_event` deltas;
- `structured_data`;
- a `task_key` of `"<companyId>:<taskId>"`.

Who can read it:
- **Console human-session users cannot.** The proxy refuses non-`companies`/`tasks` paths with 403.
- **Anyone holding the deployment bearer, the operator secret, or a legacy principal cookie gets every company's live events.**

This is acceptable for a single-operator appliance and a cross-tenant confidentiality hole for hosted multi-tenancy.

Two related defects:
- `forwardRuntimeSseAsNdjson` (`agent-chat-stream-server.ts:1031`) fetches the stream without `Authorization`. In an authenticated deployment it silently gets a 401 (P2, **UNVERIFIED** by run).
- When it does work, events with no `task_key` pass to every viewer.

### What is right

- `hsm-session-mux` meets the spectator contract for its two lanes.
- The `hsm.company_os.result.v1` envelope carries evidence refs with `event_seq`.
- Verification (`VerifiedRunExplorer`, `verified_worker_completion`) is first-class.

### Minimal correct redesign

Unchanged from 09-29 §7: per-run `GET /runs/:id/events?after_seq=` SSE with `id:` = seq, under `require_company_read_principal`, served from the session journal. Generate the TS types from Rust. Make the Console a reducer. Delete the global stream once the per-run stream exists, rather than scoping it.

---

## 8. Stack and extensibility

This is unchanged. The extension boundary is still the best seam in the system:
- a lifecycle-only SDK;
- capability manifests with an `EffectClass`;
- generation-fenced grants;
- WASI with fuel, memory and time limits;
- MCP children starting from `env_clear()`.

The open items:
- **E1 — P2.** The extension cancellation map is process-local (`extension_transport.rs:47`), and restart reconciliation is UNVERIFIED. `wasi-plugins` is not in `full` (`Cargo.toml:210-226`).
- **E2 — P1, reinforced.** Complexity is externalised onto **core contributors**. Today's evidence adds:
  - a second agent loop (the worker, §3a);
  - a second provider codec stack (§5);
  - a second edit primitive (T8);
  - a tenth policy decider (W3).

  Each fix in the merge had to pick one of two copies, and three picked the copy production does not use or left the other copy broken.

- **Language and ownership.** Rust owns the effects. TypeScript still owns chat safety, the narrator, intent regexes and phantom tool allowlists, which makes the Next.js server a second control plane.

---

## 9. Observability, limits and failure modes

| Failure | HEAD behaviour | Δ since 09-29 | Severity |
|---|---|---|---|
| Client disconnect mid-turn | Turn cancelled cleanly and tools aborted. **Run left `running`; thread refuses new turns for ≥1h** | Better turn hygiene; exposed R9 | **P0** |
| Operator Interrupt on a chat turn | Cannot reach it; only detached tools are cancelled | Unchanged | P1 |
| Visible-but-denied tool called | Model-visible refusal; **third identical call aborts the turn** | Half-fixed | P1 |
| Contract `Prompt` tool called | Model told to wait for an approval that cannot be issued | New failure mode | P1 |
| Output truncated (production chat) | `length` only; final answer marked; tool calls refused; `content_filter` and others committed as complete | Half-fixed | P1 |
| Context overflow | Provider rejection, then turn lost | Unchanged | P1 |
| Mutating tool timeout or abort | Plain error or claim-without-result; never reconciled | Abort makes it more frequent | P1 |
| Hostile tool output (chat) | Fenced text in a user or tool message; no taint in policy | Detach fence added | P1 |
| Hostile tool output (worker) | Unfenced user text; **JSON inside prose is executed** | Newly reviewed | P1 |
| Infinite loop | `ToolLoopGuard`, 32 calls per turn, sealed budget | Unchanged | OK |
| Unknown tool | Fails closed and the model is told | Unchanged | OK |
| Spend | Charged durably before the call, under an advisory lock | Unchanged | OK |
| Container escape surface | cgroup-limited, but root, `rw` bind, tag-pinned | Improved | P1 |

**Observability.** The richest telemetry (`AgentEvent`, now including `blocked` refusals and `output_truncated`) is still dropped by the canonical route (S3). Every new signal the merge added is emitted into a no-op observer. This is the clearest single illustration that the session journal is the prerequisite for everything else.

---

## 10. Philosophy check

**Does the harness own unavoidable complexity?** At the tool-admission boundary, yes, and more so than yesterday. Above it, no. The merge demonstrates the failure pattern precisely: each fix was local and correct in isolation, but it had to be applied to one of several copies of a concept (loop, codec, edit, decider). The copies then diverged:
- the refusal text promises an approval that the other decider never issues;
- the truncation fix protects the codec production does not use;
- the edit fix protects one of two edit tools.

**Is correctness architectural or conventional?** It is conventional wherever the fix is *text*:
- the untrusted-output fence is prose inside a user message;
- a refusal tells the model not to retry and enforces nothing;
- the truncation marker is appended to assistant speech.

Convention is what documentation "tries (and fails) to enforce". Here it is documentation addressed to the model.

**Game-engine analogy at HEAD:**

| Engine concept | Status |
|---|---|
| Authoritative world | Effects and tenancy: yes. Session: no, and it now has two session identities per turn (S10). |
| Journaled changes | Effects: yes. Transcript, refusals and cancellations: no. |
| Untrusted actions | Admission: yes. Worker action *parsing* trusts free text. |
| Untrusted input | Text fences only; no taint in policy. |
| Replication | Mux only, for two lanes, single-host. |
| Scheduling | Twelve APIs; abort-on-drop is the only kill signal inside tools. |
| Protocol adaptation | Two codec stacks; capability table unwired. |
| Real-time interface | Blocking response plus poll plus client accumulation. |

---

## 11. Prioritised changes (highest leverage first)

Items 1–3 are independent of the redesign, small, and should land first. Items 4–6 are the omp → omp² step, where the kernel already exists. Items 7–10 remove duplicate copies, so future fixes cannot land on the wrong one.

1. **Settle-on-drop (R9, P0).**
   - Spawn `turn + settle + release` as one task in `run_admitted_agent_chat_inner` and await its handle.
   - Add a regression test that drops the handler future mid-turn and asserts the thread accepts a new turn.
2. **Advertise only what the contract executes (C2b, C10, C11).**
   - Filter `PINNED` and ranked tools through `tool_decision_from_contract` before building the request.
   - Exclude `not_started(policy)` from `ToolLoopGuard` failure counting.
   - Until Prompt parking exists, map contract `Prompt` to an explicit Deny whose text says approval is unavailable in this route.
3. **Tenancy and container (V3, R6).**
   - Remove or principal-scope `GET /runtime/events/stream`.
   - Run containers with `--user` non-root, `--read-only`, `--cap-drop ALL`, and a digest-pinned image.
   - Fix `alpine:latest` in `apple_container_tool.rs`.
4. **Make `SessionEvent` the production journal, with thread-stable identity (S1–S4, S10, V1).** The recipe from 09-29 §11.1 still applies. Replace the `|_| Ok(())` at `http_companies.rs:5474` with a journal appender; this alone makes the refusal and truncation signals the merge added durable.
5. **One cancellation tree (R1d, R2, R3, R7, R10).**
   - Register chat runs with `run_steer`.
   - Put a `CancellationToken` in `ToolContext`.
   - Journal `ToolCancelled{effect: Unknown}` from `AbortOnDrop`.
   - Map mutating timeouts to `ToolExecution::unknown`.
   - Cascade to subagents by `root_run_id`.
6. **One arbiter (C1, C6, W3).** Wire `DirectorStack`, and have Prompt park a journaled frame keyed by an approval id the ledger actually issues. Move the worker's hard-coded blocklists and aliases into the contract.
7. **One provider codec (§5 scope correction, I1, I2, I8, I10).** Put `HttpChatService` over `hsm-agent-provider-http`, and resolve capabilities before encoding. Stop reasons become typed `BoundaryOutcome`s, and arguments that are not an object are normalised before journaling.
8. **One agent loop (§3a).** Retire `process_with_hermes` onto `ProviderTurnExecutor`. If that cannot happen soon, at minimum:
   - accept a tool call only when the whole response is one JSON object (W1);
   - fence tool output and move harness nudges out of the user role (W2).
9. **One edit primitive and honest schemas (T1, T8).** Route `edit_resolve_apply` and `pi_edit` through `governed_edit`. Generate schemas via schemars and validate at the registry.
10. **Trust as data, not prose.** Add provenance and trust fields on `ToolExecution` and `ChatMessage`, and a taint input to `ToolPolicy::decide`. Effects after untrusted input in the same turn require approval. Reuse `fence_tool_result`'s blanket `<<<` break on the detach path meanwhile.

**Before merging any of these:** the root crate has not been compiled with `f35634e7`, `984452f0` or `c60a41c1`. A root `cargo check --lib --tests` and the transport/runtime suites must run first. `AbortOnDrop` has no regression test, and by the repo rule it needs one that fails with the guard removed.

---

## Appendix A — corrections to the 09-29 review

| 09-29 claim | Correction |
|---|---|
| `DurableTurnCursor::fresh()` at `agent_transport_adapter.rs:1795` is production code | It is test code. The only production site is `http_companies.rs:5424`. |
| `native_runtime_adapter.rs` discards its observer | The observer is a parameter. The no-ops are only in two wrappers (`:362`, `:395`). |
| C7 merge in `effective_guardrails.rs:~118-130` | It is in `company-os-core/src/guardrail_contract.rs:280-287`. |
| `agents.rs` o1/o3 gates temperature | It sizes a thread-digest cap. |
| `llm/client.rs` window inference matters | It is used only for logs and telemetry. |
| TS MCP server lists `company_search_memory` and `company_get_task` | Those names are in Console allowlists, not in the MCP server. |
| Content safety **and** idempotency are Next.js-only | Enqueue idempotency is in Rust (a DB unique key). Only safety is TS-only. |
| Anthropic `max_tokens`, `reasoning_effort` and codec issues affect production chat | Production chat uses `HttpChatService`, and those codecs serve only the CLI and web. |
| S2 history is arbitrary rows | It is now recency-ordered (still text-only and capped at 20). |

## Appendix B — verified evidence index (new in this pass)

| Claim | Location |
|---|---|
| Thread refuses a claim while any run is `running` | `src/company_os/agent_chat_queue.rs:313-324` |
| Guardrail Prompt reference constructed once, consumed nowhere | `src/company_os/effective_guardrails.rs:342`; `git grep '"guardrail:' HEAD` shows one hit |
| Loop-guard admit before policy; refusal counted as failure | `crates/hsm-agent-transport/src/executor.rs:1070`, `:1144-1173`, `:1314` |
| Production truncation detection is `length` only | `src/company_os/agent_transport_adapter.rs:1174` |
| Root crate does not depend on provider-http | `Cargo.toml:24-74`; the dependents are `hsm-agent-cli` and `hsm-agent-web` |
| Anthropic replay of unparsable arguments as a string | `crates/hsm-agent-provider-http/src/anthropic.rs:134-135` |
| Truncation marker appended to committed assistant text | `crates/hsm-agent-transport/src/executor.rs:1006-1008` |
| Worker scrapes any `{"tool":…}` from prose | `src/personal/enhanced_agent.rs:4477-4505` |
| Worker tool output fed as a user query | `src/personal/enhanced_agent.rs:3367` |
| Worker in-loop policy blocklist and aliases | `src/personal/enhanced_agent.rs:2991`, `:3013-3066` |
| Worker stable call identity and private provider recovery | `src/personal/enhanced_agent.rs:3243`, `:2806-2830` |
| Worker runs under the company LLM scope | `src/company_os/http_worker.rs:7439` |
