# Company OS systems review: delta postmortem at HEAD c8ca7073 (2026-09-30)

**What this is.** This is the same company-scale brief as `claudedocs/COMPANY_OS_SYSTEMS_REVIEW_2026-09-29.md` ("the 09-29 report"), re-run one day later. It does not repeat the 09-29 report. It re-verifies every 09-29 finding against `main` at c8ca7073, records what changed, adds new findings, and re-ranks. For full mechanism descriptions and redesign sketches of unchanged findings, read the 09-29 report section cited in brackets, e.g. `[09-29 §4 G2]`.

**Method.** Six read-only sweeps (sonnet) covered governance/effects, runtime/control, state/memory, the operator interface, the inference layer and multi-agent structure, and the out-of-repo mailops server. They read code only through `git show HEAD:` and `git grep … HEAD`, so the dirty shared tree could not mislead them. The reviewer then re-read every new or changed P0 at HEAD. Nothing was built, run, or mutated, and no test was executed.

**Claim status.**
- **[verified]**: the reviewer re-read it at the cited HEAD location in this session.
- Unmarked: sweep-reported, with file:line, not independently re-read.
- **UNVERIFIED**: inferred, not confirmed.

**Unmerged branches do not count.** Several branches claim fixes that are not on `main`: `fix/buyer-gaps-2026-09-30` (cancel tree, NULL budget cap), `fix/harness-gaps-wave1` (settle-on-drop, run_steer for chat; root crate never compiled), `fix/lb1-lb2-trust-boundary` (a5c398a0, CLI-proxy read binding; root wiring never compiled), and `fix/cli-human-grants`. They are listed where relevant as "fix exists off-main".

**Still missing, stated rather than invented.** *The Harness Playbook* text is not in the repo. Production deployment config is not observable. The mailops repo has 21 uncommitted modified files.

---

## 0. Verdict, one day later

The 09-29 headline was "rigor on internal effects, prose on external ones". It has **half moved**:

- **Fixed since 09-29:**
  - Mailops self-approval MCP tool removed, with a 24h TTL on approvals (mailops bdb707a).
  - Mailops CRM claim now settles as `reconcile_required` instead of being deleted.
  - Gateway outbox consumes a human approval for email (0c0da6bd) **[verified]**.
  - Task notes fenced in worker prompts.
  - Memory 202 now reported as "NOT stored".
  - A governed writer exists for `company_llm_gateway_policy`.
- **The external-effect boundary still has a hole that the 09-29 report did not name.** Catalog tools can send email (Executor `google_gmail__send_message`, OpenAPI POST, registry MCP). An agent invokes them through `company_tool_call`, which the tool registry classifies as `database_mutation`. That is not an approval-gated effect class. On the server, `/tools/:key/call` authorizes on `SCOPE_TOOLS` alone, and its only pause path is test-only **[verified]**. The 0c0da6bd fix closed one door of two.
- **Control is still admission-time only, and the gap is wider than 09-29 stated:**
  - The company kill switch is never read by AgentChat at all **[verified]**.
  - Chat runs do not count toward `max_concurrent_runs`.
  - `cancel_requested_at` is honoured by only one lane (`external_system='hsm'`).
  - Agent auto-suspend (176680a7) denies tool calls but lets the model loop keep running and spending.
- **The company is still not one world.** The journal is still trigger-derived from mutable rows. Checkpoints and anchors are built but have zero production callers. Obligations, invoices and cases still live only in mailops SQLite. An AgentChat conversation has five holders and none is declared authoritative.

---

## 1. Design envelope: the four stress cases (re-scored)

| Case | 09-29 | Now | What moved / deciding evidence |
|---|---|---|---|
| Multiplexed workspace | PARTIAL | **PARTIAL** | DB claim exclusivity is still real. New starvation evidence: one global `llm_gateway_run_sem` holds 4 permits for **all tenants**, acquired with no timeout and held for the whole run (`console/mod.rs:317-338`, `http_worker.rs:5423`). The global `HSM_FRONTIER_MAX_DISPATCH` (`http_ops.rs:3804`) is unchanged. Two task authorities remain (Beads + Postgres), plus mailops cases. |
| Remote / multi-device | FAILS web, PASSES CLI | **FAILS web; CLI via the Console proxy is a cross-tenant read hole** | The device key is still `server-only` in the host keychain (`device-key-store.ts:1,13`). Chat idempotency is still a process-local `Map` by default. The Console proxy forwards any `Bearer [A-Za-z0-9_-]{32,512}` with the host transport bearer, and Rust reads authorize on the transport bearer only, so a junk token lists every tenant **[verified]** (`cli-proxy-server.ts:8-20`; a5c398a0 message). The fix exists off-main and is uncompiled. |
| Spectator / auditor | FAILS | **FAILS** | `viewer` is excluded per resolver by SQL fragments, not centrally. `governance/events` is capped at 200 with no cursor (`http_governance.rs:79-102`). There is no signed export. The verdict is still computed in TS (`verified-task-run.ts:125`). |
| Factorio factory | FAILS | **FAILS, for new reasons as well** | The kill switch misses chat and live runs. `automation_jobs` has no lease. `prepared` governed effects have no sweeper. Catalog sends are ungated. Inbound webhooks are still appended raw to task specs, and have no dedupe. |

---

## 2. Authoritative company state

**Principle.** One journal per company. Every fact is a fold. Projections are rebuildable. Actors never hold truth.

| ID | Status | Evidence |
|---|---|---|
| A1 journal derived from projection | **STANDS** | Trigger-written events on `public.tasks` (`20260809100000…:123,198,279`). About 55 production `UPDATE tasks` sites across about 20 files. `company_task_state_projection_drift` exists *because* the row is the authority. |
| Company-wide journal / hash chain | **STANDS (absent)** | The only hash chain is the file-backed `dialogue_store.rs:172-220`. Per-aggregate heads exist (`company_export_event_stream_head`), with no global sequence. |
| Replay / rebuild | **PARTIAL** | Exports and plan/snapshot replay have prod callers. **No path rebuilds company state from events.** The export bundle is a dump of projections. |
| `ledger_checkpoints` / anchor submitter | **STANDS: built, dead** | No callers of `record_checkpoint` / `verify_stream` outside the module. The anchor table has no Rust writer; the only submitter is `scripts/event-stream-anchor-store.mjs`, run by hand. |
| A2 mailops truth invisible | **STANDS** | No obligations table in Postgres. Invoices are `ON CONFLICT DO UPDATE` (`business_data.rs:1616-1629`). Mailops has no Company OS HTTP calls or `HSM_` env at all. |
| A3 two task authorities | **STANDS** | `bead_correlation.rs:1-5`, plus a 120s reconciler. |
| A5 `agent_definitions.rs` | **STANDS** | Zero callers. |
| A6 SOPs in localStorage | **STANDS** | `sop-storage.ts:58,72`. |

**NEW (P1): an AgentChat conversation has five holders and none is authoritative.**
1. `chat_thread_messages`: mutable, unversioned, no event stream. This is the de facto transcript.
2. `agent_chat_inputs` / `turn_claims`, copied in as `"[kind input]\n…"` strings.
3. `agent_runs` (`operator-chat`).
4. `run_execution_events`.
5. The file-backed, hash-chained `dialogue_store`.

The only tamper-evident conversation store (5) is the one AgentChat does not read. Its rewind/fork API does not touch the Postgres thread. Rewind of a company conversation is therefore not a property of the system.

**Redesign:** unchanged, see [09-29 §2]: invert the arrow for approvals/budgets/policy first, then add a `company_journal` view with a global sequence and chain, and schedule `ledger_checkpoints`. Add: make `chat_thread_messages` a projection of `run_execution_events`, or give it its own event stream, and delete or relabel the dialogue_store fork API for company threads.

---

## 3. Runtime and execution model

| ID | Status | Evidence |
|---|---|---|
| X1 cancel cascade | **STANDS** | The only `cancel_requested_at` writer is `runtime_control_http.rs:76`, for one run. The cascade is on `fix/buyer-gaps` (off-main). |
| Cancel readers | **NEW P0 detail** | Only the native-worker heartbeat reads it, and its SQL filters `external_system='hsm'` (`http_worker.rs:346`). **`hsm_auto`, `external_adapter` and `operator-chat` runs cannot be cancelled through the durable flag.** |
| X2 pause | **STANDS** | `patch_agent` is one UPDATE (`agents.rs:~1486-1530`). Tasks stay pinned to the paused agent and stall as `open`. |
| Auto-suspend (176680a7) | **PARTIAL** | Enforced at dispatch and at **every ToolRegistry call** (`model_gateway.rs:230`, `tools/registry.rs:2806`). It cancels nothing: a suspended agent's live loop keeps calling the model and receives denials. That is spend without effect, until the turn timeout. |
| X3 process instances | **STANDS** | No such abstraction. `automation_jobs` has 2 kinds. `workflow_frames` is not scheduler-driven. |
| X4/X5 routing, global cap | **STANDS** | Pre-assignment by `COALESCE(checked_out_by, owner_persona)`. `dri_assignments` is CRUD only. One global `LIMIT` ordered priority-first, dispatched serially. |
| X6 serial tick | **STANDS** | About 25 steps every 15s. A `?` on 4 steps aborts the rest. `process_due_automation_jobs` runs jobs inline. |
| L4 heartbeat | **STANDS [verified]** | The first `Err` sets `lost` and returns (`http_worker.rs:2481-2493`). |
| L5 wall-clock | **09-29 was WRONG, corrected** | A per-turn 300s cap exists (`operator_worker_timeout_secs`, clamp 60–3600). The real gap: the outer native work future (`http_worker.rs:5394-7440`) has no overall bound across turns, tools and subagents. |
| Session kernel | **STANDS** | No prod callers. The observer is still `\|_\| Ok(())` (`http_companies.rs:5474`). History is still `LIMIT 20` (`:5054`); 9bbde2c6 changed only the plain-chat in-memory pairs. |
| Chat driver | **09-29 claim WRONG, corrected** | The chat turn runs inline in the axum handler, not `tokio::spawn`. The consequence is H2. |
| H2 settle-on-drop | **STANDS** | A client disconnect leaves the run `running`. `claim_tx` refuses the thread (`agent_chat_queue.rs:314-327`) until `reconcile_leaseless_running_runs`, **default 24h** (`http_ops.rs:3336`), not the 1h stated earlier. The fix is on `fix/harness-gaps-wave1` (off-main). |
| `automation_jobs` lease | **STANDS** | No lease column. A crash after claim strands the job forever, and its idempotency key blocks re-enqueue. |
| Global LLM semaphore | **STANDS + NEW interaction** | The permit is acquired *after* the lease heartbeat starts (`http_worker.rs:5396` vs `:5423`). A run queued behind 4 slow runs can lose its lease and `return` at `:5445` without settling (UNVERIFIED whether a terminal receipt is written elsewhere). |
| `prepared` effects | **STANDS** | Resume is operator-invoked only (`tool_catalog.rs:2061-2140`). There is no sweeper. |

**Redesign:** [09-29 §3] items 1–5 stand. Add three items:
- (a) Every lane's heartbeat reads `cancel_requested_at`, or better, every run holds a `CancellationToken` registered in one company-rooted tree.
- (b) Acquire the inference permit *before* the lease starts. Bound the wait. Use per-company semaphores under a global ceiling.
- (c) Auto-suspend must cancel live runs, not only deny tools.

---

## 4. Control plane and governance

| ID | Status | Evidence |
|---|---|---|
| G1 mailops self-approval | **FIXED as software, not as security** | `sales_approval_decide` has been removed from the MCP surfaces. `expires_at` is set with a 24h TTL and is enforced in every executor. Deciding is now `python -m velora_mailops approval-decide`, gated by an `isatty` check plus typing `APPROVE` (`cli.py:393,410`). **That gate does not authenticate a person.** `decided_by` is a free string (`--by`). `script`/`pty.spawn` gives an agent a TTY, `AgentSupervisor.decide` can be imported directly, and the DB is a user-owned file. `crm-reconcile --by` and `decide_promotion` have no TTY gate at all. The launchd-deployed copy (`~/Library/Application Support/GestionVeloraMailOps/velora_mailops`, dated Sep 11) is **stale** and still has the old decide tool and no expiry. |
| G2 outbound approval | **PARTIAL** | Gateway outbox: fixed for email **[verified]** (`gateway.rs:29-39,799`). Slack/Telegram/Discord are gated only if a connector policy sets the flag, and nothing sets it. **NEW P0: catalog sends are ungated** (see §6 T0). Host Outlook send tools remain outside every ledger. |
| G3 autonomy tiers | **STANDS** | No per-agent tier. 176680a7 adds an owner-reserved *decider* tier, not an *effect* tier. |
| G3b HITL ratchet | **STANDS, now shown exploitable** | `record_override` needs only `SCOPE_POLICY` and does not check that the principal is human. `os_decision`, `human_override` and the shape fields are caller-supplied. Signing is optional (`require_signed_hitl_overrides=false`). After 3 overrides the preference flips to `auto`, and `run_capability_actions.rs:289-340` maps `auto` to `BaselineDecision::Allow`. An agent holding policy scope can therefore train its own gate open. The company-os MCP server exposes `company_os_hitl_record_override` to agent clients. |
| G4 approval systems | **STANDS** | At least 8. `governance_events.action` is still free `TEXT`. |
| G5 gateway policy writer | **FIXED** | 0c0da6bd: owner/admin PUT with an authority lock and receipt. |
| G6 NULL budget unbounded | **STANDS** | `agent_hooks.rs:370,374,389`. The fix is on `fix/buyer-gaps` (off-main). |
| G7 scopes / predicates | **STANDS** | There is no send/pay/sign scope. `lower(role) IN ('owner','admin')` appears about 30 times in 19 files. |
| C4 approval authority | **STANDS** | Grants check `decided_by <> requester` only. `required_authority=owner` is enforced only if the request declares it, and no production writer declares it. The decide route needs `SCOPE_TOOLS`, so **another agent principal can approve a gateway send**. |

**NEW (P1): MCP-server confirmation is self-asserted.** In the default "strict" mode, `confirm: true` comes from the calling agent (`services/company-os-mcp-server/src/client.ts:475-484`). "Bound" mode verifies inside Node only, and the Rust route does not re-check it.

**Redesign:** [09-29 §4] stands, sharpened by the evidence:
1. **The decider must be a human membership on a registered device.** Enforce it in SQL: `decider_principal_kind = 'human_membership'`. Agents are refused by construction regardless of scope. That one constraint closes C4, the gateway "another agent approves" path, and the mailops `--by` string (once mailops calls a Company OS route).
2. **HITL preferences are written only by human principals, with signatures required.** A learned flip *proposes* a tier change as an approval. It never applies one.
3. **The effect class is derived server-side from the target, not from the wrapper tool name.** See §6.

---

## 5. Inference layer

| Item | Finding |
|---|---|
| Provider capability registry | No prod callers. About 10 `model.contains`-style sniffing sites remain in `src/` (`agents.rs:550`, `host_model_binding.rs:183`, `llm/client.rs:1125,1948`, `llm/model.rs:15-21`, …). |
| Prod request shape | `HttpChatService` (`agent_transport_adapter.rs:867-885`) sends **no `max_tokens` and no `tool_choice`** **[verified]**. Only `finish_reason=="length"` maps to truncation (`:1174`) **[verified]**. Refusal, `content_filter` and Anthropic `stop_reason` are ignored. |
| 984452f0 truncation fix | Landed in `hsm-agent-provider-http`, which the prod chat path does not use. It is a transitive dependency via `hsm-agent-cli` only. |
| Tool list | Deterministic, but ranked per prompt over a 22-tool pinned prefix (`http_companies.rs:4542-4580`). The tools array changes between prompts, which defeats provider prefix caching (UNVERIFIED cost). |
| Tool schemas | Hand-declared in at least 5 places per tool (Rust handler, name lists, lane allowlist, capability list, TS MCP definitions), and the names differ (`company_os_*` vs `company_*`). |
| Compaction | Principled: a token threshold from the sealed guardrail contract, deferred install, and pinned Decision/Constraint/GovernanceReceipt sinks. The summarizer is extractive, with no model. This is good. |
| Cheap models | There is no unified internal-model policy, only scattered env knobs (`HSM_MEMORY_RERANK_MODEL`, `HSM_EVAL_JUDGE_MODEL`, …). Model policy is per company plus a per-run snapshot. There is no per-agent row. |
| Corrective inference | **NEW (P1):** the scheduler and recovery dispatch build the worker body with `..Default::default()`, so `ralph_iterations` is `None`, i.e. 0, and the reviewer never runs. They tag the run `risk_level: "high"` anyway **[verified]** (`http_ops.rs:3910-3916`). Unattended high-risk work is the work that is never reviewed. |

**Redesign:** [09-29 §5] / H-§5 stand. The concrete first step is to route the root crate's chat through `hsm-agent-provider-http`, or delete `HttpChatService`. Two transports with divergent truncation semantics is a dual authority over "what the model said". Default `ralph_iterations ≥ 1` for scheduler dispatch at `risk_level=high`.

---

## 6. Tool surface and integrations

**T0 (NEW, P0): catalog sends bypass every human gate [verified].**
- `company_tool_call` and `company_tools_batch` are classified `database_mutation` (`src/tools/mod.rs:625-626`).
- `approval_required_for_effect` gates only ExternalMutation, CodeExecution, Notification and UnclassifiedMutation (`registry.rs:792-800`).
- The per-call upgrade list `call_sensitive_external_tool` does not include `company_tool_call` (`registry.rs:756-769`).
- On the server, `/tools/:key/call` authorizes on `SCOPE_TOOLS` delegation (`tool_catalog.rs:~1561`), and its `simulate_pause` path is refused outside `cfg!(test)` (`:~1566`).
- So where a company has an Executor Gmail/Slack send tool or an OpenAPI POST tool enabled, an agent sends with claim-before-execute and idempotency, but with **no approval**.
- Registry-MCP tools are partly protected because unvetted tools start `propose_only`.
- This is the same class of bug 0c0da6bd fixed in the gateway: the effect class is taken from the *wrapper* instead of the *target*.

| ID | Status | Evidence |
|---|---|---|
| T1 mailops CRM double-apply | **FIXED** | Claim/settle with `reconcile_required` (`crm.py:151-190`). There is still no provider idempotency key; the commit says Pipedrive and HubSpot declare none. |
| T2 inbound untagged | **STANDS** | `trigger_delivery.rs:237-256`. |
| T3 env_refs | **PARTIAL (09-29 overstated)** | It is a prefix denylist that blocks `HSM_*` including the vault key, and the child starts from `env_clear()`. Gaps: `env_refs` are **not** in the trust digest (`mcp_registry.rs:430-447`), and non-prefixed host secrets (e.g. `GITHUB_TOKEN`) can be named. |
| Stdio MCP shell | **STANDS** | `/bin/sh -c` passes `validate_stdio_command` (`mcp_registry.rs:721-750`). Register and trust need the same scope. |
| T4 revoke-all | **STANDS** | Absent. |
| T5 mailops secrets | **STANDS** | `security … -w <secret>` in argv (`secret_store.py:34`). The base64 fallback remains. `dict(os.environ)` goes to CRM children. |
| T6 webhook dedupe | **STANDS** | No delivery-id dedupe. Shared secret. |

**Redesign:** [09-29 §6] stands, plus: `company_tool_call` resolves the target descriptor's governed effect class *before* admission and takes the stricter of wrapper and target. `external_mutation` on a target consumes a grant in the claim transaction, exactly as `gateway.rs` now does. Put `env_refs` in the trust digest and require different principals for register and trust.

---

## 7. Interface / operator experience

| ID | Status | Evidence |
|---|---|---|
| V1 server-held device key | **STANDS** | Passkeys are real (`webauthn_api.rs:132-140`) and used for payload-bound approvals on some panels. They are not the device identity. Ordinary approvals depend on which flow the user hits. |
| C1 CLI proxy | **STANDS [verified]** | See §1. Off-main fix a5c398a0 is uncompiled in the root crate. |
| V2 auditor | **STANDS** | Per-resolver viewer exclusion, a 200-row cap with no cursor, no signed export, and a client-computed verdict. |
| V3 Next as second control plane | **STANDS** | `agent-chat-server.ts` 4,989 lines and `agent-chat-stream-server.ts` 3,074. Next still spawns `br`/`bv`, `python` and `container`. |
| V4 generated contracts | **STANDS** | None. `hsm-api-types.ts` is hand-mirrored. |
| V5 inbox starvation | **STANDS** | `limit=30` with 10s polling and no paging. |
| C10 approvals decide 404 | **STANDS** | Console `agent-runs/interaction/route.ts:113` POSTs `/api/approvals/decide`. Only `hsm_api` and `personal_agent` mount it, and `hsm_console` does not. That interaction button cannot work against the canonical server. |
| Streams | **PARTIAL** | Server-side `after_seq` exists on execution_log and agent_channel, and the CLI uses it. The Console polls everything except click-to-attach. The transcript is a small ad-hoc `{kind:"tool"\|"text"}` union, not a versioned block protocol. |
| Mobile | **STANDS** | No PWA. |

**Redesign:** unchanged, see [09-29 §7]. The cheapest high-leverage step: expose `after_seq` on `governance/events` and approvals, and switch the Console to one cursor stream. The server already has the primitive.

---

## 8. Multi-agent and organizational structure

| Aspect | Now |
|---|---|
| Capability | The prompt renders the free-text `capabilities` CSV and teammates' CSVs (`agents.rs:2062-2067`, `http_companies.rs:1848-1858`). Grants and delegations are not rendered. Prompt and authority can still diverge in both directions. |
| Subagents | Real ledger rows (`company_os_subagent_spawns`: root, depth, idempotent key, state machine, caps 3 deep / 16 per tree, tree spend ceiling). This is **the best-built multi-agent piece.** Cancel does not walk the tree, and history stays with each child run. |
| Roles | Still a 5-variant enum plus a DB CHECK (`subagent_delegation.rs:43-49`). |
| Messaging | `agent_channel` is registered per worker run only with an attested principal. It is not in the AgentChat pinned set. There is **no `work_wake`** on a message, so recipients poll. A2A is not canonical. |
| Orchestrator | None. Dispatch is pre-assignment, and the scheduler dispatches as `skill_slug:"operator-chat"`. |
| Mailops agents | Still outside `company_agents`, budgets and kill switches. |

**Redesign:** [09-29 §8] stands. The order matters: compute effective capability (contract ∩ delegations ∩ tier) and render *that* into the prompt before adding any orchestrator. An orchestrator that routes on prose capabilities would make routing as unreliable as the prompt.

---

## 9. Memory, knowledge and continuity

| ID | Status | Evidence |
|---|---|---|
| M1 task notes | **PARTIAL** | Worker own-task and sibling notes are fenced (`http_worker.rs:3697-3750`), and so is the AgentChat handoff (`agents.rs:2517`). **NEW (P1) bypass [verified]:** `llm_ctx_note_is_harness_overlay` trusts `meta.kind=="harness_overlay"` (`agents.rs:2217-2225`), and overlay notes render **unfenced** as "Task-local harness overlay" (`:2488-2509`). `POST /tasks/:id/stigmergic-note` stores caller `meta` after `redact_value` only (`http_tasks.rs:913-916`). The built-in agent task tool does not send `meta` (`src/tools/company_os_tools.rs:3921-3922`). Any direct HTTP caller with task-mutation authority can mint an unfenced, prompt-level overlay. That includes an agent with a shell or HTTP tool and a principal token. Sibling notes still propagate with no admission. |
| M2 202 as created | **FIXED** | `company_os_tools.rs:2525-2533`. |
| M3 retrieval trust labels | **STANDS** | `memory_engine.rs:2195-2290`. |
| M4 learnings not fed back | **STANDS** | Qualified learnings exist only as a list endpoint. |
| M5 | **STANDS** | `consolidate_memory` is test-only. `EnhancedPersonalAgent` loads `MEMORY.md` from console paths (`enhanced_agent.rs:925`). Honcho is flag-gated (UNVERIFIED whether enabled). |

**Redesign:** [09-29 §9] stands. For the bypass: the overlay classification must come from the dedicated overlay route (`http_tasks.rs:1156`, which already writes `actor`/`artifact_kind`). The generic note route must strip or reject `meta.kind=="harness_overlay"` and reject a claimed `actor=="harness_overlay"`.

---

## 10. Stack, extensibility, ownership of complexity

The 09-29 diagnosis holds. Two observations from the last 24 hours belong here because they are *process* evidence about complexity ownership:

1. **The project's "a fix landed" signal is unreliable.**
   - 984452f0 fixed truncation in a crate the prod path does not use.
   - 0c0da6bd gated the outbox but not the catalog.
   - The task-note fence was added beside an older overlay branch that skips it.
   - The mailops fix shipped to the repo copy while launchd runs a stale deployed copy.
   - Two fix branches carry root-crate code that was never compiled, because there was no disk to compile it.

   Each fix was correct where it was applied. The defect is that the system has **multiple implementations of the same invariant** (two transports, two send paths, two note renderers, two mailops copies), so a fix lands in one and the claim is made for all. That is the dual-authority problem showing up in the code itself.
2. **Verification capacity is the binding constraint.** CI runs 3 of 46 sqlx test files (per the 09-30 repo review). Root checks die on disk. A Company OS whose invariants live in SQL needs those tests to be required gates. Otherwise every item below is "UNCOMPILED / UNRUN".

---

## 11. Observability, limits, safety

### Failure-mode table (deltas from 09-29 in bold)

| Failure | Now |
|---|---|
| Hostile inbound email instructs an agent | Untagged into the spec. Notes are now fenced, except **via the overlay meta bypass**. The send is gated via the gateway, but **not via a catalog Gmail tool**. **P0** |
| Agent self-approves (mailops) | **No MCP path. A shell-capable agent can still pass the TTY gate or import `decide`.** P1 |
| Agent approves another agent's gateway send | **Possible: `SCOPE_TOOLS` decider with no human check.** **P0** |
| Agent trains its own HITL gate open | **Possible: 3 self-attested overrides then `auto` then Allow.** **P0** |
| Operator hits the kill switch | Admission stops. Live runs continue. **AgentChat is not gated at all.** **P0** |
| Parent run cancelled | Children continue. **Non-`hsm` lanes ignore cancel entirely.** P0 |
| Client disconnects mid-chat | **The thread is wedged for up to 24h.** P0 (fix off-main) |
| Crash after `automation_jobs` claim | **Job stranded forever.** P1 |
| 4 slow runs anywhere | **Every tenant's LLM work queues unbounded; leases can lapse.** P1 |
| Junk bearer through the Console proxy | **Reads every tenant.** P0 (fix off-main) |
| CRM timeout after provider commit (mailops) | **Fixed: `reconcile_required`.** |
| Memory append quarantined | **Fixed: tool says NOT stored.** |
| Crash with leased work; two workers on one task | OK, unchanged |

### Forensics delta

Since 09-29, a gateway email now has a digest-bound approval row. A catalog-tool email still has only a claim row and a `SCOPE_TOOLS` delegation, with no human decision to point to. Tamper evidence is unchanged: append-only triggers, no chain, and checkpoint/anchor code with zero callers. That last point is worse than having none, because docs and code *look* tamper-evident.

---

## 12. Philosophy check and ranked findings

**Is it a Company OS?** It is closer than yesterday at the edges that were named, and unchanged in the structure underneath:
- The core's effect machinery (claim, settle, `reconcile_required`, digest-bound grants, narrowing delegations, subagent ledger) is real systems software.
- What is still missing is the property that makes it an *OS*: **one authority per invariant.** Every P0 below is a second implementation of something the core already does correctly in one place:
  - a second send path;
  - a second approver kind;
  - a second note renderer;
  - a second transport;
  - a second cancel reader set;
  - a second kill switch;
  - a second company world in SQLite.
- The game-engine framing still applies. The world is authoritative only for entities that have exactly one code path to mutate them.

### Ranked findings at HEAD c8ca7073

| # | Sev | Finding | § | Change vs 09-29 |
|---|---|---|---|---|
| 1 | P0 | Catalog sends (`company_tool_call` → Executor/OpenAPI) need no human approval; the effect class comes from the wrapper | 6 T0 | **NEW** |
| 2 | P0 | Company kill switch never reaches AgentChat; no stop reaches live runs; cancel is honoured only on the `hsm` lane | 3, 11 | **Wider** |
| 3 | P0 | Any `SCOPE_TOOLS` principal (including another agent) can decide a gateway/tool approval; no human-principal constraint | 4 C4 | **Raised** |
| 4 | P0 | Agents can ratchet their own HITL preference to `auto` → Allow | 4 G3b | **Raised** |
| 5 | P0 | Console CLI proxy plus transport-only reads: a junk bearer reads every tenant | 1, 7 | Stands (fix off-main, uncompiled) |
| 6 | P0 | Chat disconnect wedges the thread up to 24h (no settle-on-drop) | 3 H2 | Stands (fix off-main) |
| 7 | P0 | Live company truth (obligations, invoices, cases) only in mailops SQLite; one same-volume backup | 2 A2 | Stands |
| 8 | P0 | Journal derived from mutable rows; no state-at-T; checkpoints and anchors are dead code | 2 A1 | Stands |
| 9 | P1 | Mailops human gate is TTY + "APPROVE" with a free `--by`; deployed launchd copy is stale and pre-fix | 4 G1 | Downgraded from P0 |
| 10 | P1 | Unfenced overlay via `meta.kind=="harness_overlay"` on the generic note route | 9 M1 | **NEW** |
| 11 | P1 | Five conversation holders; the hash-chained one is unused by AgentChat | 2 | **NEW** |
| 12 | P1 | Global 4-permit LLM semaphore, unbounded wait, acquired after the lease starts | 3 | Sharpened |
| 13 | P1 | Prod transport sends no `max_tokens` / `tool_choice` and ignores refusal; the fix went into an unused crate | 5 | Sharpened |
| 14 | P1 | Scheduler-dispatched `risk_level=high` runs are never Ralph-reviewed | 5 | **NEW** |
| 15 | P1 | Auto-suspend denies tools but leaves the loop spending | 3 | **NEW** |
| 16 | P1 | `automation_jobs` has no lease; `prepared` effects have no sweeper | 3 | Stands |
| 17 | P1 | No process instances; routing is pre-assignment; global dispatch cap | 3 X3–X5 | Stands |
| 18 | P1 | NULL agent budget unbounded | 4 G6 | Stands (fix off-main) |
| 19 | P1 | Auditor: no central viewer guard, no cursor, no export; Console approvals-decide route 404s on `hsm_console` | 7 | Stands |
| 20 | P1 | MCP-server `confirm:true` is self-asserted; inbound webhooks untagged and un-deduped | 4, 6 | Partly new |
| 21 | P1 | Learnings never reach workers; retrieval has no trust labels | 9 | Stands |
| — | Fixed | Mailops decide tool and expiry; CRM claim deletion; gateway email approval; memory 202 wording; gateway policy writer | — | **FIXED** |

---

## 13. Prioritized changes

Ordered by leverage. Each item removes a class of failure, not an instance.

### Land what already exists (no new design; blocked on compile and test capacity)
1. **Free disk, get the root crate compiling, and make the sqlx suites required.** Then merge, with red-proofs, `fix/lb1-lb2-trust-boundary` (#5), `fix/harness-gaps-wave1` (#6), and `fix/buyer-gaps-2026-09-30` (cancel tree, #18). Three P0/P1s are written and waiting on verification, not on design.
2. **Redeploy mailops** (`scripts/deploy-mailops.sh`) so launchd stops running the pre-fix copy, and commit its 21 dirty files.

### One invariant, one implementation (the omp → omp² step at company scale)
3. **Effect class from the target.** `company_tool_call` / `tools_batch` resolve the catalog descriptor's governed effect and take the stricter of wrapper and target. `external_mutation` consumes a grant inside the claim transaction, sharing one function with `gateway.rs`. This fixes #1 and every future wrapper.
4. **Human-only deciders, by SQL constraint.** Every approval table's decide path requires `decider_principal_kind='human_membership'` with `status='active'` and role ≥ the request's declared authority. HITL `record_override` gets the same constraint, plus required signatures, and learned flips only *propose*. Mailops `approval-decide` calls this route instead of writing its own SQLite. This fixes #3, #4 and #9 and collapses G4 toward one ledger.
5. **One stop, one tree.** Every run is registered in a company-rooted cancellation tree. Every lane, including chat, `hsm_auto` and `external_adapter`, observes it. `stop(company)` sets the policy, cancels the tree, closes the company's semaphore share, and writes one receipt. Chat admission goes through `lock_company_capacity_tx`. Auto-suspend cancels instead of denying. This fixes #2 and #15.
6. **One transport.** Route prod chat through `hsm-agent-provider-http`, with `max_tokens`, `tool_choice`, and stop and refusal reasons, or delete it. Wire the capability registry there. This fixes #13 and removes about 10 sniffing sites.
7. **One note renderer.** The overlay classification comes only from the overlay route. The generic route rejects `meta.kind`/`actor` = `harness_overlay`. This fixes #10.

### Make the company one world
8. **Invert the journal for approvals, budgets and policy, then tasks and chat.** Make `chat_thread_messages` a fold. Add a `company_journal` view with a global sequence and chain. Schedule `ledger_checkpoints` and the anchor submitter, or delete them.
9. **Absorb mailops** (obligations, invoices and cases become Postgres aggregates, or mailops becomes a pure actor behind Company OS routes). Its roles become `company_agents` rows. Until then, back it up off-volume with more than one generation.
10. **Process instances plus per-company fair dispatch plus per-company semaphores.** Split the serial tick. Give `automation_jobs` a lease and add a sweeper for `prepared` effects.

### Make every view a projection
11. Per-device passkeys as the device identity. A viewer guard in the admission extractor. `after_seq` on governance and approvals, with the Console on one cursor stream. A signed audit export. Generated TS types. Mount or remove `/api/approvals/decide` for `hsm_console`.
12. Close the learning loop. Render provenance in retrieval. Default Ralph review for scheduler `risk_level=high` work.

Items 1–2 are operations, not engineering. Items 3–7 each delete a second implementation of an invariant the core already gets right once. That is where most P0s go away. Items 8–10 are what earn the name.

---

## Appendix: reviewer-verified evidence (this session, at HEAD)

| Claim | Location |
|---|---|
| Gateway email consumes an approval | `src/company_os/gateway.rs:29-39`, `:799` (`admit_approval_tx`) |
| Catalog wrapper is `database_mutation` | `src/tools/mod.rs:625-626`, `:640` (`=> "database_mutation"`) |
| Approval effect classes | `src/tools/registry.rs:792-800` |
| `company_tool_call` not call-sensitive | `src/tools/registry.rs:756-769`, `:2184` |
| Catalog route: `SCOPE_TOOLS`, pause test-only | `src/company_os/tool_catalog.rs:~1561-1577` |
| Proxy injects host bearer for any token | `web/company-console/app/lib/cli-proxy-server.ts:8-20` |
| Reads are transport-only (fix off-main) | commit a5c398a0 message (`git show a5c398a0`) |
| Overlay meta bypass | `src/company_os/agents.rs:2217-2225`, `:2484-2509`; `http_tasks.rs:913-916`; `src/tools/company_os_tools.rs:3921-3922` |
| Chat never reads the company kill switch | `git grep kill_switch\|lock_company_capacity_tx\|autonomy_enabled HEAD -- http_companies.rs agent_chat_queue.rs agent_chat_completion.rs`: no hits |
| Heartbeat abandons on first error | `src/company_os/http_worker.rs:2481-2493` |
| No `max_tokens` / `tool_choice`; `length` only | `src/company_os/agent_transport_adapter.rs` (0 hits), `:1174` |
| Scheduler body defaults (no Ralph) | `src/company_os/http_ops.rs:3910-3916` |
