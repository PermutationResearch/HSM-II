# Harness systems review: postmortem and redesign blueprint (2026-09-29)

**Target:** the production Company OS agent harness, meaning the AgentChat loop and everything it touches. The loop is:

```
POST /api/company/companies/:id/agent-chat
  -> run_admitted_agent_chat_inner   (src/company_os/http_companies.rs)
  -> hsm_agent_transport::ProviderTurnExecutor
  -> hsm_agent_runtime::RuntimeSession
```

Also in scope: the tool registry (`src/tools`), the policy/approval layer, the provider codecs (`crates/hsm-agent-provider-http`), context management (`crates/hsm-agent-context`), the Console (`web/company-console`), `hsm-session-mux`, and the extension SDK/WASI host.

**Method:** six read-only evidence sweeps, then direct source verification of every P0 and most P1 claims by the reviewer. The sweeps covered:
1. State
2. Runtime and limits
3. Control plane
4. Inference
5. Tools and extensibility
6. Interface and the four stress cases

**Status of claims:**
- Nothing was built or run, and no test was executed.
- Claims marked **[verified]** were re-read at the cited line; the key ones were also checked at `HEAD`.
- Claims marked **UNVERIFIED** are inferences that were not confirmed.
- Line numbers prefixed `~` are approximate.

**Missing pieces, stated rather than invented:**
- The text of *The Harness Playbook* is not in this repository. The design principles below are taken from the review brief itself, not from the Playbook.
- The Zeron desktop fork (`external/company-os-desktop`, a separate git repo) was only sampled.

---

## 0. Verdict in one paragraph

This repository contains **two harnesses**.

**The first is not running.** `crates/hsm-agent-runtime/src/session_kernel/` is an omp²-shaped kernel. It has:
- a pure, replayable `SessionAggregate` with `replay`, `rewind` and `fork_at`;
- a `DirectorStack` for candidate-yield control;
- a `JobRegistry` with `KillRequested` states and bounded output;
- a `ProviderCapabilityRegistry` with explicit `Unknown` and precedence;
- a typed `Transcript` with invariant checks;
- one `SessionProjection` "consumed by every surface".

It has **zero production callers**. Its only adapter, `src/company_os/session_kernel.rs`, is called only by its own test **[verified]**.

**The second one runs.** It is a while-loop with an excellent effects write-ahead log bolted on. The Company OS side is serious systems software: a sealed guardrail contract, a claim-before-execute tool journal, `ReconciliationRequired` on ambiguity, a durable budget, leased background jobs, and process-group kill. The **session** is not. Three things show it:
- Turn N+1 is rebuilt from the last 20 text rows of a mutable chat table.
- The canonical route throws away its own typed event stream.
- Cancellation does not reach running tools.

In short, the effects are governed by construction, but the session state is held together by convention.

---

## 1. Design envelope and the four architecture tests

**Principle.** A harness design is only proven if it survives four cases:
- **Multiplexed:** many sessions share one workspace.
- **Remote driver:** another process drives the session with the same power as the local UI.
- **Spectator:** a late-joining read-only viewer sees identical state.
- **Factorio:** autonomous, long-running operation with hostile input.

If the design survives only the local interactive case, the architecture is a UI.

| Case | Verdict | Why |
|---|---|---|
| Multiplexed workspace | **PARTIAL** | See details below |
| Remote driver | **FAILS for chat** | See details below |
| Spectator | **PARTIAL** | See details below |
| Factorio | **PARTIAL, fails on injection and cancellation** | See details below |

**Multiplexed workspace — PARTIAL.**
- What holds:
  - Per-thread workspace root.
  - Per-thread `FOR UPDATE` claim (`agent_chat_queue.rs:~200-240`).
  - File leases with fence and generation (`agent_file_leases.rs`).
  - RLS tenant transactions.
- What breaks:
  - A process-global `ACTIVE_ROOT` fallback (`src/harness/thread_workspace.rs:65`).
  - Process-local steer and output registries.
  - One global 1024-slot lossy broadcast for all runtime events (`src/runtime_control.rs:602` **[verified]**).

**Remote driver — FAILS for chat.**
- The canonical Rust route is blocking request/response with a no-op observer (see S3), so a remote HTTP driver gets no deltas, no tool events and no sequence numbers.
- The content-safety tier and turn idempotency exist only in the Next.js path (`agent-chat-stream-server.ts`, `agent-chat-turn-idempotency.ts`). That makes the local UI **privileged**.
- The MCP server exposes steer, verify and `list_run_events`, but it has no chat tool and no attach tool.

**Spectator — PARTIAL.**
- `hsm-session-mux` is correct: scrollback is published before broadcast, attach is race-free, gaps are reported, and there is no producer backpressure.
- It is fed only by the coding-worker lane (`coding_worker_runtime.rs:~2962`).
- There is no `id:` sequence on the SSE wire (`run_steer.rs:~1223-1250`).
- It is single-process, and agent-chat runs cannot be attached.

**Factorio — PARTIAL, fails on injection and cancellation.**
- In place: budgets, sealed authority, default-deny, and job leases.
- Missing: no taint on tool output. Detached results are re-injected with **user** role (`executor.rs:1401` **[verified]**). Cancellation does not stop in-flight tools (R1). The repo's own `AUTHORITY_AND_AGENT_GOVERNANCE_REVIEW_2026-09-15.md` rates injection defence "UNPROVEN".

**Diagnosis.** The design was shaped by the local Console case. The parts that survive the other three cases (mux, the sealed contract, job leases) were each added for one lane and never generalised to the others.

---

## 2. Authoritative state

**Principle.** There is one source of truth: an append-only journal. Every session fact (messages, todos, jobs, subagents, tool state, counters, flags, extension state) is a fold of it. Rewind, fork, resume, replicate and inspect are all "replay to sequence N". Views and extensions are actors that emit intents; they never hold truth.

### Findings

**S1 — P0. The canonical fold is unwired [verified].**
- `SessionAggregate` (`session_kernel/aggregate.rs`), with `replay`, `rewind` (~:500) and `fork_at` (~:540), is never fed. Nothing in production constructs a `SessionEvent`.
- The kernel's module doc claims a host "can persist the `SessionEvent` values in its existing journal and rebuild the exact same `SessionSnapshot` for a Console, terminal, remote driver, or inspector". That capability is claimed but has no evidence behind it.
- *Redesign:* make `SessionEvent` the unit the production loop appends. Until then, mark the module `unwired` in its docs so nobody cites it as a property of the system.

**S2 — P0. Turn N+1 is a lossy projection of a mutable table [verified].**
- `http_companies.rs:5051-5066` does `SELECT role, content FROM chat_thread_messages ... LIMIT 20` and filters to `user` and `assistant` rows.
- The following exist only in the per-request `ContextManager` and die with the request:
  - tool calls and tool results
  - reasoning items
  - compaction installs
  - microcompaction `cleared_outputs`
- On any turn failure, `pending_transcript` is discarded as well (`executor.rs:~1005`). The effects from that turn's tools happened, but the next turn cannot see them.
- *Redesign:* journal every `TranscriptItem`, tool items included, and restore with `fold(journal)` instead of the 20-row query.

**S3 — P0. The route discards its own typed stream [verified at HEAD].**
- `http_companies.rs:5474`: `.run_turn_with_cancel(prompt, |_| Ok(()), tokio::time::sleep(timeout))`. `native_runtime_adapter.rs:~361,~394` does the same.
- `AgentEvent` (`hsm-agent-core/src/events.rs:47`) has `seq` and `protocol_version`. It is the one well-typed stream, and it is dropped.
- `events.rs` documents `context.compaction` as "the ledger's persistence source", but no `src/` code consumes it.
- *Redesign:* one observer that appends to the run journal. The trace, Console and mux become projections of it.

**S4 — P0. Cross-request resume is structurally impossible [verified].**
- Production always constructs `DurableTurnCursor::fresh()` (`http_companies.rs:5424`, `agent_transport_adapter.rs:1795`).
- Every request mints a new `run_id`, and `session_id = company-chat-{company}-{run}` (`detached_work.rs:~33`).
- The tool-cycle WAL is keyed by (session, turn), so its replay and reconcile logic (`agent_transport_adapter.rs:~480`) can only fire within one run.
- Only the CLI calls `from_last_allocated` (`hsm-agent-cli/src/lib.rs:534,777`).

**S5 — P1. Four or five session stores and four or five event vocabularies.**
- Session stores:
  - `chat_thread_messages` (production chat)
  - `dialogue_store.rs`: NDJSON with a complete `rewind_to`/`fork_to`/`materialize`, not used by chat
  - `coder_assistant/session.rs`: JSON, with its own `SessionEvent` enum
  - `harness/session_persist.rs`: appliance JSONL
  - `agent_core/checkpoint.rs`: in-memory
- Event vocabularies: `AgentEvent`, `CompletionEvent`/`RuntimeEventV2`, `SessionEvent`, `zeron_proto::AgentEvent`, and the private tool-cycle checkpoint records.

**S6 — P1. Two journals per run, deliberately not cross-folded.**
- The encrypted private `company_tool_cycle_checkpoints` holds dispatch intent, tool claims and results. It is documented as "not a replay source".
- `run_execution_events` is the public trace.
- Fork, rewind and replay read the public one; resume reads the private one. Neither holds user or assistant text: `CheckpointRecord::UserTurn { key }` carries no content (`resume.rs:~84`).

**S7 — P1. Lifecycle is CRUD plus change-data-capture, not event-sourced.**
- `20260809164000__run_lifecycle_event_sourcing.sql` states that the row is "the hot operational projection".
- The same holds for background jobs, extension state (CAS rows) and task snapshots.
- Replay is an admin repair lane, not the read path. That is a legitimate choice, but it means "event-sourced" is the wrong word, and rewind cannot be a fold.

**S8 — P1. Rewind, fork and replay are lineage records, not materialization.**
- `company-os-api/src/operator.rs:~365-383` marks all three `PreviewOnly`.
- `prepare_successor_fork` copies no transcript and no context state.

**S9 — P2. Process-global state that escapes the journal.**
- `LAST_BROWSER_SESSION` (`tools/browser_tools.rs:27`) crosses runs and tenants. It is opt-in only via `HSM_BROWSER_ALLOW_PROCESS_SESSION_REUSE` **[verified]**.
- A global `HashMap<String, Child>` of spawned processes (`coding_primitives_tools.rs:~51`).
- `init_task_state` has test-only callers **[verified]**, so `sandbox_decision()` returns `FullAccess` with "no task state initialized" (`registry.rs:~2131`). That is a dead authority.

**Controller vs actor: mostly clean.**
- No view owns session truth. Console `localStorage` holds preferences and drafts, and Zeron declares Loro "a viewport cache only".
- The failure is the inverse: because the server never publishes a foldable stream, every view *re-derives* truth locally (see §7).

### Minimal correct redesign

Build one table: `session_journal(session_id, seq, kind, payload, digest_prev)`. The loop appends `SessionEvent` at every state transition:
- transcript item
- tool claim and result
- job transition
- director push and pop
- compaction install
- approval requested, granted, expired

For encryption, give the private fields a per-field envelope inside the same journal, and expose the public trace as a projection **view**, not a second journal. Then:
- `chat_thread_messages`, `dialogue_store` and the mux scrollback become projections.
- Resume is `fold(journal) + DurableTurnCursor::from_last_allocated`.
- Fork is `fork_at(seq)`.

---

## 3. Runtime and execution model

**Principle.**
- The sandbox executes and never decides.
- Tool calls, subagents and background jobs are one abstraction: a cancellable stream with a central kill boundary and central limits on output, time and concurrency.
- Its lifecycle (started, progress, terminal) lives in the authoritative state.

### Findings

**R1 — P0. Cancellation does not reach in-flight work [verified].**
- The turn driver is fire-and-forget: `drop(self.handle.spawn(future))` (`hsm-agent-runtime/src/lib.rs:56`).
- With the detach host, which is always installed in production, each tool runs in `let mut handle = tokio::spawn(...)` (`executor.rs:1434`). When the turn is cancelled, the enclosing future is dropped. Dropping a tokio `JoinHandle` detaches the task rather than aborting it, so the tool keeps running, its result is never journaled, and `cancel_session` cannot see it.
- Chat runs never call `run_steer::register_with_cancel`; only `coding_worker_runtime.rs:2954` does. The operator Interrupt path (`runtime_control_http.rs:~1205`) therefore cannot reach a live chat turn.
- The route's only cancel source is the timeout future. If the handler is dropped on client disconnect (UNVERIFIED for this axum setup), the settle and release code never runs.

**R2 — P0/P1. Subagents are not in the cancellation tree.**
- Children are separate durable runs created through HTTP self-calls (`company_os_tools.rs:~3055-3130`).
- There is no cascade by `root_run_id`.
- `wait_timeout_s` is clamped to 1..900, but the registry deadline is 60s (`registry.rs:~1755`), so any wait longer than 60s is dropped while the child keeps running.

**R3 — P1. An ambiguous mutation is reported as an ordinary failure.**
- The registry knows a mutating-tool timeout is "unknown and cancellation is cooperative", and checkpoints `ambiguous_after_mutation_timeout` (`registry.rs:~3822-3917`).
- The production facade collapses this into `ToolExecution::error` (`agent_tools_facade.rs:~118-133`).
- The executor's reconciliation gate fires only on `Unknown`, and the loop guard allows two identical repeats. The model may therefore re-apply a mutation that already happened.

**R4 — P1. The tool WAL has no production recovery consumer.**
- Claim-before-execute is journaled correctly, but nothing in the chat lane lists claims that have no result.
- The only backstop is `reconcile_leaseless_running_runs`, which marks the run `cancelled` after 3600s or more (`agent_runs.rs:~39-52`).

**R5 — P1. Twelve distinct "run a thing" APIs.** Only two of them have a real kill boundary.
1. `hsm_agent_tools::Tool::execute`
2. Legacy `tools::Tool::execute` and `execute_with_context`
3. `ToolRegistry::execute`, `execute_all` and the batch executors
4. `execute_or_detach`
5. `run_owned_command` (has a kill boundary)
6. `run_in_docker` (has a kill boundary)
7. The `background_job` tool
8. The subagent HTTP-and-poll loop
9. Code mode
10. The MCP host
11. The vendor-CLI worker with `run_steer`
12. `harness::Scheduler`

**R6 — P1. Docker bash has no resource limits [verified].**
- `docker create` passes only `--name`, the network args, the `-v` mount, `-w` and the image (`src/harness/docker_bash.rs:120-152`).
- There is no `--memory`, `--pids-limit`, `--cpus`, `--cap-drop`, `--read-only` or `--user`.
- The image is `alpine` running as root. The exec capability for extensions uses the floating tag `alpine:latest`.

**R7 — P2. `ToolContext` is `{session_id, call_id}` only.**
- It carries no cancel token, deadline or output cap (`hsm-agent-tools/src/lib.rs:~251`).
- Limits are enforced by dropping the future plus per-tool constants.
- The full result is journaled before the spill, and the spill store has no size cap.

**R8 — P2. Fire-and-forget spawns on the agent path:**
- the turn driver
- the detach landing waiter (`detach.rs:~408`)
- the receipt retry task (`detached_work/durable.rs:~276`)
- the usage-event insert (`model_gateway.rs:~1034`)
- the `runtime_control` HTTP callback on every tool start and finish (`runtime_control.rs:~696`)

### What is right

- `run_owned_command` is real process supervision:
  - it creates a process group and sets `kill_on_drop`;
  - it SIGKILLs the whole group on timeout, cancel and exit;
  - it reaps within a 5s grace period;
  - it bounds output with a draining reader.
- Background jobs have a 90s lease and a 20s heartbeat, and orphans become `lost` and are never re-run.
- Ambiguous provider outcomes are typed `ReconciliationRequired` and are never retried blindly.

**Limits that do exist and are central:**

| Limit | Value |
|---|---|
| Model calls per turn | 32 |
| Tool calls per response | 64, executed sequentially |
| Prompt size | 1 MiB |
| Per-tool deadline | 60s |
| Loop guard | 3 identical calls, 2 repeated failures, cycles of 4 x 3 |
| Model-visible tools | 40 |
| Sealed run budget: requests | 32 |
| Sealed run budget: tool calls | 128 |
| Sealed run budget: tokens | 1M |
| Sealed run budget: subagents | 8 |
| Sealed run budget: recursion | 3 |
| Sealed run budget: spend | 2500 cents |
| Provider concurrency | 8 |

### Minimal correct redesign

Collapse the twelve APIs onto the kernel's `JobRegistry` state machine, which already has `Requested → Running → CancelRequested → KillRequested → Terminal` and `BoundedOutput`. Then:
1. Every tool call, background job and subagent becomes a `Job` with a `CancellationToken` passed in `ToolContext`.
2. Hold spawned handles in an abort-on-drop guard, and `select!` on the token inside `execute_or_detach`.
3. The route owns the turn's `TurnCancellation` and registers it with `run_steer`.
4. Subagent jobs are children of the parent job, so cancel cascades by construction.
5. A mutating-tool timeout maps to `Unknown`.
6. At run start, fold the WAL for dangling claims and emit a reconciliation receipt.

---

## 4. Control plane

**Principle.**
- Policy lives in the host, with one engine and one answer per candidate action.
- Settings and profiles are declared in-band, inherited by narrowing only, and journaled with the session.
- Model output is a *candidate* that a Director arbitrates before any effect.
- Plan mode, steering and loops are journaled director frames, not flags.

### Findings

**C1 — P1. About nine policy deciders on the tool path.**
1. The sealed contract at the transport (`executor.rs:~1123`).
2. The same contract rechecked in the registry (`registry.rs:~2806`).
3. The env/file firewall (`tool_permissions.rs`, `harness_gate.rs`).
4. The credential boundary.
5. Principal scope.
6. Approval composition (`registry.rs:~3173`).
7. SEB/certificate checks.
8. The reputation gate.
9. Five constant engines that each re-encode "deny unclassified mutation": deontic, `MemoryRuleEngine`, TinyContainer, purity, and a `tool_program` preflight whose executor always returns success.

The sealed contract (`guardrail_contract.rs`) is genuinely good: layered, narrowing-only for limits and providers, digest-verified, silence-means-deny, and wildcard grants rejected. The problem is that it is not the *only* authority.

**C2 — P1. A refusal kills the turn instead of informing the model [verified].**
- `executor.rs:1123-1147`: a non-executable decision emits a `blocked` event and then returns `Err(AgentError::Turn("tool policy {disposition}: ..."))`.
- A contract `Prompt` never reaches the registry approval ledger, so "prompt" means two different things.
- The route pins `bash`, `web_fetch` and `background_job` into the model-visible set (`http_companies.rs:~4543-4566`), while the default contract allows about 8 read-only tools. The model is shown tools that abort the run when called.

**C3 — P1. Approvals are not session events.**
- Company runs use `company_approval_requests`, which is mutated in place. Only grant, reject and consume write `governance_events`; request and expiry write nothing.
- "Pending" reaches the model as failed-tool-result text telling it to "retry the identical call". Nothing resumes the parked call.
- When no task-local gateway is active, `ApprovalService::from_env()` falls back to a JSON file (`harness/approval.rs`). Its `decide` writes a permanent `scope:"global"` rule, and `/api/approvals/decide` takes `actor` from the request body (`api/mod.rs:~722-731`). Whether that router is authenticated is UNVERIFIED.

**C4 — P1. Ambient authority fails open.**
- The contract recheck in the registry and the approval ledger both depend on a tokio task-local. `active_tool_policy_decision` returns `None` when unscoped (`model_gateway.rs:~175`).
- An unscoped registry call therefore loses the contract check and falls back to file approvals.

**C5 — P1. Policy is out-of-band and mutable at runtime.**
- About 70 `env::var` sites sit in hot-path modules (`src/harness` alone has 42), read live through `config_value`.
- The model-callable `env` tool does `std::env::set_var` on the **host process** (`src/tools/system_tools.rs:117` **[verified]**). It is approval-gated, but one granted call can flip `HSM_TOOL_ALLOW`, `HSM_DOCKER_BASH` and the other knobs process-wide, for every tenant.
- Good contrast: the transport and runtime crates read env zero times.

**C6 — P1. No Director in production.**
- The loop is: model tool call, loop guard, policy, `tool_journal.admit`, execute.
- `session_kernel/director.rs` ("candidate-yield decisions", a replayable continuation stack) is unwired.

**C7 — P2. Inheritance is shallow, and tool grants can widen.**
- The layers are deployment, company, task, and run (provider only). There is no agent layer, and model choice is one company-wide row.
- Tool policy merges with `or_insert` plus max, so a company or task layer can *add* an `Allow` that is not in the baseline (`effective_guardrails.rs:~118-130`).
- A `"*": deny` entry is accepted but never consulted. That is harmless, because a missing tool is already denied (`effective_guardrails.rs:349` **[verified]**), but it is misleading.

**C8 — P2. Plan mode does not exist. Steer is `Mutex<HashMap<run_id, Sender>>` and reaches vendor-CLI workers only. Ralph is a pure step function driven by locals in a labelled loop inside `http_worker.rs`.**
- The Ralph verdict is parsed from the last free-text line.
- Only `BLOCKED` is journaled.
- The reviewer's workspace root is the host `current_dir()`.

**C9 — P2. Five prompt assemblies, and AgentChat is outside the governed prompt program.**
- The five assemblies:
  - the AgentChat constant (`prompt_prefix.rs:20`)
  - the `/v1/chat/completions` governed compile
  - `protected_worker_prompt`
  - the Ralph reviewer prompt
  - `governed_prompt.rs` itself, the compiler behind the second and third
- The AgentChat prompt receipt digests only the prompt and history. It excludes the system prompt and the tool surface.
- Email rules ("never claim a send without a delivery receipt") are prompt-only as far as the sweep read.

### Minimal correct redesign

**One arbiter.** Wire `DirectorStack` as the single seam between "model proposed N tool calls" and "effects admitted". It consults exactly two authorities:
- the sealed contract (allow/deny);
- the approval ledger (prompt).

A decision is a journaled `DirectorEvent`. Its outcomes are:
- **Deny** becomes a tool result the model sees.
- **Prompt** parks a continuation frame; a grant resumes it.
- **Allow** admits the call.

**In-band config.** Snapshot every policy-relevant env var into the sealed contract at admission, and delete the `env set` tool. Make the gateway a required field in Company builds instead of `Option`, and compile the JSON approval path out of them.

---

## 5. Inference layer

**Principle.**
- Provider and model quirks are *data*: one capability table with explicit precedence and an explicit `unknown`.
- Codecs consult it before encoding, and forced tool choice, sampling and budgets derive from it.
- Malformed output gets structured corrective inference.
- Compaction is scheduled, deterministic and journaled.
- Harness-internal judgments use small local models with fallbacks.

### Findings

**I1 — P1. There is no capability policy, and quirks are string matching.**
- `ProviderCapabilityRegistry` (`session_kernel/capability.rs`, including `tool_choice_plan()`) is exactly right and never populated.
- Codecs always send `tools`, and there is no `tool_choice` anywhere in provider-http or transport **[verified]**.
- About 30 `model.contains/starts_with("<vendor>")` sites plus about 20 `match provider {"openai" => …}` arms. The worst:
  - `company_os/agents.rs:~542`: `model.contains("o1") || model.contains("o3")` gates temperature mode.
  - `llm/client.rs:~1121` infers the context window from substrings.
  - `llm/client.rs:~1948` silently swaps to `qwen3.5:4b` for ungoverned callers.
- The copies are already drifting: `"x-ai/"` in `ollama_client.rs:~390` vs `"xai/"` in `llm/client.rs:~1954`.
- For an unknown model the default is a silent guess. Only governed runs fail closed.

**I2 — P1. Truncation and overflow are invisible [verified].**
- No `stop_reason` or `finish_reason` handling exists in provider-http or transport outside a test fixture, so a `max_tokens` cut-off is committed as a complete message.
- There is no context-overflow handler: overflow becomes `ProviderRejected`, then a turn error, then the turn is lost (see S2).

**I3 — P1. Budgets are global constants.**
- Anthropic `max_tokens` is fixed at 4096 (`anthropic.rs:48` **[verified]**), and no `thinking` block is ever requested.
- Responses `reasoning_effort` is fixed at `"low"`.
- The window is a global 272k and is not derived from the model.
- Token accounting is bytes/4 over serialized JSON (`estimate.rs:~27`). The first-call estimate excludes the system prompt and tool schemas.
- `src/llm/tokenizer.rs` is a hash-of-words placeholder.

**I4 — P1. The in-flight turn is outside the compaction budget.**
- Compaction touches committed history only, and pending items are "never rewritten".
- `plan_compaction` needs more than N user-turn boundaries.
- One long agentic prompt (up to 32 model calls) therefore cannot compact. Its growth is bounded only by spill previews.

**I5 — P1. Nondeterministic request bytes [verified].**
- `DeferredCatalog.active` is a `HashSet` (`tool_search.rs:218`), and `available_definitions()` iterates it unsorted into the request (`executor.rs:735`).
- The tool order changes between processes. That defeats the "fixed prefix" cache intent stated in `http_companies.rs`, and it makes the `model.request.encoded` digest unreproducible on replay.

**I6 — P1. Corrective inference is partial.**
- Done well: bad argument JSON becomes a model-visible tool error.
- Gaps:
  - No JSON-Schema validation of arguments.
  - Wire-malformed calls go to `Ambiguous` and fail closed instead of being re-asked.
  - Policy refusals abort the turn (C2).
  - `anthropic.rs:~134` stores unparsable arguments as `Value::String`, which is likely rejected on replay (UNVERIFIED).

**I7 — P2. Other issues:**
- The judge fallback reports `confidence: 1.0`.
- Ungoverned failover can change model with no parity check.
- `ReconcileOnly` recovery means a mid-stream disconnect always kills the turn. That is safe but costs availability.

### What is right

- **Compaction is scheduled and principled:**
  - a 90% soft threshold, a cost-aware plan at the commit boundary, and a forced compaction at the hard limit;
  - a deferred lane (plan, observe K steps, validate deterministically, repair once, LCM gate, install) with a `CompactionReceipt`;
  - microcompaction that is reversible via `restore_cleared`;
  - a zero-model-call extractive summarizer, so the result is replayable.
- The retry gate is keyed on `BoundaryOutcome × RecoveryCapability`, and the idempotency key is reused across retries. Tools never double-execute on retry, because retries happen before any tool runs.
- The executor refuses to run without a durable tool journal when tools are registered (`executor.rs:~836`). That is correctness by construction.
- Model governance fails closed on `model_source` and the dataset hash.
- Local models are used sparingly and deterministically: an extractive summarizer, heuristic routing, and an OpenJEV judge.

### Minimal correct redesign

1. Populate the capability registry from a checked-in table.
2. Every codec `encode` takes a `CapabilityResolution`, and a governed run refuses on `Unknown`.
3. Delete the string-matching sites.
4. Map `finish_reason=length` and `stop_reason=max_tokens` to a typed `Truncated` outcome.
5. On a context rejection, force a compaction over the pending tail and retry once.
6. Use a `BTreeSet` for activated tools and journal activations.

---

## 6. Tool surface

**Principle.**
- Tools are model-facing *protocols* with an intent and a version.
- The schema tax is paid once, through a stable discovery surface for the long tail.
- Builtins are deep:
  - `Read` materializes any resource.
  - `Bash` is a policy-aware command language.
  - `Edit` proves that the model edited what it read.
- Tools take the session's cancellation and emit journal events rather than mutating the world directly.

### Findings

**T1 — P1. Builtin schemas lie about their types [verified].**
- `object_schema()` (`src/tools/mod.rs:996`) emits `"type":"string"` for every property. About 70 tools use it, including `read` and `bash`.
- `read` then parses `offset` and `limit` with `.as_u64()` and silently falls back to defaults.
- `bash` declares `argv` as a string but requires an array.
- There is no registry-level validation.
- A `#[tool]` macro with schemars generation exists but is used only in a test.

**T2 — P1. The agent-chat Edit is weak [verified].**
- `file_tools.rs:430-437`: `contains(old_string)`, then `replacen(old, new, 1)`. There is no uniqueness check.
- The whole-file digest CAS proves the file is unchanged since the read. It does not prove the model targeted the intended occurrence.
- The hashline-anchored, lease-fenced edit exists only on the RLM/executor worker lane.

**T3 — P1. Bash is contained, but the parsed command does not drive policy.**
- A tree-sitter `shell_effect::classify` exists, but on this path it only annotates the receipt.
- `canonical_tool_effect("bash")` is always `code_execution`, so `ls` and `rm -rf` get the same effect class.
- `bash_policy` defaults to `Permissive`.

**T4 — P2. Tool metadata lives in name-keyed tables, not on the tool.**
- The tables: `canonical_tool_effect`, `canonical_tool_permissions`, `required_principal_scope_for_tool`, and the filesystem-target table.
- The version is the literal `"1"` for all but 3 tools.
- Adding one `company_*` tool touches 5 to 7 places across two languages.
- Four `Tool` traits and four effect vocabularies exist.
- The TS MCP server hand-writes 76 zod schemas. It also lists tools that do not exist in Rust: `company_search_memory` and `company_get_task`.

**T5 — P2. Deferred discovery is the default and good, but it is not universal.**
- On agent-chat the model starts with `tool_search`, up to 37 activations, and a 40-tool compile-time cap. `company_tool_discover`/`describe`/`call` provides a genuine dyn-style surface for the long tail.
- The worker path (24 tools) and the MCP server (76 flat tools) do not use it.
- Activations are in-memory and not journaled.

**T6 — P2. `read` is a UTF-8 text reader, not a resource materializer.**
- There is no PDF support, and a large file returns an error instead of a ranged read.
- A second reader, `read_file`, emits no read receipt, so its output cannot feed `edit`.
- `company_papercut` exists but is not pinned for agent-chat. There is no AutoQA or bug-report path.

**T7 — P2. Tools cannot cooperate with cancellation (see R7).** Otherwise, tool interaction with state is good:
- `company_*` tools are HTTP clients of admission-gated routes.
- File writes use digest CAS, a `PublicationGuard`, atomic write and a post-publish check.

### Minimal correct redesign

`ToolDescriptor` gains *required* fields:
- `effect`, `permissions`, `scope`, `version`
- `schema`, generated from the argument struct via schemars

Then:
- The registry validates arguments against the schema before dispatch.
- The name tables are deleted, and a test fails if any registered tool is unclassified.
- The MCP and TS surfaces are generated from a descriptor export.
- `bash` effect = `classify(argv)`: read-only commands are admitted, while mutating or unknown commands are prompted or denied.
- `edit` refuses unless the match count is exactly 1, and is routed through `governed_edit`.

---

## 7. Interface and presentation

**Principle.**
- Views are pure folds of one server stream with a sequence cursor.
- The transcript is a typed block protocol generated from the kernel's types.
- Presentation policy is owned in one place.
- Concurrent streaming output goes through bounded slots.
- Verification is a first-class block, not prose.

### Findings

**V1 — P0. There is no foldable stream to project (S3).** The canonical route returns one JSON blob.

**V2 — P1. The Console is a 3,354-line accumulator.**
- `WorkspaceRightRail.tsx` has about 50 `useState` hooks, a client-invented `timelineSeqRef`, and silent `.slice(0, 24)` and `.slice(-140)` caps.
- Dedup uses a key built from `ts_ms:call_id:type:message`.
- On reconnect it polls every 2s and deduplicates on the first 40 characters of the text. Partial text, tool events and approvals from mid-turn are lost.

**V3 — P1. The global runtime feed is tenant-unscoped [verified endpoint shape].**
- `stream_runtime_events` (`http_ops.rs:4944`) takes no company, run or principal. It only sits behind transport bearer auth, whose own docs say it "does not bind the read to a company principal".
- Tenancy filtering happens in TypeScript via `taskKey.includes(scope.taskId)`, and events without a task key go to everyone.
- A lagged receiver gets an anonymous `"lagged"` event with no sequence.
- **Severity is P0 if the bearer is shared across tenants.** That was UNVERIFIED.

**V4 — P1. The transcript has three loose item kinds (`note | tool | status`) plus regex parsing.**
- Examples of the parsing:
  - `isLikelyCompanionNarration` matches literal phrases.
  - `WorkspaceRuntimeToolEvent` carries five aliases for the same payload field.
- No Rust→TS codegen exists.
- The desktop's `zeron_proto` is a proper tagged enum, but it is a third hand-written schema.

**V5 — P1. A second LLM narrates in the transcript.**
- `workerCompanionSystemPrompt` (`agent-chat-stream-server.ts:~969`) makes a *different* model "acknowledge the request, outline reasoning" while the worker runs.
- The transcript therefore contains text that no agent in the run produced.

**V6 — P1. Presentation and safety policy are triplicated.**
- The copies: TS (`chat-safety-policy.ts`), Rust (`redact_text`) and Zeron (`sanitize_tool_call`).
- The content-safety classifier and turn idempotency exist only in Next.js. A direct `/agent-chat` caller skips both (see §1 Remote driver).

**V7 — P2. Other issues:**
- `stream_task_events` replays from sequence 0 on every connection, has no principal check, and swallows errors.
- The runs page polls every 20s.
- The trace SSE resets its sequence on each connection. It uses snapshot-then-delta, so it is correct, but it carries metadata only.

### What is right

- `hsm-session-mux` meets the spectator contract for its lane.
- The `hsm.company_os.result.v1` envelope carries evidence references with `event_seq`, a verification state and a cursor.
- Verification is first-class in the UI: `VerifiedRunExplorer`, `RunStoryInspector`, and `verified_worker_completion` vs `worker_rejected_unverified`.

### Minimal correct redesign

1. Serve `GET /runs/:id/events?after_seq=` as SSE, with `id:` = seq and `Last-Event-ID` resume, under `require_company_read_principal`, from the session journal (§2).
2. Generate the TS `SessionEvent` and block types from Rust.
3. Make the Console a reducer over that stream.
4. The mux becomes the live tail of the same journal for every lane.
5. Move safety and idempotency behind the Rust route.
6. Delete the narrator, or render it as a labelled non-agent block.

---

## 8. Stack and extensibility

**Principle.**
- Extensions get typed, explicitly granted capabilities.
- They cannot hold truth outside the journal, cannot intercept inference unjournaled, and cannot spawn ambient processes.
- "Easy to extend" must hold under all four tests.

**Diagnosis. The extension boundary is the best-designed seam in the system.**
- The SDK is lifecycle-only, with no prompt or hook API.
- Manifests declare capabilities, each with an `EffectClass`, an idempotency flag and a verification flag.
- Grants are generation-fenced and receipted.
- Host requests are typed and deny-by-default.
- Extension state is CAS-with-receipt in the same transaction.
- The WASI guest imports only `StateGet` and runs under fuel, memory and wall-time limits.
- MCP children start from `env_clear()`.

**Findings.**

**E1 — P2.**
- Lifecycle sessions and cancellation maps (`extension_transport.rs`) are process-local. Restart reconciliation is UNVERIFIED.
- `wasi-plugins` is not in `full`.
- The plugin ring is compile-time feature gating.
- The SDK-only reference plugin is not done.

**E2 — P1. Complexity is externalised, but onto *core contributors*, not extension authors.** See T4 for the evidence: 5 to 7 touch points per tool across two languages, four Tool traits, twelve run APIs, and five prompt assemblies. The DB tool-catalog path (`openapi` / `mcp` / `custom` source kinds) is the cheap extension route, and it is the right one.

**Language and ownership.**
- Rust owns tools, policy and the journal. That is correct.
- TS owns three things it should not: the MCP schemas, the chat safety and idempotency policy, and intent regexes.
- The Next.js server is a second control plane (§7 V6).

---

## 9. Observability, limits and failure modes

| Failure | Current behaviour | Severity |
|---|---|---|
| Context overflow | Provider rejection, then turn error; turn lost; pending transcript discarded | P1 |
| Output truncated at `max_tokens` | Committed as a complete message | P1 |
| Tool failure | Model-visible error; retry of read-only tools only (`HSM_TOOL_RETRY_MAX`, default 0) | OK |
| Mutating tool timeout | Plain error; model may retry the mutation (R3) | P1 |
| Model calls unknown tool | Failed result returned to the model; unknown names fail closed | OK |
| Model calls a tool that is visible but not allowed by the contract | **Whole turn aborted** (C2) | P1 |
| Infinite loop | `ToolLoopGuard` (canonical-args fingerprint, cycles) plus 32 calls/turn plus sealed budget | OK |
| Hostile tool output | Verbatim into context; detached results arrive as **user** role; no trust label | P1 |
| Crash mid-tool | Claim journaled, never reconciled; run reaped as `cancelled` after ≥1h | P1 |
| Client disconnect or operator interrupt | Driver and spawned tools continue (R1) | P0 |
| Spend | Charged durably before the provider call, under a per-tree advisory lock | OK |

**Observability.** Traces exist, and the trace SSE projects metadata only, never prompts. The richest telemetry (`AgentEvent`) is discarded by the canonical route (S3), and `run_execution_events` is fed by a separate side channel (`http_worker.rs:~3218`). There are two telemetry paths, and the typed one is dropped.

---

## 10. Philosophy check

**Does the harness own unavoidable complexity? Split verdict.**
- **Effects:** yes, by construction:
  - the executor refuses to run without a tool journal;
  - unknown tools fail closed;
  - budgets are sealed and charged in the database;
  - ambiguity becomes `ReconciliationRequired`;
  - approvals bind the descriptor hash;
  - subagent grants bind the parent's contract digest.
- **The session:** no. Replayability, resume, cancellation, the spectator view and remote parity are all pushed onto each lane and each view. Each lane re-solves them partially (the mux for coding workers, `dialogue_store` for the coder assistant, NDJSON accumulation in the Console).

**Is correctness architectural or conventional?** It is architectural at the effect boundary and conventional everywhere above it. The strongest evidence is S1. The architecture that *would* make session correctness a property of construction has already been written, reviewed and tested, and it sits beside the loop instead of underneath it.

**Game-engine analogy:**

| Engine concept | Status here |
|---|---|
| Authoritative world | The Postgres ledger for tenancy and effects: yes. The session world: no. |
| Journaled changes | Effects: yes. Transcript: no. |
| Untrusted actions | Tool admission: yes. Tool *output*: no. |
| Replication | Only the mux, for one lane. |
| Scheduling | Twelve APIs, no common tick. |
| Protocol adaptation | Codecs exist; the capability table is unwired. |
| Real-time interface | Poll plus client-side accumulation. |

---

## 11. Prioritised changes (highest leverage first)

Each item removes a class of bugs rather than one instance.

1. **Make `SessionEvent` the production journal (S1–S4, V1).**
   - Replace the `|_| Ok(())` observer at `http_companies.rs:5474` with an appender to one session journal.
   - Restore turn N+1 by folding that journal instead of `chat_thread_messages LIMIT 20`.
   - Use `DurableTurnCursor::from_last_allocated` and a stable session id per thread.
   - Retire `dialogue_store`, `coder_assistant::session`, `session_persist` and `agent_core::checkpoint`, or re-express them as projections.
   - This one change unblocks rewind, fork and resume as folds, gives the spectator and remote driver parity, and makes the Console a reducer.
2. **One cancellation tree (R1–R3, R5).**
   - Put a `CancellationToken` in `ToolContext`.
   - Use abort-on-drop for the `tokio::spawn` at `executor.rs:1434` and for the driver spawn at `runtime/lib.rs:56`.
   - Register chat runs with `run_steer`, and cascade cancel to subagents by `root_run_id`.
   - Converge tool, job and subagent onto the kernel's `JobRegistry` states.
   - Map mutating timeouts to `Unknown`.
3. **Refusals are data, through one arbiter (C1–C3, C6).**
   - Wire `DirectorStack`.
   - Deny becomes a model-visible result, Prompt becomes a parked frame backed by the approval ledger, and requested and expired approvals become journaled events.
   - Advertise only tools the sealed contract allows.
4. **Close the tenancy and privilege leaks (V3, V6, C4, C5).**
   - Scope `stream_runtime_events` by company principal and run.
   - Make the gateway mandatory in Company builds and compile out the JSON approval path.
   - Remove the `env set` tool, and snapshot policy env into the sealed contract.
   - Move chat safety and idempotency behind the Rust route.
5. **Wire the capability registry (I1–I3, I5).**
   - Codecs resolve capabilities before encoding.
   - Handle `finish_reason` and `stop_reason`, and add a forced-compaction-and-retry path for context overflow.
   - Derive `max_tokens` and the window from the model.
   - Use a `BTreeSet` for tool activation.
   - Delete the string-matching sites.
6. **Tool descriptors become the contract (T1–T4).**
   - Generate schemas via schemars and validate at the registry.
   - Require `effect`, `permissions`, `scope` and `version` on the descriptor, and delete the name tables.
   - Generate the MCP/TS definitions from the descriptors.
   - Make the bash effect come from `classify()`.
   - Make `edit` require exactly one match.
7. **Trust labels on observations (R-Factorio).**
   - Every tool result and landed result carries a provenance and trust tag.
   - Landed results use the tool role, not the user role.
   - Effects taken after untrusted input in the same turn require approval.
8. **Contain the container (R6).** Add `--memory`, `--pids-limit`, `--cpus`, `--cap-drop ALL`, `--read-only` and a non-root `--user`, and pin images by digest.

Items 1 to 3 are the omp → omp² step: the kernel already exists, so the work is plumbing plus deletion, not new design. Items 4 and 8 are security fixes that are independent of the redesign and should not wait for it.

---

## Appendix: verified evidence index

| Claim | Location |
|---|---|
| Kernel adapter has no callers | `rg "session_kernel::" src` shows only `src/company_os/session_kernel.rs` |
| No-op observer, present at HEAD | `src/company_os/http_companies.rs:5474` |
| 20-row text-only history | `src/company_os/http_companies.rs:5051-5066` |
| Fresh cursor in production | `src/company_os/http_companies.rs:5424`, `src/company_os/agent_transport_adapter.rs:1795` |
| Fire-and-forget driver | `crates/hsm-agent-runtime/src/lib.rs:56` |
| Spawned tool handle | `crates/hsm-agent-transport/src/executor.rs:1434` |
| Policy refusal becomes turn error | `crates/hsm-agent-transport/src/executor.rs:1123-1147` |
| Detached result pushed as user role | `crates/hsm-agent-transport/src/executor.rs:1401` |
| Unsorted tool activation | `crates/hsm-agent-tools/src/tool_search.rs:218,337-343`, consumed at `crates/hsm-agent-transport/src/executor.rs:735` |
| Global broadcast, unscoped SSE | `src/runtime_control.rs:602`, `src/company_os/http_ops.rs:4944` |
| All-string schemas | `src/tools/mod.rs:996-1007` |
| First-match edit | `src/tools/file_tools.rs:430-437` |
| Host env mutation | `src/tools/system_tools.rs:117` |
| Docker args | `src/harness/docker_bash.rs:120-152` |
| No stop/finish reason handling | `rg "stop_reason\|finish_reason" crates/hsm-agent-provider-http crates/hsm-agent-transport` shows only a test fixture |
| No `tool_choice` | `rg tool_choice` over the same crates returns nothing |
| Fixed `max_tokens` | `crates/hsm-agent-provider-http/src/anthropic.rs:48` |
| Missing tool denied by contract | `src/company_os/effective_guardrails.rs:349` |
| Browser session reuse is opt-in | `src/tools/browser_tools.rs:57` (`HSM_BROWSER_ALLOW_PROCESS_SESSION_REUSE`) |
| `init_task_state` test-only | `rg init_task_state src` shows `registry.rs` definitions and tests only |
