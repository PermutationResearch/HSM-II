# Company OS vs other agent harnesses: capability matrix (2026-09-30, final review)

**What this is.** A read-only review built from:
1. An evidence inventory of this repository at HEAD `9bbde2c6` plus the working tree: code, tests, and the prior reviews (capability catalog 2026-09-17, market review 2026-09-23, systems and harness reviews 2026-09-29).
2. The separate MailOps repo (`velora_mailops`, MCP server `company-mailops-sales`). It is a local git repo with no remote; its current work is on branches `fix/review-findings` and `fix/mailops-approval-p0s`, not `main`.
3. Competitor documentation fetched on 2026-09-30, in two passes: governance (sources [1]–[37]) and extended capabilities (sources [41]–[84]).

No builds or tests were run for this review. "Tested" means test code exists: CI did not run on 2026-09-29, and most sqlx suites are unrun at HEAD. It does not mean the tests are green today. Nothing in this document is a release claim. The release ledger (`docs/company-os/supported-capabilities.json`) still shows `releaseGate: "blocked"` and 0 of 17 capabilities release-supported.

## 0. What the final review changed

Every repo-side claim in the first version was re-checked against the tree. The corrections:

| Earlier claim | Correction | Evidence |
|---|---|---|
| Kill switch, pause and cancel act at admission only | **Narrowed.** The kill switch and agent pause act at admission only. **Cancel stops one live native run**: a durable `cancel_requested_at` flag is seen by the worker heartbeat, and the run settles as cancelled after a 15 s grace period. Cancelling a parent does **not** cascade to its child runs. | `runtime_control_http.rs:68-80`, `http_worker.rs:331-351,2443,7465`; `admission_control.rs:152,314` |
| ~60 event-sourced aggregate folds | **~37 event-streamed aggregate kinds**: 46 `company_replay_*` functions and 29 `tests/*_event_sourcing.rs` files | `docs/company-os/APPEND_ONLY_REPLAY_COMPLETION_MATRIX.md:20` |
| Append-only governance ledger | Holds, with two nuances. Rows can be deleted only by company erasure. The ledger is append-only but **not hash-chained**. | trigger `governance_events_append_only` in `migrations/20260726020000__…sql`; systems review 2026-09-29 |
| RLS probe: 189 tables, 261 "structurally scoped" | Holds. The probe runs as superuser via `SET LOCAL ROLE` and proves the PostgreSQL layer only, not HTTP, caches or logs. The 261 structural-only tables are **not RLS-enforced**; that is the measured gap. | `docs/company-os/evidence/tenant-isolation/2026-09-24T20-02-41Z-database-layer-probe.json` |
| Per-agent budgets: "two ledgers" | Reworded. The agent monthly cap is weaker than the company daily cap and LLM-gateway caps, and a NULL or 0 agent cap means unbounded. | `agent_hooks.rs:370`, `admission_control.rs:231` |
| Approvals evidence `tool_call_approvals.rs:549-708` | Cite `:549-706`. Since `0c0da6bd` (2026-09-30), the same digest-bound, requester≠approver core also gates **outbound sends** through the gateway. | `tool_call_approvals.rs:140-182`, `gateway.rs` |
| Mail ops approvals are self-approvable | The in-repo outbound path is fixed by `0c0da6bd`. In the MailOps repo, `bdb707a` ("only a person can approve, approvals expire, a CRM write never runs twice") landed on branches only, not on that repo's `main`. | MailOps `tests/test_approval_and_crm_settlement.py` (12 tests) |
| Paperclip memory "planned" | Re-checked: still not shipped. ROADMAP lists it as not started; a third-party Hindsight plugin exists. | [42], [45] |
| Paperclip gaps | Since the first reading, Paperclip has shipped scheduled routines, an MCP Tool Gateway with approval gates, per-company JWT isolation (in progress), AgentMail mailboxes, and Slack, Discord, Telegram, Teams and iMessage connectors. | [41], [42], [46] |
| Claude Code treated as a coding CLI only | It documents cloud routines, `/rewind` plus `--fork-session`, OTel traces (beta), `claude mcp serve`, voice dictation and a desktop app. | [48]–[53] |

## 1. Governance matrix (corrected)

Legend:
- **Y** yes; **P** partial; **N** no; **?** not verified in the fetched sources; **D** designed and implemented, but with no successful live run recorded.
- Competitor cells cite section 8; "(2nd)" marks a secondary source.

| | Self-host | Multi-vendor / other agents' CLIs | Human approvals | Audit / signed / replay | Governed memory | Company-wide org + task ledger | Per-agent budgets | Policy / kill switch | Evals / self-improve |
|---|---|---|---|---|---|---|---|---|---|
| **Company OS** | P (local launcher works from source; public install broken) | D (Claude Code / Codex / Gemini as governed children) | **Y**: separation of duties; digest-bound, single-use grants; also gates outbound sends | **P+**: append-only (not hash-chained); Ed25519 on 4 event classes; replay per aggregate (~37 kinds) | **Y**: quarantined by default, reviewed publication | Y: org chart, tasks, DRI as data, goal ancestry | P: NULL cap = unbounded; weaker than company cap | P: kill switch and pause at admission; live cancel for one run, no cascade | P: ratchet and model-swap gate tested; SI loop not evaluating |
| Paperclip | Y [24] | Y [24][25] | Y: board sign-off [24][43] | P: activity log [24] | N: planned [42] | **Y** [24] | **Y**: hard stop, pause at 100% [47] | P: pause/terminate; MCP Tool Gateway [24][42] | P [24] |
| Claude Code + Agent SDK | P [1] | P [3] | Y [4] | P: OTel, "no cryptographic signing" [6] | N: plain markdown [7] | N | P [5] | P [4] | ? |
| OpenAI Codex / Agents SDK | P [8] | P [9][12] | Y [10][11] | P [10][11] | N / ? | N | ? | P [10][11] | Y (2nd) [12] |
| Cursor (cloud agents) | N/P [13] | Y (2nd) [14] | P [13] | P [13] | ? | N | Y (2nd) [14] | P [13] | ? |
| Devin | N [15] | N [15] | ? [16] | P [16] | P: suggested knowledge [18] | N | Y [19] | P [16] | ? |
| Factory | Y [21] | Y [21] | P [21] | P [21] | ? | N | ? | P [21] | ? |
| OpenHands | Y [22] | Y (2nd) [22] | Y (2nd) [22] | P [23] | ? | N | Y [23] | P [23] | ? |
| CrewAI | P (2nd) [26] | Y (2nd) [26] | Y [27] | P [27][28] | Y [63] | N | ? | P (2nd) [26] | P [27] |
| LangGraph / LangSmith | Y [29] | Y | Y [30] | P: unsigned time-travel [31] | P | N | ? | N | Y [29] |
| MS Agent 365 / Copilot Studio | N | ? | ? | Y/P: Purview, not shown signed [32][70] | ? | P: registry, Entra Agent ID [33] | Y [32] | **Y**: DLP, Conditional Access [32][33] | ? |
| Salesforce Agentforce | N? | ? | ? | Y: Trust Layer (2nd) [34] | ? | P [34] | P | P [34] | ? |
| n8n AI agents | Y (2nd) [36] | Y | Y [37] | P: Enterprise [36] | ? | N | ? | N | Y [37] |

In the re-check, **no competitor documents approver ≠ requester or cryptographic signing of audit events**. This is absence of evidence, not confirmed absence: the Paperclip approvals page returned 404 twice.

## 2. Extended matrix: capabilities beyond governance

Columns: **A** scheduled routines, **B** goal hierarchy, **C** run fork/branch from history, **D** cost plus trace spans, **E** skills promoted from traces, **F** platform as MCP server / A2A, **G** native desktop app, **H** out-of-the-box business workflows (inbox cases, CRM, invoicing, funding, obligations), **I** voice, **J** multi-tenant with DB-level isolation.

| | A cron | B goals | C fork | D cost + traces | E skills from traces | F MCP server / A2A | G desktop | H business flows | I voice | J multi-tenant DB |
|---|---|---|---|---|---|---|---|---|---|---|
| **Company OS** | Y: routines, event-sourced replay; triggers only create tasks | **Y**: goal ancestry, goal replay | **Y**: run fork plus CoW workspace, winner selection | P: spend by agent; span ledger in Postgres; OpenSearch projection dormant; LLM counters never increment | P: verifier/human-gated promotion (tested) | P / N: MCP server in tree (stdio + HTTP, read-only remote), npm unpublished / A2A design doc only | D: Zeron desktop, working tree outside repo, unsigned | P: bundle exists with tests, but in a separate branch-only repo; invoice PDFs uncommitted (section 3.4) | P: voice-to-task Optional; voice eval/release gate on main | **Y**: RLS on 189 tables, adversarial probe; 261 structural-only |
| Paperclip | Y [41][43] | Y [41][43] | ? | P [41][44] | N: planned [42] | ? / ? | N: planned [42] | P: AgentMail [46] | ? | P: per-company JWT, "complete isolation" claimed [41][42] |
| Claude Code + SDK | Y [48] | ? | Y [49] | Y: OTel, traces beta [51] | ? | Y [50] / ? | Y [53] | N | Y [52] | N [48] |
| Codex / Agents SDK | Y [54] | ? | ? | Y [55][56] | ? | P (2nd) [55] / ? | Y [54] | N | Y (2nd) [57] | ? |
| Cursor | Y [75] | ? | ? | P: Enterprise beta [76] | ? | ? | Y [75] | N | Y (2nd) [77] | ? |
| Devin | Y [58] | ? | ? | ? | P: playbook from session, user-invoked [60] | Y [59] / ? | ? | ? | ? | P: isolated machines; VPC [61] |
| Factory | ? | ? | ? | ? | ? | ? (client only [83]) | ? | ? | ? | ? |
| OpenHands | Y [81] | ? | ? | ? | ? | ? (client [82]) | N [82] | ? | ? | P: RBAC [82] |
| CrewAI | P: event triggers [62] | ? | ? | P [63] | P: training, not from traces [63] | P / Y [84] | ? | P: Gmail/HubSpot/Salesforce triggers [62] | ? | P: RBAC [64] |
| LangGraph / LangSmith | Y [66] | ? | Y [65] | Y [69] | ? | **Y [67] / Y [68]** | ? | N | ? | ? |
| Agent 365 / Copilot Studio | Y (2nd) [72] | ? | ? | Y [71] | ? | P (2nd) [71] / Y [72] | ? | ? | ? | ? |
| Agentforce | ? | ? | ? | Y: beta [78] | ? | ? | ? | Y: native CRM [79] | P: phone channel [79] | ? |
| n8n | Y [73] | ? | ? | ? | ? | Y [74] / ? | ? | ? | ? | ? |

What this table supports:
- **B (goal ancestry) is shared only with Paperclip.**
- **J with an adversarial database-layer probe** is not documented by any competitor.
- **H as a bundle** (inbox → cases, CRM, invoicing, funding, obligations) is documented by no competitor. Agentforce has native CRM, but no invoicing or funding was found. For Company OS, H is not yet a shippable claim; see 3.4.
- **Where Company OS is behind:** F, since LangSmith ships both `/mcp` and `/a2a`; G, since Claude Code, Codex and Cursor ship desktop apps; and D, since several competitors ship OTel export.

## 3. Everything else Company OS does (beyond the matrices)

Status vocabulary: **Live** means the path exists in the repo and its developers treat it as supported; it is not release-evidenced. **Partial**, **Lab**, **Optional**, **Uncommitted**, **Branch-only**, **Outside repo** and **Desktop working tree** mean what they say. Catalog numbers (#) refer to `COMPANY_OS_CAPABILITY_CATALOG_2026-09-17.md`. "Competitor equivalent" draws only on sources [1]–[84]; "not checked" means no source was read.

### 3.1 Operating the company (in repo, on main)

| Capability | Status | Evidence | Competitor equivalent |
|---|---|---|---|
| Multiple companies in one deployment; tasks, memory, spend and connectors scoped per company | Live (#6-14) | `docs/company-os/COMPLETE_COMPANY_OS.md`; RLS probe | Paperclip P [41] |
| Company Passport: guided commissioning of a new company | Live (#773) | `src/company_os/http_company_passport.rs` | not checked |
| Task lifecycle: dependencies, checkout leases, handoffs, subtasks, fork lineage, SLA and escalation | Live (#51-90) | `src/company_os/http_tasks.rs`; `tests/task_run_snapshot_event_sourcing.rs` | Paperclip P [24] |
| Mission Control admission: what can start now, and why not | Live (#716, #779) | `docs/company-os/TASK_OS_SYSTEM_MAP.md` | not found |
| Squads and personas; company context injected into agent prompts | Live (#114-120) | `src/company_os/http_goals.rs` | Paperclip P [24] |
| 40 task templates in 10 categories, with effect classes | Live (config) | `config/company-os-task-templates.v1.json` | not checked |
| Company Navigator: read-only company projection plus action lifecycle | Live, tested | `src/company_os/company_navigator/` | not checked |
| Member-reserved tier: members reserve work humans must do; agents auto-suspend on breach | Live, tested (merged 9/30) | `src/company_os/agent_oversight.rs` (5 tests), migration `…_member_reserved_tier_and_agent_auto_suspend.sql` | not found |
| Model-backed agents can never hold owner/admin (DB trigger) | Live, tested | `tests/company_agents_privileged_role_guard.rs` (7 tests) | not found |
| Customer requests promoted into tasks; email operator queue with reply proposals | Live (#800, #315-317) | catalog | not checked |
| Operator console: 63 workspace route families (approvals, beads, costs, council, fleet, gepa, governance, news, promotion, quality, radar, runs, scenarios, trace, voice, workflows…) | Live/Partial | `web/company-console/app/workspace/` (functional vs scaffold not checked per route) | — |
| Unified command-K search across tasks, agents, goals, memory and runs | Partial (#48, #730) | `web/company-console/app/lib/company-search.ts` | — |

### 3.2 Agents at work

| Capability | Status | Evidence | Competitor equivalent |
|---|---|---|---|
| Native ReAct worker with streaming chat (NDJSON) | Live (#186-207) | `src/company_os/http_worker.rs` | common |
| ~62 registered `company_*` tools (agent mail, sandbox, SQL…); unknown tool names fail closed | Live (#226-250, #736-772) | `src/tools/mod.rs:1373` `register_all_tools` | — |
| Agent-to-agent mail and coordination channels with acknowledgement | Live (#234-238, #790) | `src/tools/mod.rs` | Paperclip AgentMail P [46] |
| Dynamic workflow patterns: fan-out, tournament, adversarial verification… | Live (#418-433) | `src/company_os/dynamic_workflow.rs` | not checked |
| Run fork, branch comparison, winner selection; copy-on-write workspace isolation | Live, tested | `tests/run_fork_{event_sourcing,execution,intent_event_sourcing}.rs`; `cow_workspace.rs` | Claude Code `/branch` [49]; LangGraph fork [65] |
| Workflow snapshots with hashes, versions, replay envelopes; timeline diff, rewind and restore previews | Live (#407-412, #784) | `src/company_os/snapshot_service.rs` | LangGraph time-travel [65] |
| Routines: webhook, poll, schedule and manual triggers → tasks; event-sourced replay, coalescing, checkpoints | Live/Partial (#298-328) | `tests/routine_event_sourcing.rs` | widely available (section 2, A) |
| Recovery context after an agent restart | Live (#341-346) | catalog | not checked |
| Decision engine behind `company_decision_solve`: inventory and rolling-horizon solvers (2 of 18 catalog problems implemented) | Live, tested (9/29) | `crates/company-os-decision-engine`, `tests/pilot.rs` (14 tests) | not found |
| Scenario Lab: governed what-if scenarios and economics | Live (#728-729) | `src/company_os/scenario_lab.rs` (no dedicated test file found) | not checked |
| Governed children: Claude Code / Codex / Gemini CLIs in a read-only clone lane; attended PTY tier | D (no successful lane run recorded) | `vendor_cli_lane.rs`, `attended_session.rs` | Paperclip adapters Y [24] |
| RTK output projection: bash output compressed for the model, with receipts, strict eligibility and a raw fallback | Live/Optional (#556-565) | `src/tools/rtk_output.rs`; `scripts/company-os-rtk-contract.test.mjs` | not found |

### 3.3 Knowledge and learning

| Capability | Status | Evidence | Competitor equivalent |
|---|---|---|---|
| Bounded retrieval programs that persist evidence as (quarantined) memory | Live (#165-168) | `src/company_os/adaptive_retrieval.rs` | not checked |
| Code (ColGREP-style) and document retrieval, with a benchmark | Live (#169-171) | `docs/company-os/evidence/RETRIEVAL_BENCHMARK.md` | — |
| Skills from the repo with progressive disclosure; validation, version history and rollback | Live (#173-177, #804) | `company_skills.rs`, `skill_version_history.rs` | Claude Code skills (no promotion) |
| Trace-to-skill promotion, gated by a verifier and a human | Partial, tested | `src/company_os/trace_skill_promotion/` | Devin playbooks P [60] |
| Watched-source memory refresh | Live (post-9/17) | main history | not checked |
| News digest for the company | Live, tested | `news_digest_generation/tests.rs`; `workspace/news` | not checked |
| Eval packs, KPI assertions, promotion thresholds; quality ratchet; outcome quality | Live (#376-399) | `docs/company-os/native-snapshot-gepa-harness.md`, `quality_ratchet.rs`, `outcome_quality.rs` | LangSmith Y [29] |
| Benchmark lanes: LongMemEval, YC-Bench, SMB; GEPA optimizer; trace-router with rollback | Lab (#400-414, #813) | `trace_router.rs` | — |

### 3.4 Business operations (built, but not part of the Company OS repo yet)

These have tests but live in the separate **MailOps repo**, a local repo with no remote. The work sits on unmerged branches with about 19 uncommitted files, so nothing is backed up. Do **not** present these as shipped Company OS features until they are merged, pushed and connected to the Company OS approval core.

| Capability | Status | Evidence | Competitor equivalent |
|---|---|---|---|
| Shared-inbox triage into cases, Beads tasks, waiting states, reply drafts; sending, deleting and moving are approval-only | Outside repo, branch-only | `tests/test_mailops.py` (82); `bdb707a` approval hardening (12 tests) | Paperclip AgentMail P [46] |
| Finance and maintenance email dispatch | Outside repo; skill prompts only, no code | `company-email-finance-controller`, `company-email-maintenance-dispatcher` | not found |
| Field sales and CRM: deals, follow-ups, CRM operation plans, sync-conflict reports | Outside repo, branch-only | `test_sales_mcp.py` (20), `test_crm_capabilities.py` (14) | Agentforce Y [79]; CrewAI triggers P [62] |
| Calls: sessions, consent recording, transcripts, outcome proposals; nothing calls autonomously | Outside repo, branch-only; thin tests | `test_callops.py` (4) | Agentforce voice P [79] |
| Funding radar: Québec, Canada and Montréal grants, loans, tax credits; SEAO and CanadaBuys tenders; read-only | Outside repo, branch-only | `test_funding.py` (31) | not found |
| Obligations ledger: dated commitments with owner, counterparty and evidence, plus a daily at-risk brief | Outside repo, branch-only | `test_obligations.py` (11) | not found |
| Board verification packs and the annual AGA roll-up (condo/property management) | Outside repo, branch-only | `test_verification.py` (6) | not found |
| Branded invoice and board-minutes PDFs (pdfcn on the Forme engine) | **Uncommitted** in this repo | `web/company-console/scripts/render-company-document-pdf.tsx` (untracked) | not found |

### 3.5 Interfaces and interop

| Capability | Status | Evidence | Competitor equivalent |
|---|---|---|---|
| OpenAPI spec plus TypeScript and Python SDKs | Live (#436-440) | `company-os-sdk/` (submodule; spec not tracked by the parent) | common |
| Markdown/YAML agent definitions | Live (#441-448) | catalog | common |
| Company OS MCP server (stdio and Streamable HTTP; remote is read-only by default); one-command Claude/Codex companion setup | Live in tree, npm unpublished | `services/company-os-mcp-server/`, `docs/company-os/COMPANY_OS_MCP_SERVER.md` | LangSmith [67], Claude Code [50], n8n [74], Devin [59] |
| `companyos` CLI: login, tasks, run debugging, receipts, approvals | Live in tree | `services/company-os-mcp-server/src/cli.ts` | — |
| CLI grants through a human-approved device session | Spec frozen on main; code on unmerged branch `fix/cli-human-grants` | `claudedocs/cli-authorization-ux-2026-09-30.md` | — |
| Plugin ring: 15 product families as Cargo features behind `full` | On main; surface-level only (modules still compile in every build) | `config/company-os-plugin-ring.v1.json`, `scripts/plugin-ring-contract.test.mjs` | — |
| Native desktop (Zeron): governed provider broker, trace debugger with live spans, queue/steer/stop, offline command replay, Git history, terminal, MCP directory with permission review | Desktop working tree, outside repo, unsigned | `external/company-os-desktop` (git-ignored nested repo) | Claude Code [53], Codex [54], Cursor [75] |
| Employee-device agent: allow-list blocks disallowed harnesses | Planned; allow-list built and tested; installer and enrolment absent | `crates/companyos-device` (17 tests) | Agent 365 P [33] |
| Voice: voice-to-task intake; governed voice eval and release gate | Optional / on main (the release gate is not a product feature) | `207c6d08`, `config/FREEFLOW_COMPANY_OS.md` | Claude Code [52] |
| Backup/restore, a verified PITR drill, WAL archiving, adversarial proof suites | Live/Optional (#833-839) | catalog | Agent 365 (SaaS-managed) |

## 4. Where Company OS is genuinely different

Each item is backed by tests in this repo and by the absence of a documented equivalent in sources [1]–[84].

1. **Separation-of-duties approvals.** Grants are bound to the exact payload digest, can be used once, and cannot be approved by the run that asked. Since 9/30 this also covers outbound sends. Evidence: `tool_call_approvals.rs:140-182,549-706` and the test `the_requesting_run_cannot_approve_itself`.
2. **Governed memory.** Writes are quarantined by default, a reviewer who is not the author publishes them, and forged or unattested sources stay as candidates. Evidence: `memory_arbitrator.rs` (20 tests), `company_memory.rs` (21), `memory_review_tests.rs` (5). Paperclip memory is still planned [42].
3. **Tamper-resistant records.** An append-only ledger, ~37 replayable aggregate kinds with drift checks, and Ed25519 signatures on 4 event classes (`hitl_override`, `channel_message`, `task_decision`, `ledger_checkpoint`). Claim this **per aggregate**: it is not hash-chained, and there is no company-wide "state at T".
4. **Model swaps gated on the company's own evals.** The gate fails closed without evidence. Evidence: `model_governance.rs` (7 tests).
5. **Database-enforced tenancy with an adversarial probe**: 0 leaks across 5 roles on 189 RLS-enforced tables. 261 tables are structural-only.
6. **Humans keep authority by construction.** Model-backed agents cannot hold owner/admin (DB trigger), and the member-reserved tier auto-suspends an agent that takes reserved work.
7. **One ledger from goal to receipt.** Goal ancestry, task, run, fork, approval, memory and spend sit in one tenant-scoped Postgres, with replay. Paperclip matches the goal/task spine but not the governed memory, signatures or replay.

The business-operations bundle (3.4) would be an eighth differentiator: no competitor documents inbox cases, CRM, funding radar, obligations and verification packs together. It becomes claimable only after merge, push and integration.

## 5. Where competitors are stronger (say so internally)

- **Paperclip** ships the same org/task skeleton today and it installs, with routines, a hard budget stop, the Tool Gateway, chat connectors (Slack, Discord, Telegram, Teams, iMessage), MIT licence, and a large community. Company OS has **no Slack/Discord notification executor** (#483, #720).
- **Claude Code** now covers routines, fork, OTel traces, an MCP server, voice and a desktop app for one developer. What it lacks is company scope: goals, multi-tenant, org, and governed memory.
- **LangSmith** is the only competitor that documents both an MCP and an A2A endpoint on its deployment, plus fork, cron and cost tracking.
- **Microsoft Agent 365** leads on enterprise identity, DLP, Conditional Access and GA maturity. It is SaaS only.
- **OpenHands / Factory** lead on production sandboxing, air-gapped deployment and depth as code agents.
- **Company OS gaps a buyer would hit first:**
  - The public install is broken: the image is not anonymously pullable, npm returns 404, and the repo is private.
  - 0 successful agent runs in the week to 2026-09-23 (dated claim; not re-measured).
  - The kill switch and pause act at admission only, and cancel does not cascade to child runs.
  - NULL agent budget means unbounded.
  - Metrics and alerting are unmeasured: LLM counters never increment and `send_alert` has no caller.
  - The OpenSearch trace projection is dormant.
  - The business-operations stack is outside the repo and unpushed.

## 6. Do not claim yet

- One-line install; "stop everything"; trust that ratchets up on its own; "work gets cheaper with reuse"; successful Claude Code / Codex lane runs; governance of mail ops; A2A support; a signed desktop app.
- Named gaps (#481-495): productized OAuth for every connector; trigger actions beyond task creation; Slack/Discord notifications; routine-scoped secrets and revision history; managed worktree reseed UX; full Paperclip parity; local-to-cloud conflict-preview sync; polished import/export, secret picker and connector configuration; full routine UI and action types; learned connector discovery; unsupervised outbound autopilot.
- Label-only items (a name without the mechanism):
  - "Trust trail" (#36) is only an alias to `/workspace/trace`.
  - The work-mode names (#211-217) are only a routing string. Their budgets, schemas and graders (#218-223) were withdrawn.
  - "Supervisor orchestration" (#224) is only prompt text.
  - Local-cloud sync conflict preview (#731) is a prototype.
  - The split diff view (#263) does not exist.
- The decision engine covers 2 problem classes, not 18. The plugin ring gives no compile-time saving yet.

## 7. Positioning that the evidence supports

> Company OS is the accountability layer for AI work: every task traces to a goal and has an owner, agents act inside limits, anything that matters waits for a person who is not the agent asking, every step leaves a record you can replay, memory is reviewed before it counts, and the model only changes if your own evals still pass. It is self-hosted, on your Postgres, with each company isolated in the database.

## 8. Film (V20 "Accountable") claim-to-evidence map

| On screen / spoken | Evidence | Status |
|---|---|---|
| "It starts with what needs you." (Home, *Needs you*) | ZERON home screen, Harlow & Co. demo data | real UI |
| "Every piece of work has an owner." (task *Owner*) | task ledger, `tests/task_operational_event_sourcing.rs` | T |
| "Agents join your team, and report to a person." (roster *Reports to*) | `tests/agent_org_event_sourcing.rs`, privileged-role guard | T |
| "Each one works within the limits you set." (*Cannot send payments*, Supervision) | agent responsibilities and supervision screen; approval grants | real UI + T |
| "What matters waits for a person." (*marked for human review*) | `TerminalSettlementRefusal::HumanApprovalRequired`, `task_terminal_settlement.rs:60-71,914` | T |
| "The agent that asks can never approve." | `the_requesting_run_cannot_approve_itself`, `tool_call_approvals.rs:695-706` | T |
| "Every step leaves a record you can replay." (Workflows replay) | append-only ledger, ~37 replayable aggregate kinds, replay UI | T (per aggregate) |
| "Nothing is remembered until someone checks it." | `memory_arbitrator.rs`, `memory_review_tests.rs` | T |
| "Change models only if your own tests still pass." | `model_governance.rs` | T (code) |
| "Your servers. Your data. Your rules." | local launcher on your Postgres; RLS probe | P: runs self-hosted from source |

## 9. Sources

**Governance pass (fetched 2026-09-30):** [1] code.claude.com/docs/en/self-hosted-environments · [3] code.claude.com/docs/en/third-party-integrations · [4] code.claude.com/docs/en/permissions · [5] code.claude.com/docs/en/agent-sdk/typescript · [6] code.claude.com/docs/en/monitoring-usage · [7] code.claude.com/docs/en/memory · [8] github.com/openai/codex · [9] codex.danielvaughan.com (2nd) · [10] learn.chatgpt.com/docs/security · [11] developers.openai.com/api/docs/guides/agents/guardrails-approvals · [12] osher.com.au/blog/openai-agentkit (2nd) · [13] cursor.com/docs/enterprise · [14] jetadmin.io Cursor pricing (2nd) · [15] docs.devin.ai/enterprise/deployment/overview · [16] docs.devin.ai/enterprise/features/ai-guardrails · [18] docs.devin.ai/product-guides/knowledge · [19] docs.devin.ai/enterprise/features/usage-policies · [21] docs.factory.ai/enterprise · [22] docs.openhands.dev/enterprise · [23] docs.openhands.dev/enterprise/enterprise-vs-oss · [24] github.com/paperclipai/paperclip README · [25] docs.paperclip.ing, gittrend.io (2nd) · [26] automationatlas.io CrewAI pricing (2nd) · [27] docs.crewai.com/en/learn/human-feedback-in-flows · [28] docs-platform.crewai.com · [29] docs.langchain.com/langsmith/self-hosted · [30] docs.langchain.com/oss/python/langgraph/interrupts · [31] docs.langchain.com/oss/python/langgraph/use-time-travel · [32] learn.microsoft.com/microsoft-copilot-studio/security-and-governance · [33] learn.microsoft.com/microsoft-agent-365/overview · [34] salesforce.com Atlas blog, eesel.ai (2nd) · [36] lowcode.agency n8n enterprise (2nd) · [37] docs.n8n.io/advanced-ai/human-in-the-loop-tools

**Extended pass (fetched 2026-09-30; coverage uneven, Factory almost entirely "?"):** [41] github.com/paperclipai/paperclip · [42] raw.githubusercontent.com/paperclipai/paperclip/master/ROADMAP.md · [43] docs.paperclip.ing/guides/welcome/glossary · [44] docs.paperclip.ing, docs.paperclip.ing/reference/changelog · [45] hindsight.vectorize.io/sdks/integrations/paperclip (third party) · [46] github.com/paperclipai/paperclip/releases (v2026.916.x) · [47] docs.paperclip.ing/guides/org/agents (search snippet) · [48] code.claude.com/docs/en/routines · [49] code.claude.com/docs/en/checkpointing · [50] code.claude.com/docs/en/mcp · [51] code.claude.com/docs/en/monitoring-usage (snippet) · [52] code.claude.com/docs/en/voice-dictation · [53] code.claude.com/docs/en/desktop · [54] learn.chatgpt.com/docs/app.md · [55] developers.openai.com/codex/config-advanced, /codex/cli/reference (snippets); learn.chatgpt.com/docs/extend/mcp · [56] openai.github.io/openai-agents-python/tracing · [57] learn.chatgpt.com/docs/features/voice (snippet) · [58] docs.devin.ai/product-guides/scheduled-sessions · [59] docs.devin.ai/work-with-devin/devin-mcp · [60] docs.devin.ai/work-with-devin/advanced-capabilities · [61] docs.devin.ai/enterprise/deployment/overview · [62] docs.crewai.com/en/enterprise/guides/automation-triggers · [63] docs.crewai.com/llms.txt (Tracing, Memory, Training, Skills) · [64] docs.crewai.com/en/enterprise/features/rbac · [65] docs.langchain.com/oss/python/langgraph/use-time-travel · [66] docs.langchain.com/langgraph-platform/cron-jobs · [67] docs.langchain.com/langsmith/server-mcp · [68] docs.langchain.com/langsmith/server-a2a · [69] docs.langchain.com/langsmith/cost-tracking · [70] learn.microsoft.com/en-us/microsoft-agent-365/overview · [71] learn.microsoft.com/microsoft-agent-365/developer/observability-concepts (2nd, mirror snippet) · [72] learn.microsoft.com/en-us/microsoft-copilot-studio/add-agent-agent-to-agent; scheduled triggers (2nd) · [73] docs.n8n.io/integrations/builtin/core-nodes/n8n-nodes-base.scheduletrigger · [74] docs.n8n.io/integrations/builtin/core-nodes/n8n-nodes-langchain.mcptrigger · [75] cursor.com/docs/cloud-agent/automations · [76] cursor.com/docs/enterprise/opentelemetry-export · [77] Cursor 2.0 voice mode, third-party blogs (2nd) · [78] developer.salesforce.com/docs/ai/agentforce/guide/otel-api.html · [79] salesforce.com/agentforce/voice/agentforce-voice-guide-full · [81] docs.openhands.dev/openhands/usage/automations/creating-automations · [82] docs.openhands.dev/openhands/usage/settings/mcp-settings, docs.openhands.dev/enterprise · [83] docs.factory.ai/changelog/1-10 · [84] docs.crewai.com/en/learn/a2a-agent-delegation
