# VertiSwarm / Company OS TRL Evidence Pack

Purpose: support grant, pilot, and commercialization claims with evidence already present in HSM-II, while separating proven prototype capabilities from evidence still needed for sector pilots.

## TRL Position

Recommended claim:

> The project is currently at TRL 6: a working prototype has been demonstrated in a relevant software-operations environment, with live task execution, governance, traceability, memory, evaluation, and recovery loops. RAII funding would advance the platform toward TRL 7-8 through vertical PME pilots, compliance hardening, onboarding, and sector-specific commercialization.

Avoid claiming TRL 8-9 until there are named customer pilots, production SLA evidence, and repeatable sector KPI reports.

## Capability Framing

Use this wording for the VertiSwarm product claim:

> VertiSwarm AI packages Company OS into vertical agent swarms: small specialist teams that share a governed company memory, operate across dashboards, databases, and browser/API/document surfaces, and improve through trace-backed diagnosis, repair proposals, re-runs, and approval gates.

This is stronger and safer than saying the system is already a fully autonomous self-healing enterprise operator.

| Capability | Proposal language | Current proof anchors | TRL-safe status |
| --- | --- | --- | --- |
| Per-business-type specialization | Each vertical module contains domain playbooks, schemas, KPIs, compliance constraints, failure patterns, and specialist agent roles tuned to a business type such as logistics, finance, SaaS operations, clinical operations, or manufacturing supply chain. | Company memory and skills in `docs/company-os/TASK_OS_SYSTEM_MAP.md`; schema semantics in `docs/company-os/schema-catalog-agent-tools.md`; work modes and specialist handoff policy in `web/company-console/app/lib/agent-chat-prompt-policy.mjs`; KPI/eval pack contract in `docs/company-os/agent-quality-observability-product.md`. | Prototype foundation exists; RAII funds vertical playbooks, datasets, KPI packs, and pilot validation. |
| Self-diagnosis and self-healing | The platform detects tool failures, stalls, missing context, policy violations, and low-confidence outputs; it explains the cause, proposes a bounded repair or reroute, re-runs the task, and requires approval for durable changes. | Harness diagnosis in `web/company-console/app/lib/harness-repair.ts`; trace-to-skill/reflex loop in `docs/company-os/trace-to-skill-promotion-contract.md`; eval/refiner artifacts in `docs/EVAL_AND_META_HARNESS.md`; red-squigglies drift guard in `scripts/agent-red-squigglies.sh`. | Partial but credible TRL 6: diagnosis, repair proposal, re-run, and gates exist; fully autonomous recovery across all vertical surfaces remains a pilot objective. |
| Swarm behavior | Lightweight agents can be assigned by role, hand off tasks, coordinate through the task ledger, and use shared memory, traces, and governance to complete multi-step work. | Agent/persona ledger, task operations, handoffs, worker execution, and governance in `docs/company-os/TASK_OS_SYSTEM_MAP.md`; native worker path in `config/COMPANY_OS_HARNESS.md`; action/event contracts in `config/company-os-truth.json`. | Prototype swarm/control-plane behavior exists; dynamic spin-up/disband UX and sector-specific orchestration policies need pilot hardening. |
| Dashboard surface | Agents can interact with the operator console and browser-backed sessions, capture UI evidence, and support dashboard proof workflows. | Browser harness in `docs/company-os/BROWSER_HARNESS.md`; browser snapshot/tool references in `docs/company-os/native-snapshot-gepa-harness.md`; UI verification guard in `scripts/agent-red-squigglies.sh`. | Partial: browser/dashboard contract exists; a fresh vertical dashboard automation demo is still required. |
| Database surface | Agents can inspect schema catalogs, search tables/columns by business text, run safe schema-aware queries, and use DB evidence to generate operating dashboards and checks. | `docs/company-os/schema-catalog-agent-tools.md`; `docs/company-os/db-to-cxo-intelligence.md`; ledger/database path in `docs/company-os/CANONICAL_PRODUCT_PATH.md`. | Strong prototype for read/query/intelligence; production write/rollback needs tightly scoped pilot controls. |
| Browsing/API/document surface | Agents can use connector catalogs, accounts, sessions, trigger subscriptions, document parsing, and browser/session connectors as external work surfaces. | Connectors in `docs/company-os/TASK_OS_SYSTEM_MAP.md`; `docs/company-os/connectors-sessions-and-triggers.md`; integrations in `config/COMPANY_OS_INTEGRATIONS.md`; document parsing in `docs/company-os/document-parsing.md`. | Foundations exist; productized OAuth, external portal playbooks, and customer-specific connector validation remain commercialization work. |

## Evidence Matrix

| Claim | Current evidence | Evidence status | Gap before commercialization claim |
| --- | --- | --- | --- |
| One-command working product spine | `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`; `bash scripts/company-os-up.sh`; default ports `3050` and `3847` | Demonstrated product path exists | Record a fresh install/startup video and attach logs from a clean machine |
| Agent-chat delegates real work to a worker path | `docs/company-os/TASK_OS_SYSTEM_MAP.md`; `config/COMPANY_OS_HARNESS.md`; `scripts/company-os-harness.sh` | Product architecture and scored harness path exist | Run a fresh RAII demo workflow and preserve NDJSON/log artifacts |
| Persistent task/world ledger | `docs/company-os/TASK_OS_SYSTEM_MAP.md`; `src/bin/hsm_console.rs`; `src/company_os/`; `migrations/` | Implemented in repo architecture | Add screenshots/API exports showing task, run, governance, and artifact rows |
| Immutable/auditable trace trail concept | `docs/company-os/TASK_OS_SYSTEM_MAP.md`; `docs/company-os/trace-to-skill-promotion-contract.md`; run trace artifacts under `runs/**.trace.jsonl` | Evidence exists for trace capture and governed promotion | Package trace samples with redacted fields and a human-readable trace report |
| Human-in-the-loop governance | `docs/company-os/trace-to-skill-promotion-contract.md`; `docs/company-os/enterprise-90-day-readiness-pack.md`; governance and approval surfaces in Company OS docs | Strong prototype evidence | Demonstrate an approval-gated high-risk action in the RAII demo |
| Self-healing / recovery loop | `docs/company-os/trace-to-skill-promotion-contract.md`; `docs/EVAL_AND_META_HARNESS.md`; `web/company-console/app/lib/harness-repair.ts`; `tasks/todo.md` verification notes | Partial: trace diagnosis, repair proposals, re-run/approval gates exist | Show an end-to-end failure -> diagnosis -> proposed fix -> re-run success -> human approval demo |
| Evaluation harness and scored regression | `docs/EVAL_AND_META_HARNESS.md`; `config/COMPANY_OS_HARNESS.md`; `scripts/company-os-harness.sh smoke`; `runs/hsm_native/*`; `runs/hil/*`; `runs/longmemeval/*` | Strong technical evidence | Run a clean, dated `company-os-harness.sh smoke` and export summary metrics |
| Long-memory / cross-session performance | `docs/HSM_NATIVE_BENCH.md`; `runs/hsm_native/report_gpt54_v5.json`; `runs/hsm_native/tasks_gpt54_v5.jsonl` | Strong benchmark evidence; documented Apr 6, 2026 run shows baseline answer accuracy 0.56 -> hsm-full 1.00 | Copy a preserved benchmark snapshot into a committed evidence folder if needed |
| Secure credentials and enterprise readiness | `docs/company-os/enterprise-90-day-readiness-pack.md`; `docs/company-os/PRODUCTION_READINESS_POLICIES.md`; P0 delivered auth gate, credential encryption mode, high-risk audit logs; `GET /api/company/production-readiness/contract` | P0 implemented plus production-readiness contract for writes, OAuth, and evidence | Finish RBAC, retention engine, incident response evidence, tenant hardening, and guarded write execution |
| Connectors/sessions/triggers for enterprise surfaces | `docs/company-os/TASK_OS_SYSTEM_MAP.md`; `docs/company-os/connectors-sessions-and-triggers.md`; `config/COMPANY_OS_INTEGRATIONS.md` | Live/partial foundations exist | Validate one dashboard, one database, and one external portal workflow for a vertical pilot |
| Browser/dashboard automation | `docs/company-os/BROWSER_HARNESS.md`; `scripts/agent-red-squigglies.sh` browser evidence checks | Partial; browser harness contract exists | Produce real in-app browser smoke evidence for `/workspace/start` and a vertical dashboard task |
| PME cost-efficiency claims | Proposal target metrics only | Not yet evidenced | Need timed baseline-vs-agent pilots and error-rate/cost reports |

## Production Readiness Workstream

The first production-readiness slice is now explicit and machine-readable:

- Backend contract: `GET /api/company/production-readiness/contract`
- Rust implementation: `src/company_os/production_readiness.rs`
- Operator doc: `docs/company-os/PRODUCTION_READINESS_POLICIES.md`

This contract keeps production writes in `dry_run_shadow` by default, requires idempotency, approval, rollback evidence, and post-write verification, and blocks deletes, bulk updates, payments, customer email sends, credential changes, and cross-tenant data moves until an explicit mutation policy exists.

It also defines OAuth polish gates: provider scopes, PKCE/server-side exchange, state nonce binding, encrypted token storage or external credential provider, visible refresh health, disconnect/revocation, and reapproval for scope changes.

For customer-specific evidence, it requires a scenario folder with baseline, stream/trace, governance, rollback or repair evidence, screenshots, and metrics before claiming productivity savings.

## Minimum RAII Demo Evidence To Generate Next

Create a dated folder such as `docs/pitch/evidence/2026-06-vertiswarm-demo/` with:

1. `startup.log`: output from `bash scripts/company-os-up.sh` or `bash scripts/company-os-harness.sh smoke`.
2. `runtime.json`: `GET /api/agent-chat-runtime` response.
3. `health.json`: `GET /api/company/health` response.
4. `demo-task.ndjson`: agent-chat stream from one vertical workflow.
5. `trace.jsonl`: trace export proving tool calls, outcomes, timestamps, and finalization.
6. `governance.json`: approval/gate event for one high-risk action.
7. `repair-loop.jsonl`: failure diagnosis plus successful re-run, if available.
8. `screenshots/`: Start page, task run, trust trail, approval inbox, and result view.
9. `metrics.md`: time saved, manual baseline, agent runtime, number of tool calls, intervention count, and error corrections.

Local pack generator:

```bash
HSM_E2E_REPORT_PATH=runs/agentchat-ux-audit/agent-chat-endpoint-check.json \
  node scripts/generate-persona-evidence-pack.mjs
```

The generator writes `runs/evidence-packs/<timestamp>/persona-evidence-pack.json` plus the health/runtime/demo/trace/metrics files above. Missing proof is recorded as `unavailable_reason` rather than upgraded into a TRL claim.

## Suggested TRL 6 Demo Workflow

Use a logistics or finance PME scenario because it naturally exercises all three surfaces:

1. Dashboard: read an order/status dashboard and identify exceptions.
2. Database: query or update a controlled Postgres table with validation and rollback notes.
3. Browser/document: fetch a supplier/customer portal page or document and extract structured fields.
4. Governance: require human approval before sending, updating, purchasing, or committing any high-risk action.
5. Trace: export the run with tool events, timestamps, final answer, and verifier status.
6. Recovery: intentionally break one input or endpoint, then show diagnosis, reroute/retry, and a successful final state.

## Funder-Safe Language

Use:

- "Working prototype demonstrated in a relevant operational environment."
- "Governed automation with human approval gates for high-risk actions."
- "Traceable accountability and liability-risk reduction through audit logs."
- "Self-healing prototype path: failure detection, diagnosis, repair proposal, re-run, and approval."
- "Pilot KPI targets of 40-60% labor/error-cost reduction to be validated with Quebec PMEs."

Avoid:

- "Fully eliminates liability."
- "Fully autonomous company operations."
- "Production-ready for regulated enterprises."
- "Proven 40-60% savings" before pilot data exists.

## Grant Narrative Insert

VertiSwarm AI builds on an existing TRL 6 Company OS prototype that already demonstrates a working agent execution spine: local startup, task ledger, agent-chat worker execution, memory, governed approvals, trace capture, evaluation harnesses, and trace-to-skill promotion gates. Current evidence includes runnable smoke scripts, benchmark outputs, trace JSONL artifacts, human-in-the-loop promotion contracts, and enterprise-readiness documentation. The RAII project will convert this prototype into vertical PME modules by generating sector-specific workflows, producing pilot KPI evidence, hardening compliance controls, and packaging repeatable onboarding for Quebec SMEs.
