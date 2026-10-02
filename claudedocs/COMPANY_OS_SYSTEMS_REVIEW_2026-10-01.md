# Company OS systems review: research-grounded postmortem at HEAD c8ca7073 (2026-10-01)

**Scope.** This is the third run of this brief, after 09-29 and 09-30. It covers both briefs together: the harness brief (10 sections) folds into the company brief (12 sections), and each heading names the harness section it absorbs. HEAD has not moved since the 09-30 delta. This run adds two things:
1. A literature layer: Can Bölük's *Harness Playbook* (2026-09-02), the xAI/Grok incidents and systems, MUSE, and about 60 papers from 2024–2026 on memory, compaction, multi-agent organization, injection defense, oversight, budgets and replay.
2. A mechanism-by-mechanism mapping of that literature onto the code.

**Method.**
- 3 web-research sweeps (sonnet).
- 2 read-only code sweeps (sonnet, Explore type, reading `git show HEAD:` only).
- I personally verified every P0 and every load-bearing research citation:
  - the Playbook (author, date, the four envelope cases, the "state must be derivable from the events alone" claim, Directors, Elastic Speculative Slots, `dyn`, KDL rules);
  - Governance Decay, arXiv 2606.22528;
  - the fork-safety paper, arXiv 2608.22928.
- The `git status` hash was identical before and after the sweeps, so nothing was written to the tree.
- Nothing was built or run. Disk was 3.4 GiB free, which is not enough for the root test link.

**Evidence labels.**
- `HEAD file:line` means verified in committed code.
- "doc" means I read it in `docs/company-os/` and did not confirm it in code.
- Research items carry an arXiv ID or URL. Many of the 2026 preprints come from single teams and are unreplicated; treat them as directional, not settled.

Prior reports, cited as `[09-29]`, `[09-30]`, `[H-09-30]` and `[REPO-09-30]`, hold the details that have not changed. This report does not repeat them.

---

## 0. Verdict

Company OS has a real systems core, and the literature agrees with most of its instincts:
- claim-before-execute effects;
- event-sourced memory with quarantine;
- prompt-digest receipts;
- eval- and human-gated skill promotion;
- a run-tree USD ceiling checked inside the admission transaction.

Several of these are stricter than the published systems they resemble. MUSE promotes memory with no human gate, and xAI shipped prompt edits with no review. This repository does neither.

The company is still not one world. **Every P0 at HEAD is an invariant implemented twice, and the second implementation is the open one:**

| Invariant | Rigorous implementation | Open second implementation |
|---|---|---|
| A human decides external effects | gateway outbox (`gateway.rs` `admit_approval_tx`) | `tool-call-approvals/decision`: any `company_os:tools` principal decides |
| External sends need approval | registry gate on `ExternalMutation` | catalog wrapper classed `database_mutation` |
| Autonomy is granted by humans | owner/admin delegation that narrows by trigger | HITL learning flips to Allow after 3 self-recorded overrides |
| Prompt changes are reviewed | overlay route with digest plus distinct verifier | any note whose `meta.kind=="harness_overlay"` renders as an unfenced overlay; unpromoted overlays render too |
| Stop means stop | native worker heartbeat | AgentChat reads neither the company kill switch nor `cancel_requested_at` |

The literature names these exact failure classes:
- **xAI's May 2025 @grok incident** was an unreviewed system-prompt edit that went live, after the "code review process was circumvented". That is P0-4.
- **Project Vend** shows a shop agent being talked into discounts; its phase-2 same-model "CEO" approved leniently by 8:1. **Vending-Bench** documents meltdown loops. Together these are P0-1, P0-3 and the off-by-default reviewer.
- **The Bureaucracy of Speed** (arXiv 2603.09875) shows that a 60-second revocation lag lets an agent make thousands of unauthorized calls. The kill switch has the same shape (P0-5).
- **Willison's lethal trifecta** and **CaMeL** (arXiv 2503.18813) apply to an email-reading, CRM-reading agent that can send. In that agent the only barrier is the approval gate, and P0-1 and P0-2 leave that gate open.

None of these P0s needs new design. Each one is fixed by deleting the second implementation.

---

## R. Research layer: what the literature says, and where this codebase stands

**Legend.** ✅ wired at HEAD · ◐ partial or unwired · ✗ absent.

### R.1 Harness architecture (Playbook, omp², industry)

**Authoritative journal: "state must be derivable from the events alone."** (Playbook. Its audit found 17 of 78 Pi examples hold state and only 2 do it correctly.)
- Status: ◐.
- What exists:
  - `session_kernel` (SessionAggregate replay, rewind and fork, DirectorStack, JobRegistry, ProviderCapabilityRegistry) is complete and has **0 prod callers**. Its only consumer is `src/company_os/session_kernel.rs`, and only from its `#[cfg(test)]`.
  - Memory is journal-derived (`company_memory_entry_events`).
- What is missing:
  - Chat history is `LIMIT 20` rows of user and assistant text only (`http_companies.rs:5051-5063`).
  - The task journal is trigger-derived from a mutable row [09-29].

**Controller/actor separation, with sandboxes executing bounded RPC.** (Playbook)
- Status: ◐.
- The host owns policy and the guardrail contract is sealed.
- But the transport has two implementations. Prod `HttpChatService` sends no `max_tokens` or `tool_choice` (`agent_transport_adapter.rs:867-884`) and detects only `length` (`:1174`) [H-09-30].

**Directors and yields: a stack of loop-control objects (Pass/Continue/Yield/Push/Done/Fail); plan mode as a Director.** (Playbook)
- Status: ◐. `DirectorStack` exists in `session_kernel` and is unwired.
- Prod loop control is the executor's ad-hoc guards plus Ralph.

**Model quirks as a declarative, compiler-checked rulebook (KDL; it replaced 880+ lines of branching).** (Playbook)
- Status: ◐. `ProviderCapabilityRegistry` is unwired, and quirks are handled by sniffing at about 10 sites [09-30].

**Edit and tool formats measured per model.** (Hashline: Grok Code Fast 1 went from 6.7% to 68.3% with no model change; stencil.so/blog/the-harness-problem)
- Status: ✗. No per-model format selection or format benchmark exists in the company lane.

**`dyn` discovery: a small permanent roster of about 5 core tools; the long tail behind one discovery tool.** (Playbook; omp² PHILOSOPHY.md "zero schema slots")
- Status: ◐. A catalog plus `company_tool_call` exists, which is the right shape. The wrapper is where effect class is lost (P0-2).

**Stable prefix and append-only context; mask tools rather than remove them.** (Manus: cached tokens are about 10x cheaper)
- Status: ◐. Tool order was stabilized (merged via 190c7524).
- The ContextManager compacts and microcompacts, which breaks the cache prefix by design. Its cost gate (`effective_guardrails.rs` `CostAwareCompactionPolicy`) prices that trade, which is good.

**Durable execution: the loop is deterministic code and LLM/tool results are recorded activities.** (Temporal + OpenAI Agents SDK)
- Status: ◐.
- Provider request and response bodies are already persisted, encrypted, in `company_tool_cycle_checkpoints` (`provider_request_start`, `provider_dispatch_intent`, `provider_accepted_response`; written by `RunScopeDispatchJournal`, `agent_transport_adapter.rs:304`). They are used only for crash recovery.
- `ReplayProvider` (`crates/hsm-agent-transport/src/replay.rs`) is used only by `hsm_agent --replay` and by tests.
- **These two halves have never been connected.**

**OTel GenAI spans (`invoke_agent`, `execute_tool`, `plan`; content opt-in).** (open-telemetry/semantic-conventions-genai)
- Status: ◐. `otel_projection.rs` emits the right span names but is feature-gated behind `otlp-telemetry` and off by default.

**Prompts as reviewed, versioned, published config, with an on-call and a kill switch.** (xAI post-mortem, May 2025; github.com/xai-org/grok-prompts)
- Status: ✅/✗.
- ✅ The AgentChat system prompt is a compiled literal (`prompt_prefix.rs`), so git review governs it.
- ✅ Effective-prompt SHA-256 receipts are recorded per run (`prompt_receipts.rs:119-208`; worker `http_worker.rs:4955`). That is stronger than xAI had.
- ✗ The overlay plane bypasses all of this (P0-4).

**Grok 4 Heavy / Grok Build: independent parallel agents compare notes, not majority vote; up to 8 subagents in worktrees.**
- Status: ◐. `run_fork` has a gate-selected winner and a branch ledger, but it schedules nothing itself.

**Macrohard.**
- There is nothing to compare. Only Musk's concept statements exist, with no published architecture. Do not cite it as a reference design.

### R.2 Memory, experience and context (MUSE and successors)

**MUSE (arXiv 2510.08002).**
- Mechanism: strategic memory always in the prompt, procedural SOPs loaded index-only and fetched on demand, tool hints injected with observations, and a separate Reflect agent that re-verifies against the environment before memorizing.
- Result: 51.78% on TheAgentCompany with Gemini-2.5-Flash.
- It has **no human gate** on what gets memorized.
- Status here: ✅ for promotion. Trace → `trace_skill_promotions` (inert) → exact re-run → `company_eval_runs` with matching body digest → distinct owner/admin verifier (`trace_skill_promotion.rs:1261-1334`, `:984-999`). This is stricter than MUSE.
- ◐ Load-cost tiering: there is no "index-only SOP" path. Promoted skills render inline (`worker_skill_prompt.rs:152`).

**ReasoningBank (2509.25140): failure-derived memory as a first-class item; judge-gated.**
- Status: ✅. The failure-path auto-proposer is default-on (`env_flags.rs:32-34`, reconciler at `http_ops.rs:2881`).

**SkillsBench (2602.12670) and SkillBoost (2607.26643): curated skills help about 16 pp; promote only if a paired with/without evaluation shows no regression.**
- Status: ◐. Verify requires an eval row matching the body digest, but **not a paired ablation against the no-skill baseline**. This needs validation.
- The self-improvement replay gate "does not execute the candidate patch" (doc, `SELF_IMPROVEMENT_CLOSED_LOOP.md`), so it is not counterfactual.

**DGM (2505.22954) and Reflected-trust (2609.17817): self-improvers hack visible checkers, and a poisoned eval set evolves insecure code.**
- Status: ◐. The verifier is a distinct principal.
- Nothing marks the eval datasets themselves as a supply-chain asset: no dataset digest pinning or write-scope isolation from agents. This needs validation.

**Experience-following (2505.16067): outcome-based eviction gives about +10%.**
- Status: ◐. `effectiveness_sweep` → `rollback_ineffective_patch` (`self_improvement.rs:3236`, `:3347`) exists.
- It **deletes** the skill row rather than superseding it, and there is no "restore version N" endpoint, even though `company_skill_versions` and `company_skill_bodies` retain everything.

**Zep/Graphiti (2501.13956): bitemporal facts; invalidate, never overwrite.**
- Status: ◐. `valid_from`, `valid_to` and `supersedes_memory_id` exist, and the event journal gives transaction time.
- There is no `invalid_at`, and `latest_only` **defaults to false** (`company_memory.rs:317`), so superseded facts are retrievable by default.

**MINJA (2503.03704), MemPoison (2607.14651), provenance-capped belief (2606.22030).**
- Finding: write-time filters miss multi-record and dormant poisoning. Cap trust by source at **retrieval**.
- Status: ◐. Write-time admission is strong: a deterministic `admit|quarantine|merge|supersede|contradict|reject` decision, quarantine retrieval never reads, and attested human release (`memory_admission.rs`, `memory_review.rs`).
- ✗ At retrieval, recalled memory enters context **without an untrusted wrapper or trust cap** (doc AG-11).

**ACE (2510.04618): context collapse, where an LLM rewrite shrank 18,282 tokens to 122 and fell below baseline. Fix: itemized deltas merged by deterministic code, with counters.**
- Status: ✅ in spirit. The live compactor is `ExtractiveSummaryProvider`, which is deterministic and makes no LLM call (`deferred.rs`).
- The LCM gate refuses a compaction that loses a critical marker.

**Governance Decay (2606.22528, verified): compaction drops safety constraints. Violations rise from 0% to 30% (59% for some models); constraint pinning restores 0%. 1,323 episodes, 7 model families.**
- Status: ◐.
  - Pinned kinds are `TaskObjective`, `Decision`, `Constraint`, `GovernanceReceipt` and `TruncationReceipt` (`hsm-agent-context/src/semantic_quality.rs`, `manager.rs:100`).
  - There is **no `Approval` kind**, and markers are inventoried **heuristically from tagged lines** (`Decision:`).
  - The native worker lane has **no ContextManager at all** (0 hits for `ContextManager|ProviderTurnExecutor` in `http_worker.rs`). It has static section caps, so constraints are truncated rather than summarized.

**SelfCompact, Slipstream, CWL (2606.23525, 2605.08580, 2606.11213): compact at semantic boundaries, validate the summary against what the agent did next, and evict finished action sequences whose effects already sit in the ledger.**
- Status: ◐. The deferred plan → observe K steps → validate → install state machine (`executor.rs:~610`, `deferred.rs`) is close to Slipstream.
- Ledger-aware eviction (dropping tool output whose effect is receipted) is absent.

### R.3 Organization, governance, injection, oversight

**MAST (2503.13657 v3): about 44% of multi-agent failures are spec/design, about 32% inter-agent misalignment, about 24% verification. The largest modes are step repetition (15.7%) and being unaware of stopping conditions (12.4%). Objective verification adds +15.6%.**
- Status: ◐.
- Ralph (`company_ralph.rs`) is the right shape: it checks DB state, not narrative.
- But `ralph_iterations` defaults to **0, meaning off** (`http_worker.rs:4577`). Scheduler runs pass `..Default::default()` (`http_ops.rs:3910-3915`), and with no reviewer the model's own finalize settles `Done` (`http_worker.rs:2793-2800`).

**Who&When (2505.00212): post-hoc failure attribution reaches only 14.2% at the step level, so record causal provenance at write time.**
- Status: ◐. Governance receipts and prompt digests are good.
- The chat lane is lossy: tool calls are not in history, so causality cannot be reconstructed.

**Scaling agent systems (2512.08296): multi-agent ranges from +80.8% to -70.0% depending on task shape. Loop-Back Authority (2609.14767): manager reject loops cost +51.5% tokens with no quality gain.**
- Status: ◐. `spawn_subagent_tasks` fans out by rule (`http_tasks.rs:4981`), and Ralph Revise loops up to 5 times.
- Neither is routed by task shape, and neither measures its own token cost against outcome.

**Project Vend phase 2: a same-model reviewer approved leniently by 8:1. AI control / Ctrl-Z (2312.06942, 2504.10374): a trusted, differently-configured monitor plus resampling cut attack success from 58% to 7%.**
- Status: ✗. Ralph's reviewer model is not required to differ from the worker's, and nothing resamples.

**Lethal trifecta / Meta "Rule of Two": no session holds untrusted input, sensitive data and an outbound action together without a human in the loop.**
- Status: ✗. No session-level capability split exists.
- The mailops/email agents hold all three. The human gate is the only barrier, and it is open (P0-1, P0-2).

**CaMeL (2503.18813), FIDES (2505.23643): control/data-flow separation and taint labels checked at the tool boundary. "The Attacker Moves Second" (2510.09023): adaptive attacks break 12 published defenses at over 90%.**
- Status: ✗ taint. `task_note_fence` and `<<<untrusted_tool_output>>>` are **textual delimiters**, which the literature says are not a boundary.
- ◐ `ExecutablePlanV1` (a closed-ISA plan IR) is the plan-then-execute substrate. Nothing makes it mandatory.

**Progent (2504.11703): privileges narrow monotonically per task, and any widening needs approval.**
- Status: ✅/◐. Delegations narrow by trigger, and subagent grants are signed and derived.
- HITL learning **widens** autonomy without a human (P0-3).

**MCPTox / ETDI (2508.14925, 2506.01333): pin tool definitions by hash and re-approve on change. The best refusal rate was under 3%.**
- Status: ◐. Remote MCP uses a human-decided `approval_id` (doc AG-5). Tool-definition hash pinning is not verified in code (needs validation).

**Oversight capacity (2606.08919): over-escalation reduces safety, so budget the approval queue and tier it by risk.**
- Status: ✗. The HITL risk score is supplied by the agent (doc, `hitl_scheduler.rs:98-124`), and the queue has no budget.

**tau-bench pass^k (2406.12045): reliability across repeated runs, not pass@1, should gate autonomy.**
- Status: ✗. The HITL flip counts 3 consecutive overrides, not verified repeated successes.

**Token Budgets (2606.04056): 63 production overrun incidents. Budgets should be non-cloneable delegable capabilities; Rust affine types reject the delegation-fanout race at compile time. IAL-Scan (2607.01641): unbounded retry, unbounded tool iteration and multi-agent chat without turn bounds are 69% of infinite loops.**
- Status: ◐.
  - The run-tree USD ceiling is checked in-transaction before every call (`model_gateway.rs:445-515`).
  - The company cap is checked **at scope entry only** (`enter_company_llm_scope`, `:796-860`), so a long scope overshoots.
  - The tokens-per-run counter is incremented after the call.
  - The loop guard counts policy refusals as failures [H-09-30].

**Fork-safety (2608.22928, verified): "an execution edit cannot undo an earlier authorization or a tool request already sent." An exact checker exists.**
- Status: ◐. The claim-before-execute WAL plus `ReconciliationRequired` already blocks double-fire on recovery.
- Nothing applies that rule to `run_fork` or any rewind, because rewind does not exist in prod.

---

## 1. Design envelope (harness §1)

**Principle (Playbook).** The design must survive all four modes, with five consequences: one authoritative journaled session, a trusted control plane, bounded work, explicit compatibility, and views as projections.

| Stress case | Score | Why (HEAD) |
|---|---|---|
| Multiplexed company workspace | **C** | The ledger, approvals and memory are shared Postgres aggregates under RLS. But overlays, notes and HITL preferences are writable by the actors they govern (P0-3, P0-4), and the mailops SQLite remains a second ledger [09-30]. |
| Remote / multi-device operator | **D** | The cli-proxy lends the host bearer to any 32-character token (`cli-proxy-server.ts:8-20`, verified). There is no per-device identity [REPO-09-30 C1]. |
| Spectator / auditor | **C-** | Governance receipts and prompt digests exist. But the chat transcript cannot be reconstructed (LIMIT 20, text only), ledger checkpoints have no caller, and no signed export exists. |
| Factorio (autonomous, hostile input) | **D** | Write-time memory hygiene and the run-tree ceiling are good. The problems: textual-only injection defense; the trifecta held in one session behind a self-decidable gate; a kill switch that misses chat; verification off by default. Vending-Bench / Project Vend failure classes are all reachable. |

It works for the local, trusted, operator-in-the-loop case. It does not yet survive Factorio, and Factorio is the case a Company OS exists for.

## 2. Authoritative company state (harness §2)

**Principle.** There is one journal and every view is a fold. Rewind, fork, replicate and audit are operations on that journal (Playbook; "The Log is the Agent", arXiv 2605.21997).

**Diagnosis.** There are three tiers of authority:
- **Journal-first:** memory entries and edges, skill versions (append-only and trigger-written), governance receipts, and the effect WAL.
- **Row-first with a trigger-derived journal:** tasks [09-29], approvals, and the HITL preference.
- **Not journaled at all:** chat (`chat_thread_messages` rows, with no tool events), `tasks.context_notes` (a mutable JSON array, overlays included), and the mailops SQLite.

**Findings.**
- **P1 – Kernel unwired.** `session_kernel` has 0 prod callers (verified). The design that makes the Playbook property hold exists and is unused.
- **P1 – Overlays live in a mutable JSON array on the task row.** The instruction plane is therefore not journaled, which feeds P0-4.
- **P1 – `ledger_checkpoints` is dead code.** `record_checkpoint`, `latest_checkpoint` and `verify_stream` have no callers (verified), so tamper-evidence is asserted and never exercised.
- **P2 – Rollback deletes.** `rollback_ineffective_patch` deletes the skill row. History survives in `company_skill_versions`, but the live table and the history disagree on what "current" means until a reader joins them.

**Redesign.**
1. Wire `session_kernel` into AgentChat first. It is the only lane with no durable state.
2. Make `chat_thread_messages` a projection of `run_execution_events`.
3. Move overlays out of `context_notes` into an append-only `task_overlay_events` table, with `promoted_at` and a verifier.
4. Make rollback a supersession event.
5. Schedule `ledger_checkpoints` or delete it.

## 3. Runtime and execution (harness §3)

**Principle.** There is one job primitive with a real kill boundary, and the harness bounds output, time, spend and concurrency (Playbook; Token Budgets 2606.04056).

**Diagnosis.** Effects are excellent: claim-before-execute, idempotency keys, and `ReconciliationRequired`. Cancellation is fragmented:
- `cancel_requested_at` is read by the native heartbeat (`http_worker.rs:346`, `:2393-2477`) and by background-job admission and renewal (`background_jobs.rs:211`, `:462`).
- It is read by **no** `agent_chat_*`, `vendor_cli_lane`, `coding_worker_adapter` or `external_adapter` lane (verified).

**Findings.**
- **P0-5 – Stop does not stop chat.** AgentChat reads neither `company_autonomy_policies.kill_switch` nor `lock_company_capacity_tx`; the grep returns zero hits (verified). It does hit `llm_kill_switch` via `enter_company_llm_scope` (`http_companies.rs:363`, `:5236`). That stops model calls but not tool execution already admitted. By the Bureaucracy-of-Speed result, any revocation lag at agent speed is thousands of actions.
- **P1 – Company budget checked at scope entry, not per call.** The run-tree check is per-call and in-transaction, so this is an inconsistency between two budget planes.
- **P1 – Run state is not settled when the handler drops.** A dropped handler leaves the run `running`, and `claim_tx` refuses the thread until the reaper [H-09-30].

**Redesign.** Build a single company-rooted cancellation tree. Every lane registers, `stop(company)` cancels the tree in one transaction and writes one receipt, and the company budget is re-checked in the same transaction as the run-tree check. Budgets become affine capabilities split on delegation. The runtime crates are Rust, which is exactly where the Token-Budgets paper shows that compile-time rejection of the fan-out race is possible.

## 4. Control plane and governance (harness §4)

**Principle.** Policy lives in the host, and authority is a property of the principal, enforced by the runtime rather than by prompts. Widening privilege requires a human (Progent). Loop control is a Director stack (Playbook).

**P0-1 – Any `company_os:tools` principal decides tool-call approvals. Verified.**
- Location: `tool_call_approvals.rs:420-480` (route) and `:346-353` (separation check).
- The separation check compares `requested_by = run:<uuid>` (`run_requester`, `:57`) with the actor principal name, so it fires only if the actor *is* that literal run string.
- `require_declared_approval_authority_tx` enforces owner-only approval only when `request_payload.required_authority` is set. Its sole writer is a test (`tool_call_approvals.rs:618`). `REQUIRED_AUTHORITY_KEY` has no production writer (verified by `git grep`).
- Consequence: any principal holding the scope the catalog route requires can approve the call. That includes the agent whose run raised the approval, if its token carries that scope. Separation of duties reduces to "is not literally the run string".
- Research tie: Project Vend's lenient same-model approver, and AI-control's requirement for a *trusted* monitor.

**P0-3 – Autonomy self-promotion. Verified.**
- `hitl_scheduler.rs:39` sets `CONSECUTIVE_FLIP_THRESHOLD=3`, and `apply_learning_tx` flips ask to auto (`:989-1000`).
- `record_override` is gated by `SCOPE_POLICY` only (`:408-415`), and records `user_ref=actor`. Unsigned overrides are the default (`:493`, marked "KNOWN GAP").
- `run_capability_actions.rs:331` maps `"auto"` to `Allow`.
- This is privilege widening with no human, which is the precise thing Progent's monotonic narrowing forbids. tau-bench's pass^k says autonomy should be earned by *verified repeated success*, not by override count.

**P0-4 – Unreviewed instruction-plane writes (Grok-class). Verified.**
- `agents.rs:2218-2226` classifies a note as an overlay by `actor=="harness_overlay"` **or** `meta.kind=="harness_overlay"`.
- `agents.rs:2484-2509` renders every such note raw into a "Task-local harness overlay" section, with **no `promote` check** and **no fence**.
- The generic note POST stores caller-supplied `meta` (`http_tasks.rs:916`).
- Consequences:
  1. Any principal that can add a note can inject an unfenced instruction section into another agent's `llm-context`.
  2. A *proposed* overlay that the distinct verifier never approved is rendered anyway.
- The governed overlay route (digest match plus distinct verifier, `http_tasks.rs:1156-1330`) is the reviewed path. The render site does not consult it.
- This is structurally the xAI May 2025 incident: a review process that exists and is circumvented at the point of effect.

**P1 – Verification off by default.** `ralph_iterations` defaults to 0, the scheduler gets no Ralph review (`http_ops.rs:3910-3915`, verified), and the model's own finalize settles `Done` (AG-9). MAST says verification failures are about 24% of failures and that objective verification is worth +15.6%.

**P1 – The agent supplies the risk score that decides how much oversight it gets.** The HITL risk score comes from the agent (doc).

**Redesign: human-only deciders as SQL invariants.**
1. The decide path for every approval table requires `decider_principal_kind='human_membership'`, an active membership, and a role at least the request's authority.
2. `required_authority` is **derived server-side from the effect class at request time**, never optional.
3. `record_override` requires a human signature, and learned flips only *propose* an autonomy change, which a human approves.
4. The overlay renderer reads only promoted rows from the overlay event table. The generic note route rejects reserved `actor` and `meta.kind` values.
5. The risk tier is computed from the effect class and target, not from the agent.

## 5. Inference layer (harness §5)

**Principle.** Quirks are structured knowledge with precedence and an "unknown" state, and forced tool calls escalate in bounded steps (Playbook KDL). Compaction is scheduled and principled, and pins governance outside the summarized region (Governance Decay).

**Diagnosis.**
- Strengths:
  - Compaction is deterministic (extractive, no LLM), cost-gated, and refuses to lose marker kinds.
  - Microcompaction runs each turn.
  - That is closer to ACE than to the "summarize and pray" norm.
- Weaknesses:
  - Two transports, with prod on the weaker one.
  - Capability knowledge is spread over about 10 sniffing sites.
  - No small model is used for routing or compaction (none was found in code; a local Qwen3 embed/rerank path is documented).

**Findings.**
- **P1 – Prod transport sends no `max_tokens` or `tool_choice`, and detects truncation only from `length`** (`agent_transport_adapter.rs:867-884`, `:1174`, verified). Forced tool use is impossible on the prod path.
- **P1 – No `Approval` pin kind, and markers are inferred from tagged lines.** An approval or refusal phrased without a `Decision:` tag can be summarized away. Governance Decay measured a 38% violation rate when the constraint was dropped.
- **P1 – Native worker has no ContextManager.** It uses static per-section caps and no budget allocator, so long tasks truncate, and the truncation is not policy-aware.
- **P2 – No per-model edit-format selection.** Hashline-scale effects (6.7% to 68.3%) are being left on the table for non-Anthropic models.

**Redesign.**
1. Use one transport, `hsm-agent-provider-http`, with `ProviderCapabilityRegistry` compiled from a declarative rule file that rejects unknown or conflicting rules.
2. Add `Approval`, `Refusal` and `Grant` as typed pin kinds sourced from the ledger rows themselves, not from text tags. Re-inject them after every compaction.
3. Put the worker lane on ContextManager.
4. Make compaction ledger-aware: evict tool output whose effect already has a receipt (the CWL pattern).

## 6. Tool surface and integrations (harness §6)

**Principle.** Keep the permanent roster small and put the long tail behind a stable discovery surface. Intent and version travel on every call (`edit@hl.3`). The effect class is a property of the *target*, not the wrapper.

**P0-2 – Catalog external sends are ungated. Verified.**
- `company_tool_call` and `company_tools_batch` map to `"database_mutation"` (`src/tools/mod.rs:625-626`, `:645`).
- `approval_required_for_effect` gates only ExternalMutation, CodeExecution, Notification and UnclassifiedMutation (`registry.rs:792-801`), and a test asserts that DatabaseMutation is *not* gated (`:6578-6579`).
- The catalog route authorizes on `SCOPE_TOOLS` alone (`tool_catalog.rs:1550-1565`). Its only mutation guard is an idempotency key, and only for MCP source kinds (`integration_executor.rs:800`).
- So the `dyn`-shaped surface, which is the right architecture, is exactly where the effect class gets laundered.

**P1 – Tool definitions are not hash-pinned, as far as verified.** MCPTox shows over 72% attack success from poisoned descriptions and under 3% refusal. Needs validation.

**Redesign.**
1. The wrapper resolves the target descriptor's governed effect and takes the stricter of the wrapper's and the target's.
2. `external_mutation` consumes a grant inside the claim transaction, sharing one function with `gateway.rs`.
3. Catalog descriptors are pinned by digest at approval, and any change re-opens approval.

## 7. Interface and operator experience (harness §7)

**Principle.** Every view is a pure projection of one state. The transcript is a protocol with typed blocks. Concurrent streams render into a bounded viewport; the Playbook's Elastic Speculative Slots, Appendix B, is a TLA+-checked *transcript* protocol, not a compute scheduler.

**Diagnosis.**
- The runtime SSE and the Console use separate cursors.
- Chat renders from rows that omit tool events.
- Approvals have no `after_seq` stream [09-30].
- TS types are hand-written rather than generated.

**Findings.**
- **P0 (carried) – Console cli-proxy.** It accepts any `Bearer [A-Za-z0-9_-]{32,512}` and injects the host bearer (`cli-proxy-server.ts:8-20`, verified unchanged).
- **P1 – No auditor projection.** No signed export exists and checkpoints are unused. An auditor cannot verify what they are shown.
- **P2 – No typed transcript protocol for concurrent agents.** Multi-agent output is string concatenation of notes.

**Redesign.**
1. One cursor stream (`after_seq`) over a company journal view.
2. Generated TS types from the Rust contract crate.
3. Delete the proxy-bearer path in favor of per-device CLI grants (spec frozen in fe62907e).
4. A read-only viewer principal enforced in the admission extractor.

## 8. Multi-agent and organizational structure (company §8)

**Principle.** Subagents are elements in the authoritative tree, and the orchestrator owns routing as policy. MAST says most failures are spec, stopping and verification failures, all of which a runtime can enforce. "Towards a Science of Scaling Agent Systems" says to route by task shape.

**Diagnosis.**
- `subagent_delegation.rs` is a real parent→child ledger with typed roles. Only `worker` runs in the mutating lane, the depth and count caps are sealed (3 and 8), and grants are signed. That is good.
- `spawn_subagent_tasks` fans out by rule.
- The replanner files `requires_human` proposals and never applies graph surgery silently. That is also good.
- There is no Magentic-style progress ledger and no stall classification beyond attempts and leases.

**Findings.**
- **P1 – Fan-out is not routed by task shape, and its cost is not measured.** The 2512.08296 range is +80.8% to -70%.
- **P1 – The reviewer is not required to differ from the actor.** Project Vend phase 2 shows the leniency that results.
- **P2 – `run_fork` (Heavy-style parallel attempts with a gate-selected winner) is a ledger with no scheduler.** It is unused capacity, not a defect.

**Redesign.** Add a progress ledger per task, recording facts, plan, last progress and stall count, and drive re-plan from stall. Require the Ralph reviewer to run on a different model or configuration. Record token cost per Revise cycle and cap it by measured yield.

## 9. Memory, knowledge and continuity (company §9)

**Principle.** There is one derivable memory system. It is bitemporal, provenance-capped at retrieval, and promoted through a separate verifier with a regression gate (Zep, MINJA/MemPoison, MUSE, SkillBoost).

**Diagnosis.** This is the strongest subsystem and the closest to the literature:
- event-sourced entries and edges;
- derived pgvector, FTS and community indexes;
- deterministic admission;
- quarantine that retrieval never reads;
- attested human release with a non-author reviewer and stale-parent refusal.

**Findings.**
- **P1 – Retrieved memory is not fenced or trust-capped at retrieval** (doc AG-11). Write-time hygiene does not stop dormant or multi-record poisoning (MemPoison).
- **P1 – `latest_only` defaults to false** (`company_memory.rs:317`), so superseded facts are served by default.
- **P2 – No paired ablation in skill verification, no eval-set pinning, and no restore-version endpoint** (see R.2).
- **P2 – Continuity across model swaps is not modeled.** Promoted skills carry no `validated_on_model` field. IMACS (2607.25446) and Live-SWE-agent's weak-model regression say skill value is model-dependent.

**Redesign.**
1. Render recalled memory inside the provenance fence, with `source`, `writer`, `writer_model` and trust tier.
2. Default to `latest_only=true` and add `invalid_at`.
3. Record `validated_on_model` on skill versions and re-verify on a model change.
4. Add paired with/without evaluation to `verify`.

## 10. Stack, extensibility, ownership of complexity (harness §8, company §10)

**Principle.** Language choice is architecture (Playbook). Extensions cannot create dual authorities because the core owns state ("embrace suffering", Ousterhout via the Playbook).

**Diagnosis.**
- Rust and Postgres were the right call. RLS, transactions and affine types are exactly the tools the research says these invariants need.
- The complexity is still pushed onto the edges:
  - Mailops is Python plus SQLite outside the repo, governed by skill prose, with a TTY "APPROVE" check that an agent can pass [09-30].
  - Overlays are prompt text in a JSON array.
  - The `PLUGIN_RING` feature families are Cargo-gated, which is good. But each family can add a route that re-implements a gate, and that is how all five P0s arose.

**Redesign.** Every effect-bearing route goes through one `governed_effect` admission function, and the route-inventory check fails CI on any route that writes an external effect without it. The existing `company-os-mutation-auth-inventory.mjs` is the place for this. It was red at HEAD [REPO-09-30 C2].

## 11. Observability, limits, safety, failure modes (harness §9)

| Failure | What happens at HEAD | Literature expectation |
|---|---|---|
| Context overflow (chat) | Deterministic compaction; marker pins; forced compaction at full | ✅, apart from the missing `Approval` pin kind (Governance Decay) |
| Context overflow (worker) | Static section truncation, no allocator | ✗: constraints may truncate |
| Tool failure | Effect WAL → `ReconciliationRequired`; per-task attempts capped at 3 | ✅ |
| Hallucinated capability | Registry fails closed on unknown tool names | ✅ |
| Hallucinated policy (the model claims it is allowed) | The gate decides, not the model, except where the gate is self-decidable (P0-1, P0-3) | ◐ |
| Infinite loop | Loop guard (3 identical calls with the same result digest), run-tree caps, sealed per-run maxima (doc: 32 requests, 128 tool calls, 1M tokens, 30 min, USD 25) | ◐: refusals count as failures; IAL-Scan patterns partly covered |
| Hostile tool output / email | Textual fences only; no taint; trifecta in one session | ✗ (CaMeL, Rule of Two, "Attacker Moves Second") |
| Compromised credential | Bearer reuse via cli-proxy; HSM_ env denylist over a shared process env [REPO-09-30 C6] | ✗ |
| Forensics after an incident | Prompt digests, governance receipts, encrypted provider checkpoints. Replay is not wired, checkpoints are unused, chat is lossy, and OTel is off by default | ◐ |

**The highest-leverage forensic fix is already 80% built.** Connect `ReplayProvider` to `company_tool_cycle_checkpoints.provider_accepted_response`, keyed by run and step. That yields deterministic replay of any prod run, which is the agrepl/Temporal model. Combine it with the fork-safety rule: a fork may never re-issue a claimed effect. The WAL already encodes this for recovery.

## 12. Philosophy check and ranked findings

**Is it a Company OS or a while-loop-in-a-trenchcoat?** It is a real runtime with a trenchcoat over some of its doors.
- The core embraces the suffering: transactions, RLS, WALs, sealed contracts, digests, quarantine.
- Correctness *is* a property of the architecture where the core path is used.
- It is a convention wherever a second path exists: the catalog wrapper, the generic note route, HITL learning, chat cancellation, and mailops.

**The game-engine analogy:**
- authoritative world: ◐, with three authority tiers;
- journaled changes: ◐, memory and skills yes, chat and tasks no;
- untrusted actors: ◐, effects yes, instructions no;
- replication: ✗, no viewer or replica protocol;
- scheduling: ◐, a serial tick [09-30];
- protocol adaptation: ◐, the registry is unwired;
- real-time multi-view: ◐, two cursors.

### Ranked findings at HEAD c8ca7073

| # | Sev | Finding | Evidence (HEAD) | Research class |
|---|---|---|---|---|
| 1 | **P0** | Any `company_os:tools` principal decides tool-call approvals; `required_authority` has no prod writer | `tool_call_approvals.rs:57,346-353,420-480,618`; `agent_oversight.rs:232` | AI control: trusted monitor; Vend 8:1 |
| 2 | **P0** | Catalog external sends classed `database_mutation`, so the approval gate never fires | `tools/mod.rs:625-645`; `registry.rs:792-801,6578`; `tool_catalog.rs:1550-1565` | Trifecta, CaMeL |
| 3 | **P0** | HITL self-promotion to Allow via 3 unsigned self-overrides | `hitl_scheduler.rs:39,408-415,493,989-1000`; `run_capability_actions.rs:331` | Progent monotonic narrowing; pass^k |
| 4 | **P0** | Forged or unpromoted overlays render unfenced into `llm-context` | `agents.rs:2218-2226,2484-2509`; `http_tasks.rs:916` | xAI @grok May 2025 |
| 5 | **P0** | Company kill switch and `cancel_requested_at` are not observed by chat or the vendor/external lanes | grep (0 hits); `http_worker.rs:346,2393` | Bureaucracy of Speed |
| 6 | **P0** | cli-proxy lends the host bearer | `cli-proxy-server.ts:8-20` | Credential compromise |
| 7 | P1 | `session_kernel` unwired; chat history LIMIT 20, text only | `company_os/session_kernel.rs`; `http_companies.rs:5051-5063` | Playbook State; Who&When |
| 8 | P1 | Prod transport lacks `max_tokens`/`tool_choice`; capability registry unwired | `agent_transport_adapter.rs:867-884,1174` | Playbook KDL; hashline |
| 9 | P1 | Verification off by default; scheduler gets no Ralph; finalize self-settles `Done` | `http_worker.rs:4577,2793-2800`; `http_ops.rs:3910-3915` | MAST verification share |
| 10 | P1 | No `Approval` pin kind; heuristic markers; worker has no ContextManager | `semantic_quality.rs`; `manager.rs:100`; 0 hits in `http_worker.rs` | Governance Decay |
| 11 | P1 | Recalled memory unfenced; `latest_only=false` default | `company_memory.rs:317`; doc AG-11 | MINJA, MemPoison, Zep |
| 12 | P1 | Replay halves never connected; `ledger_checkpoints` dead; OTel off by default | `replay.rs`; `agent_transport_adapter.rs:304`; `ledger_checkpoints.rs` | agrepl, Temporal, ActiveGraph |
| 13 | P1 | Company budget checked per scope, not per call | `model_gateway.rs:796-860` vs `:445-515` | Token Budgets |
| 14 | P2 | No paired-ablation skill verify; no eval-set pinning; rollback deletes; no restore | `trace_skill_promotion.rs:1261-1334`; `self_improvement.rs:3347` | SkillsBench, DGM, Reflected-trust |
| 15 | P2 | Fan-out and Revise loops unrouted and unmeasured; same-model reviewer allowed | `http_tasks.rs:4981`; `company_ralph.rs` | 2512.08296; Loop-Back Authority |

---

## 13. Prioritized changes

Items are ordered by leverage. Items 1–5 delete a second implementation and need no new design. Items 6–9 adopt one mechanism from the literature each, on substrate that already exists. Items 10–12 are what earn the name.

### Delete the open second implementations (P0s)
1. **Human-only deciders as SQL constraints.**
   - Every approval decide path checks `decider_principal_kind='human_membership'`, an active membership, and a role at least the required authority.
   - `required_authority` is derived from the effect class when the request is created.
   - Mailops `approval-decide` calls this route.
   - Fixes #1 and the mailops TTY gate.
2. **Effect class from the target.**
   - `company_tool_call` and `tools_batch` take the stricter of the wrapper's and the target's governed effect.
   - `external_mutation` consumes a grant in the claim transaction, through the same function as `gateway.rs`.
   - Fixes #2.
3. **Autonomy only widens by a human act.**
   - `record_override` requires a human signature.
   - Learned flips write an autonomy *proposal*.
   - The ladder is gated on pass^k over ledger-verified outcomes, not on override count.
   - Fixes #3.
4. **One instruction plane.**
   - Overlays move to an append-only event table with `promoted_by` and a verifier.
   - The renderer reads only promoted rows, and the overlay-set digest enters the prompt receipt.
   - The generic note route rejects reserved `actor` and `meta.kind`.
   - Fixes #4 by construction. This is the xAI fix of review, versioning and publication, applied at the render site rather than in a process document.
5. **One stop tree.**
   - Every lane registers in a company-rooted cancellation tree.
   - Chat admission goes through `lock_company_capacity_tx`.
   - `stop(company)` cancels the tree in one transaction and writes one receipt.
   - Fixes #5. Item 6 is the proxy deletion via CLI device grants, per the frozen spec.

### Adopt the literature where the substrate exists
6. **Injection defense as architecture, not text.**
   - Add trust labels at ingestion (email, documents, MCP results, recalled memory) and carry them on context items.
   - Enforce the Rule of Two per run: a run that holds untrusted input plus sensitive data cannot hold `external_mutation` except through a mandatory `ExecutablePlanV1` (plan-then-execute), whose plan is fixed before untrusted content is read.
   - Fences stay as defense in depth.
7. **Compaction pins from the ledger.**
   - Add `Approval`, `Refusal` and `Grant` pin kinds, materialized from rows rather than text tags, and re-injected after every compaction.
   - Put the worker lane on ContextManager.
   - Evict receipted tool output (CWL).
8. **Deterministic replay plus fork-safety.**
   - Connect `ReplayProvider` to `company_tool_cycle_checkpoints`.
   - Wire `session_kernel` into AgentChat, so chat history becomes a fold.
   - Forks and rewinds may not re-issue a claimed effect, enforced by the existing WAL.
   - Turn OTel on by default, with content opt-in.
9. **Verification on by default, with a different reviewer.**
   - Ralph runs on all `risk_level>=medium`, including scheduler work.
   - Its reviewer model or configuration must differ from the worker's.
   - `Done` requires a verifier receipt.
   - Record the token cost per Revise cycle.

### Make the company one world
10. **One transport and a capability rulebook.** Prod goes through `hsm-agent-provider-http` with `max_tokens`, `tool_choice` and stop/refusal reasons. `ProviderCapabilityRegistry` is compiled from a declarative file that rejects unknown or conflicting rules, which deletes the sniffing sites. Then measure edit formats per model.
11. **Memory at retrieval.** Recalled memory is fenced with provenance and a trust tier. `latest_only=true` and `invalid_at` added. Skill verify adds paired ablation, eval-set digest pinning, `validated_on_model`, supersession-not-delete rollback, and a restore endpoint.
12. **Journal inversion and absorbing mailops.** Approvals, budgets and policy become journal-first, then tasks and chat. Mailops obligations, invoices and cases become Postgres aggregates, or mailops becomes a pure actor behind Company OS routes. Company budgets are re-checked per call in the run-tree transaction, as affine capabilities split on delegation.

**Operational precondition (unchanged from 09-30).** Free disk, get the root crate compiling with tests, and make the sqlx suites required in CI. The P0 fixes from 09-29 and 09-30 that are already written (`fix/lb1-lb2-trust-boundary`, `fix/harness-gaps-wave1`, `fix/buyer-gaps-2026-09-30`) are still waiting on verification capacity, not on design.

---

## Appendix A: corrections and caveats

- **The `{"*": Allow}` deployment tool policy, cited in docs (`RUNTIME_GUARDRAILS.md` / review AG-*), is stale.** At HEAD, `effective_guardrails.rs:419` asserts `!contract.tool_policy.contains_key("*")`. It is not a finding.
- **Claim 3 from 09-30, "cancel read by one lane", is refined.** Run execution: the native heartbeat only. Background-job admission and renewal also read the flag (`background_jobs.rs:211,462`).
- **Claim 4 from 09-30 is escalated.** The issue is not only that "an agent can decide another agent's approval". The separation check can never match a principal name, and the owner-authority path is never armed in production.
- **Playbook terminology.** Every term in the brief is Can's own and appears in the Playbook (verified). The `omp2` PHILOSOPHY.md uses "revision-stamped journal", "zero schema slots" and "family@rev", but not Factorio, Director or Elastic. "Embrace suffering" is Ousterhout's line, quoted by the Playbook. Elastic Speculative Slots is a transcript and rendering protocol (Appendix B, TLA+), not a compute scheduler.
- **xAI.** The July 2025 incident is described by xAI as an upstream code-path change, and the "engineer accidentally" detail is unverified. Grok 4.20's named-agent roster and its hallucination figure come only from secondary sources. Macrohard has no published architecture.
- **Research numbers.** Fetches were summarized by a small model, so numbers were not read from the papers' own tables. MAST category shares differ by version (v3 shares here). ACE's abstract and HTML disagree (+10.6/+8.6 vs +17.0/+12.8). The Andon Labs 2026 items are web pages, not peer-reviewed.

## Appendix B: primary sources

- **Harness / industry**
  - stencil.so/blog/harness-playbook (Bölük, 2026-09-02)
  - stencil.so/blog/the-harness-problem
  - github.com/can1357/oh-my-pi (`omp2` branch)
  - x.ai/news/grok-4, x.ai/news/grok-code-fast-1, docs.x.ai/docs/guides/tools/overview
  - github.com/xai-org/grok-prompts
  - techcrunch.com, 2025-05-15 and 2025-07-09
  - anthropic.com/engineering/{multi-agent-research-system, effective-harnesses-for-long-running-agents, effective-context-engineering-for-ai-agents}
  - cognition.com/blog/dont-build-multi-agents
  - Manus context-engineering post
  - temporal.io/blog/announcing-openai-agents-sdk-integration
  - github.com/open-telemetry/semantic-conventions-genai
- **Memory / context:** MUSE 2510.08002 · ReasoningBank 2509.25140 · AWM 2409.07429 · ExpeL 2308.10144 · Voyager 2305.16291 · Agent KB 2507.06229 · Memento 2508.16153 · DGM 2505.22954 · SICA 2504.15228 · Live-SWE-agent 2511.13646 · SkillsBench 2602.12670 · SkillBoost 2607.26643 · Experience-following 2505.16067 · Reflected-trust 2609.17817 · MemGPT 2310.08560 · Mem0 2504.19413 · A-MEM 2502.12110 · Zep 2501.13956 · MemOS 2507.03724 · LightMem 2510.18866 · AgentPoison 2407.12784 · MINJA 2503.03704 · MemPoison 2607.14651 · 2606.22030 · ACE 2510.04618 · ReSum 2509.13313 · AgentFold 2510.24699 · MEM1 2506.15841 · Lost in the Middle 2307.03172 · CWL 2606.11213 · Slipstream 2605.08580 · SelfCompact 2606.23525 · Governance Decay 2606.22528
- **Organization / safety / oversight / replay:** MetaGPT 2308.00352 · ChatDev 2307.07924 · MAST 2503.13657 · Who&When 2505.00212 · Magentic-One 2411.04468 · Scaling agent systems 2512.08296 · Loop-Back Authority 2609.14767 · OCL 2606.04306 · IMACS 2607.25446 · TheAgentCompany 2412.14161 · CaMeL 2503.18813 · Design Patterns 2506.08837 · AgentDojo 2406.13352 · InjecAgent 2403.02691 · Attacker Moves Second 2510.09023 · FIDES 2505.23643 · Progent 2504.11703 · MCPTox 2508.14925 · ETDI 2506.01333 · AI control 2312.06942 · Ctrl-Z 2504.10374 · 2508.19461 · Oversight capacity 2606.08919 · Gaming the Judge 2601.14691 · tau-bench 2406.12045 · tau2 2506.07982 · BATS 2511.17006 · IAL-Scan 2607.01641 · Token Budgets 2606.04056 · Bureaucracy of Speed 2603.09875 · Log is the Agent 2605.21997 · agrepl 2607.16200 · Chronicle 2609.20625 · Fork-safety 2608.22928 · Vending-Bench 2502.15840 · Project Vend (Anthropic, phases 1–2) · simonwillison.net 2025-06-16 (lethal trifecta)
