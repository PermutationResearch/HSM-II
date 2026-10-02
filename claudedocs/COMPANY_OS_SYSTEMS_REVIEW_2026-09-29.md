# Company OS systems review: company-scale postmortem and redesign blueprint (2026-09-29)

**Target:** HSM-II Company OS as a *company runtime*. It covers tasks, agents, memory, approvals, money, integrations, operator surfaces and long-running work across every process that holds company truth. That includes the out-of-repo `velora_mailops` Python/SQLite MCP server, which backs the live Gestion Velora company.

**Companion document:** `claudedocs/HARNESS_SYSTEMS_REVIEW_2026-09-29.md` reviewed the *session* harness: the AgentChat turn loop, the unwired `session_kernel`, the 20-row history, the no-op observer, and tool cancellation. Those findings are cited here as `H-§n` and are not repeated. This document is the layer above: the company as a multi-actor system.

**Method:**
- Seven read-only evidence sweeps (sonnet): state, organization/orchestration, memory, governance, integrations, operator surfaces, and limits/forensics.
- Then direct source verification by the reviewer of every P0 claim and the load-bearing P1 claims.
- Nothing was built, run, or mutated. No test was executed. No live database was queried by the reviewer. One sweep read row counts from the mailops SQLite file read-only.

**Claim status:**
- **[verified]** means re-read at the cited location by the reviewer in this session.
- Unmarked claims come from a sweep and were not independently re-read.
- **UNVERIFIED** means an inference that nobody confirmed.
- The tree is shared and dirty. Cited regions of `http_ops.rs` and `http_worker.rs` fall outside their modified hunks unless noted.

**Missing pieces, stated rather than invented:**
- The text of *The Harness Playbook* is not in this repository. Principles below come from the review brief.
- `external/company-os-desktop` (Zeron) was sampled, not reviewed.
- Production deployment configuration (which features, which env, whether WAL archiving is on) is not observable from the tree.

---

## 0. Verdict

**It is two systems wearing one name.**

**System A is the Rust/Postgres core, and it is real systems software.** It has:
- per-aggregate event streams for about 37 kinds, with append-only triggers;
- an approval ledger with separation of duties, digest binding, single-use grants and TTLs;
- delegations that narrow by construction, enforced at the row-trigger level;
- claim-before-execute for catalog tools, with `reconcile_required` on ambiguity;
- leased, generation-fenced, reclaimable worker runs;
- budget admission that fails closed;
- a mutation-admission ratchet pinned at 0 unclassified routes.

**System B is where the company actually operates**, and it is a while-loop-in-a-trenchcoat:
- It is the mailops MCP server: 4,354 cases, 40 invoices, 22 obligations, deals, and 369,360 audit rows in a SQLite file under `~/Library/Application Support`.
- It sits beside host-level Outlook/Teams/SharePoint tools.
- Its approval gate can be approved by the same agent that proposed the action.
- "Never send / never pay" is skill prose.
- A CRM write that times out releases its claim and can be executed twice.
- The core cannot see any of it, rebuild any of it, or stop any of it.

**The inversion is the headline finding.** Rigor is concentrated where effects are *internal* (task rows, memory rows, tool-catalog calls). Convention governs where effects are *external and irreversible*: email to clients, CRM writes, invoices, obligations.

**Across both systems, control is admission-time only.** None of the following stops work that is already running:
- the kill switch;
- agent pause;
- company resilience "restricted";
- run cancel for a parent.

There is no company-wide journal from which company state can be materialized. The per-aggregate journals are *written by triggers off the mutable rows*, so the projection is the authority and the journal is its shadow.

---

## 1. Design envelope: the four company-scale stress cases

| Case | Verdict | Deciding evidence |
|---|---|---|
| Multiplexed company workspace (many agents plus humans on one ledger) | **PARTIAL** | DB-level claim exclusivity is real: row lock, then policy lock, then `uq_agent_runs_one_canonical_running_per_task`. Four other things break it: stigmergic notes cross-contaminate sibling tasks (§9 M1); the global dispatch cap starves tenants (§3 X5); Beads, Postgres and mailops each hold a different "task"; SOPs live in one browser's localStorage. |
| Remote / multi-device operator | **FAILS for web and phone; PASSES for CLI** | The CLI has an `--after-seq` cursor and 1h rotating scoped tokens. On the Console path, "device-bound" human auth binds to the **Console server host's** keychain (`web/company-console/app/lib/device-key-store.ts` is `server-only` **[verified]**), so phone, laptop and teammate collapse to one device identity. Chat idempotency is a process-local `Map` unless Upstash is configured. There is no PWA or mobile path for the Console. |
| Spectator / auditor (board, investor, compliance) | **FAILS as a product** | The `viewer` membership role exists, but the sweep found no viewer-specific enforcement in `src/company_os`. `governance/events` caps at 200 rows with no cursor. There is no server-side audit export. `VerifiedRunExplorer` shows a *TypeScript-computed* verdict, not the server's. Live attach is single-host and *writes* a ledger receipt on every attach. |
| Factorio / autonomous factory (multi-day, untrusted input, partial failure) | **FAILS** | No process-instance abstraction for multi-day work (§3 X3). Kill switch and pause do not stop live runs (§11 L1) **[verified]**. Inbound email and webhook text flows untagged into task specs and prompts. Outbound email can bypass approval (§4 G2) **[verified]**. No outbound rate limit. Spend has two ledgers and a check-then-act cap. |

**Diagnosis.** The core was designed around "one operator, one Console, one Postgres, Company OS tasks". The live company runs through a second stack that was built as a Claude Code plugin: MCP plus skills plus host connectors. The two meet only at a string, `kind: "mailops_waiting_reply"` in `outcome_radar.rs:484`.

---

## 2. Authoritative company state

**Principle.** There is exactly one authoritative journal per company. Every company fact is a fold of it: tasks, decisions, agents, approvals, money, obligations, client context and knowledge. Projections (rows, vectors, UIs, OpenSearch) are rebuildable. Actors (agents, skills, MCP servers, UIs) emit intents and never hold truth.

### Store inventory, condensed

| Store | Role | Append-only | Rebuildable |
|---|---|---|---|
| Postgres aggregate event tables (about 37 kinds, e.g. `company_task_state_events`) | Journal, **written by triggers** off projection writes | yes | drift *detection* only |
| Postgres projections (`tasks`, `goals`, `company_agents`, `company_memory_entries` and others) | **De facto authority** | no | no |
| `governance_events_stored` | Receipt log with free-text `action` and 269 insert sites | yes, not hash-chained | not a state journal |
| `run_execution_events`, `spend_events` | Execution and spend ledgers | yes | n/a |
| `company_approval_requests`, `budgets`, `company_autonomy_policies`, `company_llm_gateway_policy` | Mutable authority, no event stream | no | no |
| `company_invoices` / `orders` / `customers` | Upsert-over copies of an external source | no | no |
| **mailops SQLite** (cases, invoices, obligations, deals, approvals, agent roles, budgets, playbooks) | **Independent authority, outside the repo** | no (FTS triggers only) | no; last backup dated 2026-07-18 per sweep |
| Beads (`.beads/`) | Authority for engineering tasks; mailops and the Next tier also shell to `br` | UNVERIFIED | Postgres holds a correlation projection |
| Company pack files (`~/.hsm/company-packs`) | Authority for initial agents and skills; one-shot import, `DO UPDATE` overwrite | hash-locked | no |
| Browser localStorage `hsm.ii.custom_sops.v1:<company>` | **Sole store of custom SOPs** **[verified]** | no | no |
| `approvals.json`, `memory/task_trail.jsonl`, `hyper_graph.json`, `world_state.bincode` | Legacy or local authorities | mixed | no |

### Findings

**A1 (P0). The journal is derived from the projection, not the other way round [verified].**
- `migrations/20260809100000__task_state_event_sourcing_foundation.sql` installs `BEFORE INSERT/UPDATE/DELETE` triggers on `public.tasks` (lines 123, 198, 279), plus an append-only guard on the event table (304).
- The header states that existing rows become version 1 and "History before this migration is not invented".
- The event stream is therefore a side effect of 91 `UPDATE tasks` sites. It is not the thing those sites are written against.
- The only "rebuild" is `company_*_projection_drift()`, which *flags* disagreement.
- Consequence: the core can answer "has this row drifted from its journal?", but not "what was the company at T?" for anything outside the 37 aggregates, nor for anything before 2026-08-09.
- This is the company-scale version of H-S7: CRUD plus change-data-capture, called event sourcing.

**A2 (P0). The live company's operational truth is invisible to the core.**
- The mailops SQLite database holds cases, invoices, obligations, deals, approvals, agent roles, budgets and playbooks.
- **Obligations have no Postgres table at all.**
- Invoices exist twice with no link: mailops `invoices`, and Postgres `company_invoices` upserted over in place (`business_data.rs:1616-1626`).
- A finance question asked of Company OS answers from the wrong copy.
- Loss of the laptop file is unrecoverable.

**A3 (P1). Tasks have three authorities.**
- Beads (`bead_correlation.rs:1-10`: "Beads remain task authority for the engineering program").
- Postgres `tasks`, which is execution authority.
- Mailops cases, which also write to Beads through `br` (`beads.py:32`, workspace defaulting to `.`).
- "Is it done?" has no single answer.

**A4 (P1). Approvals live in nine places** (§4 G4).

**A5 (P1). Agent definitions live in four places:**
- the `company_agents` rows, which are event-sourced (good);
- pack `AGENTS.md` files;
- mailops `agent_roles`;
- Console `agent-templates.ts`.

In addition, `agent_definitions.rs` (markdown plus YAML: tools, MCP, context budget) has **zero callers** outside its `pub mod` line. Tool and budget declarations written in that format do nothing.

**A6 (P1). Custom SOPs exist only in one browser [verified].**
- `web/company-console/app/lib/sop-storage.ts:53-76`.
- Clearing site data deletes company procedure knowledge.

**A7 (P2). Tamper evidence has gaps.**
- `ledger_checkpoints.rs` (Ed25519 checkpoints over the dialogue chain) has **no caller outside its own module [verified]**.
- Signatures cover only four event classes. `governance_events` and `run_execution_events` are append-only by trigger but not hash-chained.
- Triggers do not cover `TRUNCATE`, and migrations use `DISABLE TRIGGER`.
- The external anchor store exists, but no production submitter was found (UNVERIFIED).

### Minimal correct redesign

1. **Invert the arrow, one aggregate at a time.** Commands append events. The projection row is written *by* the fold, in the same transaction. The existing triggers become assertions that no row changed without an event, instead of generators. Start with approvals, budgets and autonomy policy, the three mutable authorities that governance depends on.
2. **Bring mailops under the ledger.** Either:
   - (a) mailops becomes a Company OS *actor*: it keeps SQLite as a cache, and every case, obligation, invoice and approval mutation goes through a Company OS route that appends an event; or
   - (b) its aggregates are ported to Postgres aggregates with event streams.

   Obligations and invoices first. In either case, the MCP server stops being an authority.
3. **One company journal view.** Create a `company_journal` view (UNION of aggregate event tables plus governance receipts, ordered by a global sequence) with a hash chain computed at insert. "State at T" becomes a fold over it. Wire `ledger_checkpoints` to it and run it on a schedule.
4. **Delete or project the rest.**
   - SOPs go to a server table.
   - Pack files become import sources with an event.
   - `agent_definitions.rs` is deleted or wired.
   - `approvals.json` is compiled out of Company builds (H-§4).

---

## 3. Runtime and execution model (company scale)

**Principle.** Long-running company processes are first-class durable instances in the authoritative state. They have an owner, a schedule, a current step, and deadlines. They are advanced by the runtime, not by whichever agent happens to still be alive. Every piece of running work sits in one cancellation tree rooted at the company.

### Findings

**X1 (P0). The subagent tree is recorded but never walked downward.**
- `company_os_subagent_spawns` stamps `root_run_id` and `spawn_depth`, and caps count and spend under a per-tree advisory lock. That part is good.
- Cancel writes `cancel_requested_at` on one run only (`runtime_control_http.rs:76` **[verified]**). No code cancels by `root_run_id` **[verified: no grep hit]**.
- `reconcile_terminal_bound_subagent_spawns` folds finished children *up*. Live orphans are never targeted.
- Scenario: cancelling a parent leaves `worker` children mutating the workspace and spending.

**X2 (P0). Agent pause does not stop the agent [verified].**
- `patch_agent` (`agents.rs:1105+`) issues one `UPDATE company_agents SET … status` plus a receipt. It does not cancel runs, release leases or park tasks.
- Status is consulted only by the dispatch SQL.
- Stranded `in_progress` tasks reset to `open` after 30 minutes. They then sit unroutable, because dispatch requires an active agent.
- No auto-suspend exists anywhere. `company_resilience.rs:1-2` is explicitly "advisory and record-only".

**X3 (P1). There is no durable process instance for multi-day work.**

What exists:

| Mechanism | What it does |
|---|---|
| Task/dependency graph | Drained by a 15s tick |
| Replanner | Approval-gated retry and redecompose |
| `wait_poller` | Parks sensor runs as `deferred` |
| Daemon scheduler | Cron with a watermark |
| `workflow_frames` | Durable node attempts |

`workflow_frames` states "it is not another scheduler". Frames advance only while a running agent calls the route. `automation_jobs` has exactly two kinds: `sla_escalation` and `trace_router_train`. As a result, a hiring pipeline, a financial close or an obligation chase has no row that says "this process is at step 4, owned by X, due Friday". When the run that was advancing it dies, the stale reconciler covers `research_dag` only, and it *fails* those workflows rather than resuming them.

**X4 (P1). Routing never chooses; it executes a pre-assignment.**
- `canonical_auto_dispatch_eligible_tasks` (`http_ops.rs:3803` **[verified]**) selects tasks whose `checked_out_by`/`owner_persona` names an active agent.
- Email tasks get `owner_persona = management.worker_persona`, one persona per connector (`gateway.rs:241,337`).
- There is no capability match, no load balancing and no DRI lookup. `dri_assignments` is CRUD-only and never read by dispatch.
- The skill-aware legacy dispatcher is `#[allow(dead_code)]`.
- There is no Orchestrator component. Company-scale coordination consists of the tick, the replanner and humans.
- That is *better* than "ask the LLM which agent to spawn", because it is deterministic. But it means the org chart and DRI tables are decoration.

**X5 (P1). One global dispatch cap for all tenants [verified].**
- `HSM_FRONTIER_MAX_DISPATCH` defaults to 3 per 15s tick across **all** companies, ordered by `priority DESC, updated_at`.
- One company's high-priority backlog starves every other company.

**X6 (P2). One tick, about 25 jobs, run serially.**
- `automation_tick` (`http_ops.rs:2821-3000`) serially runs: SI cycle, dream routing, kill criteria, nightly export, SLA, resilience reconcilers, then dispatch.
- A slow step delays dispatch.
- Pausing any one loop requires a process-wide env var and a restart, which also stops dispatch.

**X7 (P2). Ralph review is off for unattended work and not resumable.**
- The scheduler builds the worker body with `..Default::default()`, so `ralph_iterations = 0` and the reviewer is skipped.
- Iteration state is in local variables, so it is not resumable.

Session-level runtime findings (tool cancellation, twelve run APIs, Docker without limits) are H-§3.

### Minimal correct redesign

1. **`company_process_instances(process_id, definition_ref, owner_agent, dri, step, state, next_due_at, root_run_id)`, with an event stream.**
   - The daemon scheduler wakes instances whose `next_due_at` has passed.
   - An instance spawns a run for its current step. The run's terminal event advances the instance.
   - `workflow_frames` becomes the step representation, and the scheduler, not a live agent, drives it.
   - Obligations, close, hiring and campaigns are process definitions.
2. **Cancellation is a tree walk.**
   - `cancel(run)` marks the run and every descendant by `root_run_id`.
   - `pause(agent)` cancels that agent's live runs and returns its tasks to a routable state with a receipt.
   - `stop(company)` is §11's single control.
3. **Routing is a pure function over data:** `route(task) = dri(task.domain) ∪ capability_match(task) → agent`. It is journaled as a `routing_decided` event. Persona-per-connector becomes the fallback.
4. **Fair dispatch:** cap per company (from `company_autonomy_policies.max_concurrent_runs`), then round-robin across companies.
5. **Split the tick:** each loop is its own supervised worker with a per-loop, per-company pause flag stored in the DB.

---

## 4. Control plane and governance

**Principle.** Policy lives in the host, as data, with one arbiter. Irreversible company actions (send, pay, sign, publish, delete) require a runtime-enforced approval. The approval is bound to the exact payload, decided by an authenticated principal distinct from the requester, and expires. Prompts may *describe* policy; they never *are* policy.

### Findings

**G1 (P0). The mailops approval gate is self-approvable [verified].**
- `velora_mailops/sales_mcp.py:226,503` exposes `sales_approval_decide` on the same MCP surface as `sales_write_propose` and `sales_approved_execute`.
- `agents.py:330-352` `decide(...)` takes `decided_by` as a caller-supplied string. It checks only `status=='pending'` and the argument hash.
- `approval_requests` has **no `expires_at`** (`database.py:446-463` **[verified]**).
- The same pattern applies to `call_session_approved_execute` and `call_outcome_approved_execute`.
- These tools are visible to the reviewing agent in this very session.
- The only real barrier is the host client's per-tool permission prompt. That prompt is not part of the design and not in any ledger.
- The audit row will say `decided_by: "owner"`.

**G2 (P0). Outbound email approval is written, never read [verified].**
- `send_requires_approval: true` is written at `gateway.rs:655` and `email_control_plane.rs:383`. There are zero readers in `src`, `crates` or the Console.
- The gateway outbound path checks `outbound_enabled`, mutation admission and idempotency, then queues.
- On the mailops side, `ALWAYS_APPROVAL_ACTIONS` (`reply.send`, `payment.execute`, `mail.delete`, `price.accept`) is consulted only when *proposing*. The actual send goes through host `outlook_send_mail` / `outlook_send_draft` / `outlook_trash_thread`, which never consult any approval table.
- About 53 "never send / approval-only / only after" statements across 19 mailops skill files have no runtime enforcer.

**G3 (P1). Autonomy tiers do not exist as enforced data.**
- `company_agents` has no draft/send/pay tier.
- `hitl_scheduler.rs` (per-user, per-action `auto` / `always_ask` / `ask` preferences) is consumed only for WebAuthn override signing and a router mount **[verified]**. No pay or send path reads it.
- Its preferences auto-flip after 3 same-direction overrides. Autonomy can therefore *ratchet up by learning*, with no human setting it.

**G4 (P1). There are nine approval systems with nine binding strengths:**
- `company_approval_requests`, which is good: digest-bound, `decided_by <> requester`, 900s single-use grant;
- `paused_approval` resume, with no digest and no TTL at that site;
- extension effect approvals;
- review-delivery approvals;
- analytics query approvals;
- `approvals.json`;
- HITL preferences;
- mailops `approval_requests`;
- `governance_events` as a receipt log.

`governance_events.action` is free text written from 269 sites. There is no closed vocabulary to query "every approval for irreversible action X".

**G5 (P1). Company brakes are four disjoint mechanisms, and one has no writer [verified].**
- `company_llm_gateway_policy` (the LLM kill switch and per-company spend caps) has **no INSERT or UPDATE anywhere in `src` or `crates`**. `RUNTIME_GUARDRAILS.md:199` admits this. Changing it is raw SQL, not journaled.
- The other three brakes:
  - `company_autonomy_policies.kill_switch`, which is admission-only;
  - env-based worker kill switches, which need a restart;
  - extension kill switches.

**G6 (P2). Agent budget authority is weaker than company budget authority [verified].**
- `agent_hooks.rs:370` computes `cap = budget_monthly_cents.unwrap_or(0)`, and enforcement is `cap > 0 && …`. NULL or 0 means unbounded.
- A principal holding `company_os:policy` can un-cap an agent via PATCH without owner/admin rank.

**G7 (P2). Scopes and roles:**
- Delegation scopes are about 20 strings plus `*`. There is no `send`, `pay` or `sign` scope, so irreversible effects ride on `company_os:tools` or `company_os:connectors`.
- The owner/admin predicate `lower(role) IN ('owner','admin') AND adapter_type IS NULL` is copied into 10+ SQL sites.
- `20260930010000`'s own header lists 12 routines that still check owner/admin by token, name or seed.

**What is genuinely good:**
- `tool_call_approvals.rs` enforces separation of duties by construction.
- Sub-delegation narrows via row trigger (`20260807110000`).
- Model-backed agents cannot hold owner/admin.
- A missing capacity policy refuses instead of allowing.
- The mutation-admission ratchet is honest about what it does not prove.

### Minimal correct redesign

1. **One approval ledger**, `company_approval_requests` extended with `effect_class ∈ {send, pay, sign, publish, delete, external_mutation}`, `expires_at`, `payload_digest`, and `decider_principal` (an authenticated human membership id, never a string).
   - Every executor of an irreversible effect calls `consume_grant(effect, digest)` in the same transaction as its claim. This includes the gateway outbox, the CRM adapter, mailops execute and the invoice sender.
   - No grant means no effect. That is a structural refusal, not a prompt.
2. **Remove `*_approval_decide` from every agent-visible MCP surface.** Decisions come only from a human-authenticated route: Console or CLI device flow.
3. **Take host-level send tools off the path for company work.** Either:
   - route email through the gateway outbox (which then enforces §4.1); or
   - wrap host send in a Company OS tool that consumes a grant.
4. **Autonomy tier as a column:** `company_agents.autonomy ∈ {observe, draft, act_reversible, act_irreversible}`. It is checked by the same `consume_grant` call. A tier *below* the effect class means a grant is required. A tier at or above it still journals. Learned HITL preferences may *propose* a tier change as an approval; they never apply one.
5. **Governed writer for the LLM gateway policy**, using the same transaction and receipt pattern as admission control.

Session-level control-plane items (the missing Director, refusals killing turns, env mutation) are H-§4.

---

## 5. Inference layer (multi-model company)

The session-level findings are H-§5 and they dominate:
- the capability registry is unwired;
- about 30 `model.contains(...)` sites;
- no `finish_reason` handling;
- `max_tokens` fixed at 4096;
- nondeterministic tool order.

Company-scale additions from the sweeps:

- **Harness-internal work is mostly cheap, which is right.** It includes:
  - deterministic routing (§3 X4);
  - an extractive zero-model summarizer;
  - a regex-based operator turn router (15 patterns, with a parity fixture against Rust);
  - an OpenJEV judge.

  The exception is the Next tier's **companion narrator**: a second LLM that writes transcript text no agent produced (H-V5), plus an LLM chat-safety classifier that runs only in Next (H-V6).
- **Per-company model choice is one row.** There is no per-agent or per-process model policy. A model swap changes embedding space (fenced correctly: old vectors go cold), but stored memory facts carry no model or prompt version (§9 M5).
- **Two spend meters for inference** (§11 L2). A dashboard mixing them can disagree with the cap that actually refused.
- **Corrective inference at company level is absent.** Decision episodes and qualified learnings are recorded and replayable, but never injected into a worker prompt (§9 M4). The company does not learn from its own verified outcomes at run time.

**Redesign:** H-§5 items 1–6, plus per-agent model policy as a row in the sealed contract layer (the agent layer is missing today, per H-C7).

---

## 6. Tool surface and integrations

**Principle.** Integrations are deep, typed builtins that go through the ledger:
- claim before the external call, with a provider idempotency key;
- settle after, with `reconcile_required` on ambiguity;
- untrusted-content tags on every inbound payload;
- one revoke-all path.

### Integration map

| Integration | Process | State | Idempotent external call | Credentials |
|---|---|---|---|---|
| Native connectors (Gmail, Slack, Notion, Stripe, GitHub, M365) | Rust | Postgres | n/a | AES-256-GCM, AAD-bound (good) |
| OpenAPI tools | Rust | Postgres | key forwarded as `Idempotency-Key` (good) | just-in-time |
| executor_mcp (Gmail, Google Ads via local Executor) | Rust bridge plus external process | Postgres; **tokens outside Company OS** | key forwarded | Executor-owned |
| registry_mcp (operator-added servers) | Rust child process | Postgres | **key required but never forwarded** | env refs from daemon env |
| mailops sales/CRM/calls/funding/obligations | **Python, SQLite, outside the repo** | SQLite | own `operation_id`; CRM claim **deleted on exception** | Keychain via argv; base64 `secrets.json` fallback |
| Outlook/Teams/SharePoint | host connector | Microsoft | none | vendor |
| Invoicing (pdfcn/Forme) | TS CLI | render only; status in mailops | none | n/a |

### Findings

**T1 (P0). A CRM write can double-apply [verified].**
- `velora_mailops/crm.py:164-174` inserts the claim, calls the provider with a 20s timeout, and on `except Exception` runs `DELETE FROM crm_tool_executions WHERE approval_id=? AND result_json=''`.
- A timeout after the provider committed therefore frees the approval for re-execution, and no provider idempotency key is sent.
- A crash after the claim leaves an empty row that reports "in progress" forever.
- Contrast with the core: `governed_effect.rs` settles the same situation as `reconcile_required` and never replays.

**T2 (P1). Inbound payloads enter prompts untagged.**
- Webhook and trigger payloads are appended raw under `## Trigger event` in `tasks.specification` (`trigger_delivery.rs:244-255`), with secrets redacted but no trust label.
- Mailops outputs and catalog tool results carry no untrusted marker.
- Combined with G2 and M1, this is a complete injection-to-effect path. Not traced end-to-end, so UNVERIFIED as a single run; each link is verified or sweep-reported.

**T3 (P1). MCP registry `env_refs` can pull any daemon env var into a child, including `HSM_COMPANY_CREDENTIALS_KEY`, the master key for every company's vault.**
- `validate_env_ref_name` checks only the character set (`mcp_registry.rs:742`).
- The trust digest excludes `env_refs`, and register and trust require the same scope.
- `env_clear()` in the child is good, but it clears *before* injecting exactly what was asked for.

**T4 (P1). There is no revoke-all.**
- Per-grant revoke exists.
- There is no "disable every connector for this company", no provider-side token revocation, and no "revoke credential and cancel dependent runs".
- The master key is one env var. Rotation reads old keys, but no re-encrypt job was found (UNVERIFIED).

**T5 (P1). Mailops credential hygiene:**
- the secret is passed in argv to `security add-generic-password -w` (visible in `ps`);
- the base64 file fallback;
- CRM child MCPs get `dict(os.environ)`.

**T6 (P2). Webhook deliveries have no dedupe, so a replay creates duplicate tasks.** The shared secret is accepted in the JSON body.

**T7 (P2). Four effect vocabularies:**
- registry: `propose_only | read_only | effectful`;
- governed: `external_mutation | …`;
- mailops: MCP hints, with `idempotentHint` defaulting to true for writes;
- the H-T4 builtin tables.

The MCP surface is 1,294 hand-written lines of zod. Discover-then-describe-then-call ordering is caller-asserted in `flow`, not server-enforced.

**What is good:** catalog claim-before-execute with descriptor and catalog digests re-verified at dispatch; the AAD-bound vault; member-owned accounts whose grants lapse with membership; unvetted MCP tools starting `propose_only`; a 401 never replaying.

### Minimal correct redesign

1. Every integration mutation goes through `prepare_catalog_effect` then `consume_grant` then the external call with a provider idempotency key then settle. A failure after dispatch settles as `reconcile_required`, **never** deletes the claim.
   - Mailops CRM adopts this or is proxied through the catalog.
   - `registry_mcp` drops its idempotency requirement or passes the key in `_meta`.
2. Add a `trust: {source, taint}` field on every inbound payload and every tool result, rendered as a fenced block. An effect in a turn that has consumed tainted content requires a grant (§4.1).
3. `env_refs` gets an allowlist that excludes `HSM_*` / `DATABASE_*` and is included in the trust digest. Registering and trusting require different principals.
4. `revoke_company_connectors(company)` marks every account `revoked`, calls provider revocation where supported, and cancels runs holding those grants (§3 cancellation tree).

---

## 7. Interface and operator experience

**Principle.** Every view is a pure projection of the company journal, with a sequence cursor, under an authenticated principal. There is one control plane, and the UI tier holds no policy. Auditor views are first-class, paged and exportable.

### Findings

**V1 (P0). "Device-bound" human auth binds the Console server, not the human's device [verified].**
- `device-key-store.ts` is `import "server-only"` and stores one keypair in the host keychain under `com.hsmii.company-os.device-identity`.
- The Rust side is strong (proof of possession with a nonce, 1–60 minute principal tokens). The key it checks, however, belongs to whoever runs the Console process.
- Every browser on a hosted Console is the same device. Per-device revocation and "which device approved this" are both impossible.
- The alternative mode is one shared `OPERATOR_SECRET` plus the host bearer upstream.

**V2 (P1). The auditor is not a product.**
- The `viewer` role exists, but there is no viewer enforcement in `src/company_os` beyond approval eligibility.
- `governance/events` caps at 200 rows with no cursor.
- There is no server audit export. Board minutes render client-side.
- The verified-run verdict is computed in TypeScript from hard-coded `REQUIRED_EVIDENCE` (`verified-task-run.ts:125,688`) instead of consuming the server's `quality-verdicts`.

**V3 (P1). The Next tier is a second control plane.**
- `agent-chat-server.ts` (4,989 lines) and `agent-chat-stream-server.ts` (3,074 lines) hold turn routing, host-model binding, a safety classifier, idempotency, and council deliberation.
- It also spawns `br`/`bv` (`beads-viewer/route.ts`, 2,278 lines, with a POST that mutates), `python`, and `container`.
- A hosted, horizontally scaled Console loses idempotency and sees a different Beads ledger per host.

**V4 (P1). There are no generated contracts.**
- There is no ts-rs, specta or utoipa. `hsm-api-types.ts` has 88 hand-mirrored types ("keep in sync with Rust handlers").
- There are 161 `SAFETY:` casts, 54 mirrored structs in Zeron's viewport crate, and 57 hand-written JSON schemas.

**V5 (P1). Queue starvation at the human boundary.**
- The approvals inbox shows `limit=30` and runs show `limit=50`, polled every 10–20s with no paging.
- Under factory load, the *oldest* waiting approval is the one that falls off the screen.

**V6 (P2). Other issues:**
- Execution profile and power mode are per-browser cookies, so two devices of one founder can run different routing modes on one thread.
- Free-text steer has no revision.
- Zeron has a second identity plane (WorkOS) joined only through the viewport adapter.

**What is good:**
- The CLI (`--after-seq`, device-flow tokens, rotating refresh).
- The scoped, bounded, metadata-only `traces/stream`.
- The per-thread chat lease serializing multi-device writes server-side.
- `expected_revision` on run control.
- Remote MCP defaulting to 15 read-only tools.

### Minimal correct redesign

1. **Keys on real devices.** A WebAuthn/passkey or per-browser non-extractable WebCrypto key registered as a device under the human membership, with the Console server as a relying party, not a key holder. Approvals record the device id.
2. **Viewer is a principal kind** that every mutation guard refuses by construction (one check in the admission extractor, not per route). Add `GET /governance/events?after_seq=` with SSE resume and a signed export bundle.
3. **Collapse Next into a proxy.** Move chat routing, safety, idempotency and verdicts into Rust. Delete the narrator or render it as a labelled non-agent block. Beads access goes through a Company OS route, not `spawnSync` on the web host.
4. **Generate TS types from Rust** (ts-rs or schemars → zod) and fail CI on drift.
5. **Inbox is a cursor over the approval ledger ordered oldest-first**, with a count of what is not shown.

The typed transcript and stream protocol is H-§7.

---

## 8. Multi-agent and organizational structure

**Principle.**
- Agents are elements in the authoritative tree: identity, authority, model, tools, budget and autonomy are all rows, inherited by narrowing.
- Composition is by shared journaled state, with typed messages as events in that journal.
- The orchestrator is the runtime: a scheduler plus routing plus process instances. It is not a prompt.

### Diagnosis

| Aspect | State |
|---|---|
| Agent identity | **Good.** `company_agents` is event-sourced (`20260809150000`), `reports_to` is acyclic by DB guard, privileged roles are trigger-guarded, and spend is bound to immutable `company_agent_id`. |
| Agent capability | **Prose.** Persona equals role, title, capabilities CSV and briefing rendered into the system prompt (`agents.rs:1858`). Actual authority lives in delegations and grants elsewhere. The prompt can claim capabilities the grants deny, and nothing reconciles them. |
| Subagent roles | A hard-coded 5-variant `SubagentRole` enum mapped to worker lanes, so a new role is a code change. |
| Orchestrator | **Does not exist.** Routing is pre-assignment (§3 X4). DRI is inert. |
| Communication | `agent_channel.rs` is a good durable substrate (idempotent send, delivery cursor, acks, receipts). But the tool is "NOT registered as a default tool", no scheduler wakes an agent on a message, and A2A is deprecated with no mounter. In practice agents communicate through shared task notes (§9 M1), which is the ungoverned path. |
| Lifecycle | Pause, cancel and suspend do not propagate (§3 X1, X2). |
| Two org models | Company OS `company_agents` versus mailops `agent_roles` (3 rows) and `agent_budgets`. The mailops "agents" are invisible to the Company OS org chart, budgets and kill switches. |

**Findings** O1–O3 are §3 X1, X2 and X4. **O4 (P1):** mailops agents are outside the org, so their spend, autonomy and status are unmanaged by the core.

### Minimal correct redesign

1. **An agent's effective capability is computed, not written.** `effective(agent) = contract ∩ delegations ∩ autonomy_tier`. The system prompt renders *that* set, so persona prose cannot overclaim.
2. **Register `agent_channel` for all workers.** A channel message emits a `work_wake` for the recipient, with a coalescing key.
3. **Mailops roles become `company_agents` rows** with an `adapter_type`, bringing them under budgets, kill switches and the org chart.

---

## 9. Memory, knowledge and continuity

**Principle.** Memory is layered but has one authority: journaled, admitted, provenance-bearing claims. Vectors, graphs, summaries and markdown are derived and rebuildable. Everything reaching a prompt carries a trust label. Decisions and verified outcomes are first-class and flow back into work.

**Diagnosis. The core memory system is the best-built part of the product.**
- `company_memory_entries` with `memory_revs`, admission receipts and quarantine.
- Embedding-space and source-digest fences, so model swaps leave old vectors cold instead of mixing spaces.
- A rebuildable backfill.
- Derived chunks, edges and projection.
- `latest_only` plus `valid_at` retrieval.

The problems are the paths *around* it.

**M1 (P0). Stigmergic `context_notes` are an ungoverned, prompt-feeding memory [verified].**
- Worker success writes the agent reply, truncated to 12,000 characters, into `tasks.context_notes` (`NATIVE_WORKER_SUCCESS_TASK_SQL`, `http_worker.rs:462`; `WORKER_STIGMERGIC_NOTE_MAX_CHARS`, `:3299`).
- Other writers are Ralph feedback (`:6860`), `http_ops.rs:3220`, `http_tasks.rs`, and `scenario_lab.rs`.
- They are injected verbatim:
  - the last 10 on the same task (`http_worker.rs:3657-3666`);
  - the last note of up to 5 sibling tasks under the same goal as "Related task completions (same goal)" (`:3670-3712`);
  - the last 20 in the AgentChat task addon (`agents.rs:2318-2331`).
- There is no fence, trust label, run id or admission.
- The *same* reply sent through the memory path would be quarantined (`memory_arbitrator.rs:1424`).
- This is the live cross-agent poisoning path: an injected instruction echoed in one worker's reply becomes system-prompt context for every sibling under the goal.

**M2 (P0). `company_memory_append` reports quarantine as success [verified].**
- For a non-attested caller, `create_memory` quarantines and returns `202 {memory_id: null, evidence_state: "candidate"}` (`company_memory.rs:885-903`).
- The tool returns `"memory entry created (202)"` for any 2xx (`company_os_tools.rs:2497`).
- The system prompt tells agents to use `shared` for durable facts.
- Agents believe they wrote company memory that is never retrievable, and nothing escalates the growing candidate queue.

**M3 (P1). Retrieved memory carries no trust label.**
- `build_memory_context_addon` (`memory_engine.rs:2222-2265`) renders title, date and body.
- It omits `source_type`, verified-versus-asserted state, `written_by` and `policy_version`, even though the columns exist.
- Asserted rows and human-verified revisions look identical to the model.

**M4 (P1). Decisions and outcomes are recorded but not fed back into work.**
- `DecisionEpisode::replay` is real.
- Qualified learnings are exposed only through HTTP list and bind.
- `run_failure_events` and `company_papercuts` feed the SI loop, not workers.
- `tasks/lessons.md` has no `src/` consumer.
- The company does not consult its own verified history when doing work.

**M5 (P2). Other issues:**
- Facts are not versioned by model or prompt.
- 70% of rows had no vector on 2026-09-15, and coverage depends on someone running the backfill.
- Contradiction detection covers only entity-keyed `status` tags.
- Writer-controlled `admission:*_contradiction` tags steer review labels.
- `consolidate_memory` has no non-test callers.
- The personal-agent stack (Honcho, MEMORY.md extracts written by an LLM with no admission) is a competing authority *if* deployed (UNVERIFIED).
- `src/dream`, hypergraph, `world_state.bincode` and the LCM node graph are unreferenced by `src/company_os` except `investigation_engine`.

**Continuity.** Postgres rows, leased runs, replay checkpoints, context manifests and decision episodes survive founder absence, crash and context reset. Two things do not survive:
- working memory at run end, except the ungoverned note (M1);
- mailops state, if the laptop is lost (§2 A2).

### Minimal correct redesign

1. **`context_notes` becomes a projection of admitted memory scoped to the task/goal**, or at minimum every rendered note is fenced as `untrusted: agent output from run <id>` and sibling propagation requires admission.
2. **The tool distinguishes 201 stored from 202 candidate** and says so to the model. The candidate queue gets an inbox item and an age SLA.
3. **Render provenance in retrieval:** `[verified|asserted] source=… by=…`.
4. **Inject qualified learnings for the task's domain into the worker context addon**, bounded and labelled. The decision loop closes at run time.

---

## 10. Stack, extensibility and ownership of complexity

### Measured size (sweep-run commands)

| Measure | Value |
|---|---|
| `src/**/*.rs` | 999 files, 733,981 lines |
| `src/company_os/*.rs` (top level) | 337 files, 378,592 lines; 286 module declarations |
| `crates/**/*.rs` | 106,673 lines across 31 crates |
| Binaries | 51 `[[bin]]` entries, 55 files in `src/bin` |
| Cargo features | 34 |
| Migrations | 455 |
| Rust `.route(` calls | 909 |
| Console `app/api` routes | 47 |
| Largest files | `main.rs` 15,066; `registry.rs` 9,941; `http_worker.rs` 9,105; `http_ops.rs` 8,749; `company_os_tools.rs` 8,011 |

### Cost to extend

| Change | Places touched |
|---|---|
| New `company_*` tool | About 8–10 across Rust and TS (see H-T4) |
| New subagent role | An enum change plus a lane mapping |
| New integration | 6–8 provider lists with no single registry |
| New company agent | A DB row, which is cheap and correct |
| New catalog tool (openapi/mcp/custom) | A DB row: the right cheap path |

### Diagnosis

The core **does** embrace suffering at the effect boundary. The migrations are the evidence: separation of duties, trigger-level narrowing, and claim-before-execute are each unglamorous work done properly. Complexity has been externalized in two directions.

1. **Onto core contributors.** There are 378k lines in one module tree, name-keyed tables, and hand-mirrored types across Rust, TS, zod and Zeron structs.
2. **Onto the company's operators, as prose.** Every governance property that the mailops stack has comes from skill markdown and the host client's permission prompt. The operator (the founder) is the enforcement mechanism. That is the "human babysitting" failure the brief names.

The plugin ring gates *surfaces*, but every family module compiles in every build, and production uses `full`. The ring is therefore a routing convention, not an isolation boundary. By its own doc, the core-only build has never been compiled locally.

**Redesign:** a single `ToolDescriptor` and `IntegrationDescriptor` registry that generates the MCP, TS and schema artifacts (H-§6). Generated Rust→TS types (§7). The mailops stack becomes a plugin on the ring (an actor behind Company OS routes), not a peer authority.

---

## 11. Observability, limits, safety and failure modes

### Findings

**L1 (P0). No single company stop, and none of the stops touch live work [verified].**
- `company_autonomy_policies.kill_switch` is read by admission (`admission_control.rs:152`) and capacity (`company_capacity.rs:29`).
- `company_resilience` only *labels* the company `intentionally_restricted` (`company_resilience.rs:560`).
- The only code that sets `cancel_requested_at` is the per-run route (`runtime_control_http.rs:76`).
- The LLM kill switch is checked once per run admission and has no writer (G5).
- Worker kill switches are env-based and cover the coding-worker lane only.
- Operator-chat runs are not counted in `max_concurrent_runs` (`company_capacity.rs:59` counts only `hsm`, `hsm_auto` and `external_adapter`).

**L2 (P0). Two spend ledgers with different caps.**
- Autonomy `daily_budget_usd` sums `spend_events`.
- The gateway day and month caps ($25 and $250 defaults) sum `llm_gateway_events` with a check-then-act read and no reservation, so N concurrent admissions can all pass.
- Neither covers mailops `agent_budgets`.

**L3 (P1). No outbound or creation quotas.**
- There are no emails/day or tasks/day limits.
- `company_create_task` is uncapped.
- The subagent tree cap is per root, and every new root task starts a new tree.
- A runaway loop *across runs* is bounded only by `max_concurrent_runs` (default 3) and the daily budget.

**L4 (P1). One DB blip kills a run's authority.** The heartbeat returns on the first `Err` and sets `lost` (`http_worker.rs:2480-2492` **[verified]**) instead of retrying inside the 5-minute lease.

**L5 (P1). Runs have no wall-clock cap** beyond lease renewal.

**L6 (P1). Forensics are uneven:**
- Native worker prompts are persisted raw in the mutable `agent_runs.meta`, retained forever.
- AgentChat stores digests only.
- Tool arguments are redacted in the ledger, with full arguments in a separate encrypted journal.
- Tool output is kept only for tools returning `hsm.company_os.result.v1`.
- Autonomy and gateway policy at time T are not snapshotted.

### Failure-mode table

| Failure | Current behaviour | Severity |
|---|---|---|
| Hostile inbound email instructs an agent | Untagged into task spec and prompt. Worker reply propagates to sibling tasks (M1). Send can bypass approval (G2). | **P0** |
| Agent self-approves a CRM write | Succeeds. Audit row claims a human decided (G1). | **P0** |
| Operator hits kill switch with 10 runs live | New admissions stop; the 10 runs continue (L1). | **P0** |
| Parent run cancelled | Children continue (X1). | **P0** |
| CRM call times out after provider commit | Claim deleted, so re-executable (T1). | **P0** |
| Agent writes "durable" memory | Silently quarantined; tool says "created" (M2). | P0 (correctness) |
| Runaway task creation across runs | Bounded by 3 concurrent runs plus daily budget only (L3). | P1 |
| Compromised connector credential | Per-grant revoke only; no revoke-all or cancel-dependents (T4). | P1 |
| Concurrent spend admissions | Gateway cap overshoot possible (L2). | P1 |
| Postgres blip | Run abandons authority at first error (L4); reclaimer resumes later. | P1 |
| Crash with leased work | Reclaimer every 15s; dead-letter after 5 refusals. | OK |
| Two workers claim one task | DB unique index plus row locks. | OK |
| Model hallucinates an approval (Company OS path) | Grant must be a real, digest-bound, other-principal row. | OK |
| Model hallucinates an approval (mailops path) | It can *create* one (G1). | **P0** |

### Forensics: "an agent sent the wrong invoice to a client last Tuesday"

| Question | Answerable? |
|---|---|
| Which agent and principal | Yes, for Company OS paths. **No** if it went through host `outlook_send_mail`: the only record is outside the product. |
| Which model | Yes (`run_execution_events`, host-model binding). |
| Full prompt | Native worker: yes. AgentChat: digest only. |
| Tool arguments | Redacted in the ledger; full arguments in the private journal. |
| Who approved | Company OS: yes, and cryptographically for HITL. Mailops: a free string. Gateway send: no approval exists. |
| Policy in force | Frozen runtime policy for the native worker. Autonomy and gateway policy at T: no. |
| Which invoice version was sent | Render digests exist. Status lives in mailops SQLite. No link to the send. |
| Is the ledger intact | Append-only triggers, yes. Hash chain: no. Checkpoints: unwired. |

---

## 12. Philosophy check and ranked findings

**Is this a Company OS or a while-loop in a trenchcoat?** Both, split along a line that runs the wrong way.

- The **core** is a systems runtime in the making. Its authoritative world is Postgres. Its actors are untrusted by default (default-deny tools, separation-of-duties approvals, fenced leases, narrowing delegations). Effects are journaled and reconcilable.
- Its **company-facing periphery** (the part that emails clients, writes CRMs, tracks invoices and obligations) is a plugin whose correctness is a property of skill prose and a human clicking "allow".

Correctness is architectural where the company talks to itself, and conventional where the company talks to the world.

**Game-engine analogy at company scale:**

| Engine concept | Status |
|---|---|
| Authoritative world | Postgres for core aggregates. **Not** for obligations, invoices, cases, approvals or SOPs. |
| Journaled changes | Trigger-derived shadows of mutable rows. No global order, no hash chain. |
| Untrusted actors | Core tool calls: yes. Inbound content: untagged. Mailops agents: self-approving. |
| Replication | CLI cursor and the trace stream. The Console polls. Zeron runs a separate CRDT plane. |
| Scheduling | A deterministic tick with a global cap. No process instances. No cancel tree. |
| Protocol adaptation | The capability registry is unwired (H-§5). |
| Real-time multi-view | The auditor view does not exist. The device identity is the server. |

### Ranked findings

| # | Sev | Finding | § |
|---|---|---|---|
| 1 | P0 | Mailops approvals are self-approvable, have no expiry, and record a string decider | G1 |
| 2 | P0 | Outbound email approval flag has no reader; host send tools bypass every ledger | G2 |
| 3 | P0 | Kill switch, pause and cancel do not reach live runs or children; no company stop | L1, X1, X2 |
| 4 | P0 | Stigmergic notes propagate unadmitted agent output across sibling tasks | M1 |
| 5 | P0 | The live company's operational truth sits in an out-of-repo SQLite the core cannot see | A2 |
| 6 | P0 | CRM claim is deleted on exception, so double-write is possible | T1 |
| 7 | P0 | The journal is derived from the mutable projection; no company-wide state-at-T | A1 |
| 8 | P0 | Memory append reports quarantine as success | M2 |
| 9 | P0 | Device-bound auth binds the Console host, not the operator's device | V1 |
| 10 | P0 | Two spend ledgers; the gateway cap is check-then-act | L2 |
| 11 | P1 | No process-instance abstraction for multi-day work | X3 |
| 12 | P1 | Inbound payloads untagged; no taint-gated effects | T2 |
| 13 | P1 | MCP `env_refs` can read the vault master key; no revoke-all | T3, T4 |
| 14 | P1 | Nine approval systems; free-text governance vocabulary | G4 |
| 15 | P1 | Autonomy tiers absent; HITL preferences unconsumed and self-ratcheting | G3 |
| 16 | P1 | Routing is pre-assignment; DRI inert; global dispatch cap starves tenants | X4, X5 |
| 17 | P1 | Auditor has no enforced read-only role, no paging, no export | V2 |
| 18 | P1 | The Next tier is a second control plane; no generated types | V3, V4 |
| 19 | P1 | LLM gateway policy has no writer | G5 |
| 20 | P1 | Decisions and learnings never reach workers; retrieval has no trust labels | M3, M4 |
| 21 | P1 | Heartbeat abandons on first DB error; no run wall-clock cap | L4, L5 |

The session-level P0s from H-§11 (unwired session kernel, discarded event stream, tool cancellation) stand alongside these.

---

## 13. Prioritized changes to make it deserve the name

Ordered by leverage: each item removes a class of failure.

### Stop the bleeding (small and independent; days, not weeks)

1. **Remove `sales_approval_decide`, `call_session_approved_execute` and `call_outcome_approved_execute` from every agent-visible MCP surface.** Decisions go through a human-authenticated route only. Add `expires_at` to mailops `approval_requests`.
2. **Make the gateway outbox read `send_requires_approval`** and refuse without a consumed grant. For company work, do not expose host `outlook_send_mail` / `outlook_send_draft` / `outlook_trash_thread` / `outlook_batch_delete_messages` to agents; send through the gateway.
3. **Never delete a claim after dispatch.** In `crm.py`, settle the timeout as `reconcile_required`, and send a provider idempotency key where the provider supports one.
4. **Fence `context_notes`** as untrusted run output with a run id, and stop sibling propagation until it is admitted.
5. **`company_memory_append` returns "quarantined as candidate <id>" on 202.**
6. **Add a governed writer for `company_llm_gateway_policy`**, using the admission-control transaction and receipt.
7. **Restrict `env_refs`** away from `HSM_*` and `DATABASE_*` and include them in the trust digest.

### Make control reach running work (the company-scale omp → omp² step)

8. **One cancellation tree.** `cancel(run)` cascades by `root_run_id`. `pause(agent)` cancels its runs and re-routes its tasks. `stop(company)` sets both kill switches, cancels every live run including chat, and writes one signed governance event. This composes with H-§11 item 2 (tokens in `ToolContext`, abort-on-drop).
9. **One approval ledger for irreversible effects.** Every send/pay/sign/publish/delete/external-mutation executor calls `consume_grant(effect, digest)` in its claim transaction. The decider is an authenticated human membership on a registered device. An autonomy tier on `company_agents` decides when a grant is needed. HITL preferences may only *propose* tier changes.
10. **Unify spend.** One reservation-based spend admission under the policy lock covers inference, tools, subagents and mailops budgets.

### Make the company one world

11. **Invert the journal arrow** for approvals, budgets and policy first, then tasks. Add a `company_journal` view with a global sequence and hash chain, and wire `ledger_checkpoints` to it on a schedule.
12. **Absorb mailops.** Its obligations, invoices, cases and deals become Postgres aggregates with event streams (or mailops becomes a pure actor behind Company OS routes). Its roles become `company_agents` rows. Obligations get a Postgres table.
13. **Process instances.** Add `company_process_instances` driven by the daemon scheduler. `workflow_frames` become steps advanced by the runtime. Obligations, financial close, hiring and campaigns become process definitions.
14. **Routing as data.** DRI plus capability match gives a journaled `routing_decided` event. Dispatch caps are per company, with fair share across companies.

### Make every view a projection

15. **Per-device passkeys under human memberships.** Enforce viewer at the admission extractor. Serve governance and run streams with `after_seq` SSE and a signed export. Generate TS types from Rust. Move chat safety, idempotency and verdicts into Rust, leaving Next as a proxy.
16. **Close the learning loop.** Inject qualified learnings and provenance-labelled memory into the worker context, and version facts by policy, model and prompt.

Items 1–7 are fixes to existing code and should not wait for the redesign. Items 8–10 turn admission-time governance into runtime governance. Items 11–14 make "Company OS" true: one authoritative, replayable company world that every agent, integration and view is a projection of or an actor against.

---

## Appendix: reviewer-verified evidence index

| Claim | Location |
|---|---|
| Task journal written by triggers on `tasks` | `migrations/20260809100000__task_state_event_sourcing_foundation.sql:1-5,123,198,279,304` |
| `ledger_checkpoints` has no external callers | `grep record_checkpoint\|verify_stream\|latest_checkpoint src crates`: only unrelated `tool_checkpoint` hits |
| SOPs in localStorage | `web/company-console/app/lib/sop-storage.ts:53-76` |
| Mailops decide takes a caller string, no expiry | `velora_mailops/sales_mcp.py:226,503`; `agents.py:330-352`; `database.py:446-463` |
| CRM claim deleted on exception | `velora_mailops/crm.py:164-174` |
| `send_requires_approval` has no reader | written at `gateway.rs:655` and `email_control_plane.rs:383`; zero other hits in `src`, `crates`, `web/company-console/app` |
| Gateway outbound gate = `outbound_enabled` plus idempotency | `src/company_os/gateway.rs:640-700` |
| Kill switch is admission and reporting only | `admission_control.rs:152`, `company_capacity.rs:29`, `company_resilience.rs:560`; the only cancel writer is `runtime_control_http.rs:76` |
| No cancel by `root_run_id` | `grep root_run_id src/company_os/*.rs \| grep -i cancel`: no hits |
| Agent PATCH does not touch runs | `src/company_os/agents.rs:1105-1445` (single UPDATE plus receipt) |
| Global dispatch cap | `src/company_os/http_ops.rs:3803-3812,3897` |
| `context_notes` writer and readers | `http_worker.rs:462,3299,3657-3712,6860`; `agents.rs:2318-2331` |
| Memory 202 reported as created | `company_memory.rs:885-903`; `company_os_tools.rs:2485-2497` |
| No writer for LLM gateway policy | `grep "INSERT INTO company_llm_gateway_policy\|UPDATE company_llm_gateway_policy" src crates`: none |
| NULL agent budget = unbounded | `agent_hooks.rs:370-390` (`unwrap_or(0)`, `cap > 0 &&`) |
| HITL scheduler consumers | `webauthn_api.rs:621` (signing payload), `http_api/families.rs` (router) only |
| Server-side device key | `web/company-console/app/lib/device-key-store.ts:1-20` (`server-only`, host keychain) |
| Heartbeat abandons on first error | `http_worker.rs:2480-2492` |
