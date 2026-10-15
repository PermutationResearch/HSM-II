# Company OS — Product Introduction

**Prepared for:** Commit (AWS funding + technical build support)
**Company:** Permutation Research
**Product:** HSM-II Company OS
**Date:** 2026-08-06
**Stage:** Working prototype (self-assessed TRL 6), pre-revenue, self-hosted only

---

## In one line

**Company OS is the operational layer between an AI agent and the company that deploys it** — it controls what the agent sees, decides when it must ask a human, records every decision it makes, and turns each completed task into reusable knowledge the next task inherits.

## The short version

Teams can build an AI agent that demos well in a week. Almost none of them can keep it in production for six months. The failure is not the model — it is that nobody built the operating environment around it: no policy for what context the agent sees, no model of when it is allowed to act on its own, no audit trail when something goes wrong, and no mechanism for the system to get better instead of repeating the same mistakes.

We built that environment. It is a Postgres-backed control plane in Rust that runs every unit of agent work through the same five-phase loop — **Signal → Frame → Execute → Gate → Compound** — where a *different* agent verifies the work before anything ships, spend is capped per agent, every approval and escalation is written to an immutable ledger, and successful executions are distilled into versioned skills that later runs reuse.

It is deliberately model-agnostic. The intelligence lives in the OS — the skill library, the governance log, the learned human-in-the-loop patterns — not in any model. Switching from a local Llama to Claude to **Amazon Bedrock** is a configuration change, and everything the system has accumulated carries over.

**What we need from Commit:** the product runs today only as a self-hosted stack a customer installs themselves. To sell it we need a hosted, multi-tenant, compliance-credible environment — and that is an AWS build. Details in §7–§9.

---

## 1. The problem we are solving

### The pattern

A team spends three to six months building an agent workflow. It demos beautifully. They deploy it. Within 90 days:

- the agent surfaces stale context — a superseded compliance rule, a deprecated API field, a resolved ticket — and presents it as current;
- it takes a consequential action (a payment, a commit, a customer-facing reply) that should have paused for a human, and does not ask;
- every new tool the team wants to connect turns into an adapter sprint;
- when something goes wrong, there is no record of *why* the agent decided what it decided.

They do not fix it. They pull the agent and go back to doing the work manually.

### Why it keeps happening

| What is missing | What breaks |
|---|---|
| No context policy | Memory grows without bound → output quality degrades |
| No trust model | The agent either asks about everything or acts on things it should not |
| No governance log | Post-incident review is impossible; so is compliance sign-off |
| No compounding mechanism | Run #50 costs exactly what run #1 cost, and repeats its mistakes |

This is documented, not anecdotal. McKinsey's *State of AI* (November 2025, n=1,993 across 105 countries) found **62% of organizations piloting AI agents but only 23% actually scaling them**. Gartner measured the median prototype-to-production time for AI at **eight months**, with fewer than half of projects ever arriving.

### The insight

The teams that are still running agents at month six all built — deliberately or by accident — a thin operational layer around them. They did not build a better agent. They built the **OS around the agent**. Nobody sells that OS as a product.

---

## 2. What we are building

Company OS is a control plane, not an agent framework. Customers keep whatever agents they already have; those agents call into Company OS, and Company OS governs them.

Four capabilities, which only work as one system:

**Context governance.** What the agent sees is decided by policy — role, workflow phase, task — not by similarity search alone. The same compliance document is foregrounded during `reviewing` and discarded during `executing`. Retrieval by policy, with similarity as a component rather than the whole strategy.

**Earned autonomy (human-in-the-loop learning).** High-risk actions pause for approval. Every approval and every override is recorded. After a consistent pattern of approvals on an identical decision shape, the action's mode moves from *ask* to *auto* — the agent earned that autonomy, and the ledger shows exactly how. The edge case it has never seen still pauses.

**Governance ledger.** Every approval, escalation, phase failure, and spend event is written to an append-only Postgres ledger, enforced at the database level rather than by application convention. The Gate phase requires a *different* agent than the one that did the work to sign off; nothing ships with an open approval.

**Compounding skill library (CASS).** Successful execution traces are harvested, distilled into named and versioned skills, gated by a consensus jury, and made available to every agent in the company. Skills are content-hashed and lock-filed, so a mutated skill must pass the Gate again before reuse. The tenth time the system handles a compliance review costs a fraction of the first.

The four reinforce each other: the skill library improves execution → better execution produces cleaner governance data → cleaner governance data improves the policy layer → better policies produce higher-quality traces for the skill library to distill.

---

## 3. The goal

**Near-term (12 months): make agent deployments survive contact with production, and make that survival auditable.**

Concretely, a customer should be able to point their existing agents at Company OS and get four things they do not have today: a defensible answer to "why did the agent do that?", a declining human-approval burden that they can see falling in a chart, a hard spend ceiling per agent, and a system whose cost-per-task decreases with volume instead of staying flat.

**Longer-term: be the operational substrate for agent deployments the way Postgres is the substrate for application state.** Model-agnostic by design, so it survives every model generation instead of being invalidated by one.

**What success looks like in 12 months, measurably:**

| | Today | 12-month target |
|---|---|---|
| Deployment model | Self-hosted only, operator installs it | Hosted multi-tenant on AWS + customer-VPC option |
| Paying customers | 0 | First cohort of design partners converted, with pilot KPI evidence |
| External-reality proof gaps | 4 open rows in our own ledger | 0 |
| Compliance posture | Production-readiness contract defined | SOC 2 Type I path underway |
| Model providers | Local / Anthropic / OpenAI / OpenRouter | + Amazon Bedrock as a first-class governed provider |

---

## 4. How it works

Every unit of work — a task, a goal, a scheduled heartbeat, an incoming message — runs the same loop:

```
Signal  →  Frame  →  Execute  →  Gate  →  Compound
   ↑                                          │
   └──────────── Repair ──────────────────────┘
```

| Phase | What happens | Hard exit condition |
|---|---|---|
| **Signal** | Work enters; a directly responsible individual is assigned; duplicates rejected | Task has an owner, no duplicate open |
| **Frame** | A Council of agents challenges the approach *before* any work starts | Framing artifact exists; complexity assessed |
| **Execute** | Workers edit content clones from the VCS broker, not their own git worktrees; spend tracked per agent against a budget | Deliverable produced, spend within budget |
| **Gate** | A **different** agent verifies; nothing ships with open approvals | Verifier signed off |
| **Compound** | Successful traces promoted to durable memory and versioned skills | Skill upserted; task closed |

When a phase fails, **Repair** rebuilds context from Postgres and re-enters the loop. Two consecutive failures escalate to governance automatically.

**The design decision that makes this work:** context lives in Postgres, not in the agent's context window. An agent that crashes, restarts, or has its window flushed re-enters by reading one endpoint that returns the full operational picture — open governance events, recent task trail, spend against budget, heartbeat state. Nothing is assumed to survive between runs. This is our answer to context decay, and it is why the system tolerates cheap models: the intelligence is in the substrate.

---

## 5. What actually exists today

This section is deliberately conservative. Everything below is in the repository and verifiable.

**Codebase:** ~530,000 lines of Rust across 16 crates (tests included), 2,407 Rust test functions, 221 Postgres migrations, a Next.js operator console (336 first-party TypeScript files), and a one-command local bring-up (`bash scripts/company-os-up.sh`).

**Working end-to-end:**

- Multi-tenant Postgres control plane with company isolation, role-separated database credentials, and append-only event ledgers enforced by database triggers
- The full five-phase loop with separate-verifier enforcement on handoffs, promotions, email approvals, eval review, and self-improvement application
- Human-in-the-loop pause/approve/override with recorded outcomes, and mode transitions driven by that record
- Per-agent and per-role spend tracking with hard-stop enforcement at task checkout
- Trace capture → skill distillation → consensus gate → promotion, running on a timer
- An evaluation and regression harness: a policy change that would lower the quality rate is blocked before it applies
- Model routing across local Ollama, Anthropic, OpenAI, and OpenRouter with automatic failover
- An MCP server exposing the control plane to external agent clients
- Docker Compose deployment (Postgres + API)

**Benchmark evidence:**

- *Long-memory suite* (25 tasks, 2026-04-06, committed report): baseline answer accuracy **0.56 → 1.00** with the full stack; stale-fact suppression **0.92 → 1.00**; explanation grounding **0.76 → 1.00**. This is the clearest measurement of what the memory and context layer actually buys.
- *YC-Bench* (external agentic business simulation): 186 runs across 18 company configurations, same model and same seeds, varying only the governance context loaded. All 18 configurations returned a positive average; the spread between best and worst was **$354K on a $200K starting balance — attributable entirely to context quality, not model capability**. Total compute cost: **$0** (free-tier model). Reproducible with a single command in the repo.

**Honest gaps.** We keep a *Reality Proof Ledger* — a machine-enforced record of code that is built and tested but has never been run against the real external system it targets, with an enforced cap of two slices before one real call is required. Four rows are currently open, and one of them is an AWS row (§7). We would rather show you that ledger than have you find it.

---

## 6. What does not exist yet

Stating this plainly, because it is precisely what we are asking for help with:

- **No hosted environment.** Today a customer installs it themselves. There is a Fly.io stub in `deploy/` and nothing else. This is the single largest blocker to a first paying customer.
- **No billing or metering.** Usage is tracked internally but there is no path from usage to an invoice.
- **No self-serve identity.** No signup, no OAuth, no workspace invites, no password reset.
- **Multi-tenancy hardening incomplete.** Row-level security exists but per-tenant isolation is not finished to a standard we would defend in an enterprise security review.
- **No compliance certification.** We have a written production-readiness contract that keeps production writes in shadow mode by default and blocks deletes, bulk updates, payments, and customer email sends until an explicit mutation policy exists — but no SOC 2.
- **No production SLA evidence, and no named customer pilot with KPI data.** We claim TRL 6 and deliberately do not claim more.

---

## 7. Why AWS, specifically

This is not a generic "we need cloud credits" ask. Three reasons AWS is the structurally correct platform for this product.

**1. The compliance argument is our sales argument.** Our core promise is governed, auditable agent execution that a regulated buyer can defend. Many of those buyers cannot route operational workflow data through a third-party AI service. Running Company OS inside the customer's own AWS account — with **Bedrock** for inference, **KMS** for credential encryption, **Aurora PostgreSQL** for the ledger, and audit provenance the customer owns — converts our hardest objection into our strongest feature. No other cloud gives us that packaging with equivalent enterprise procurement reach.

**2. Bedrock fits our architecture without a rewrite.** Company OS is model-agnostic by construction: the skill library, governance log, and learned approval patterns live in the OS, so a provider is a configuration parameter. Adding Bedrock is a provider adapter, not an architectural change — and it gives our enterprise tier an inference path where data never leaves the customer's VPC. We already evaluated Bedrock's asynchronous inference API and documented the findings.

**3. One AWS item is shovel-ready right now.** We built and contract-tested a durable recovery broker on **AWS Step Functions** (Standard workflows, `bedrock:invokeModel` integration, bounded output schema). It has never been run, for one narrow reason: no state machine is deployed to point it at. The credentials are configured; the target is not. This is a days-of-work item that closes a row in our own proof ledger, and it is representative of the class of blockers Commit is positioned to remove.

---

## 8. What the funding and technical support would build

Ordered by what unblocks revenue soonest.

**Phase 1 — Hosted environment (the blocker).**
ECS Fargate or EKS for the `hsm_console` API and worker fleet; Aurora PostgreSQL Serverless v2 for the control-plane ledger with point-in-time restore and a verified restore drill; S3 for trace, artifact, and evidence-pack storage (today these are JSONL files on local disk, which does not survive a real deployment); Secrets Manager and KMS for the just-in-time credential model; CloudWatch plus OpenTelemetry for the observability and incident-response evidence an enterprise buyer asks for. Outcome: a customer can sign up and use the product without us installing it.

**Phase 2 — Bedrock as a first-class governed provider.**
A Bedrock adapter behind the existing provider abstraction, plus the enterprise deployment story: Company OS running in the customer's account, inference on Bedrock, ledger in their Aurora, nothing crossing their VPC boundary.

**Phase 3 — Step Functions recovery broker, promoted.**
Deploy the state machine, run one real recovery transcript, retire the ledger row, promote the broker from contract-tested to production.

**Phase 4 — The compute that makes the product compound.**
This is where credits are genuinely consumed rather than merely convenient. The evaluation harness and the skill-distillation loop are both compute-heavy and both run continuously: every candidate policy change is evaluated against a regression gate before it applies, and every successful trace is a distillation candidate. Today we throttle both to what a laptop and a free-tier model can absorb — which is why our benchmark evidence is 25 tasks and 186 simulation runs rather than an order of magnitude more. Sustained AWS compute converts our central technical claim from *demonstrated* to *measured at scale*.

**Phase 5 — Multi-tenancy and compliance hardening.**
Per-tenant isolation finished to enterprise standard, encrypted-at-rest tenant data via KMS, the retention and incident-response evidence a SOC 2 Type I requires.

---

## 9. Where we most want technical help, not just credits

Being specific, because this is the part money alone does not solve:

1. **Multi-tenant isolation review.** We have row-level security and role-separated database credentials. We want an AWS solutions architect to tell us where a determined tenant gets out — before a customer's security team does.
2. **Aurora topology for an append-only ledger.** Our governance events are append-only by database trigger, and the write pattern is unusual. We want the right instance class, connection-pooling, and read-replica shape rather than our first guess.
3. **Bedrock integration patterns for governed inference.** Specifically the enterprise deployment shape: Company OS in the customer's account, and what that means for our own operational visibility when we can no longer see the workload.
4. **The Step Functions broker, reviewed by someone who has run one in anger.** Our contract is built from documentation. It has never met a real state machine, and we know what that gap is worth.
5. **A cost model we can price against.** Our unit economics claim rests on cost-per-decision. We would rather derive that from a real AWS bill under real load than from an estimate.

---

## 10. The ask

AWS credits sized to carry a hosted multi-tenant environment plus sustained evaluation compute through a design-partner cohort, and technical architecture support on the five items in §9.

**What we can commit to in return, with dates:** a hosted environment serving external users; the Step Functions row retired with a real recovery transcript; a Bedrock adapter in the shipped provider set; and pilot KPI evidence from named design partners — the evidence that moves us from TRL 6 to a defensible TRL 7 claim.

---

## Appendix A — Anticipated questions

**"Why won't AWS build this?"**
AWS will build agent infrastructure and will offer governance at cloud scale. What hyperscalers do not build is an *opinionated operational model* for how agent trust is earned and how skills compound, because that requires prescribing how customers structure their work. AWS sells primitives; we are a running system with opinions baked in, and the opinions are the product. We are complementary, not competitive — we are a workload that consumes Bedrock, Aurora, and Step Functions, and one whose enterprise pitch is *stay inside your AWS account*.

**"Why not LangChain / CrewAI / Composio?"**
They are agent-composition frameworks and connector catalogs. We sit underneath: an existing LangChain agent calls Company OS and gets governance, context policy, earned autonomy, and a compounding skill library it did not have. We do not replace anyone's agent.

**"What is the defensibility?"**
The skill library and governance history are generated from a specific customer's operational patterns and cannot be reproduced without running that customer's workload. A competitor can copy the architecture; they cannot copy what is inside a live deployment. Migration cost rises with every completed task.

**"What if a model provider changes pricing or sunsets an API?"**
Nothing breaks. The system routes local models by default and treats cloud providers as configurable fallbacks. Everything accumulated — skills, governance log, approval patterns — is stored in the OS, not in any model. This is also why open-source model improvements are automatically product improvements for our customers, at no cost to them.

**"How do you handle credentials?"**
Never held in process memory. Just-in-time resolution from the vault or environment, one lookup per call, full audit trail, SSRF protection on outbound calls. On AWS this becomes Secrets Manager plus KMS.

---

## Appendix B — Claims to verify before submitting

The following appear in our existing investor deck. They are **not** used above, because I could not verify them in the repository. Confirm each with a preserved artifact before putting it in front of Commit:

- "847 API operations ingested from a single spec in 3.2 seconds"
- "3× reduction in human interruptions within 30 days"
- "Zero credential leaks across 12,000+ tool executions"
- "3 design partners in active integration; LOIs pending from 2 Series B+ companies"

Everything cited in §5 is backed by a committed file, a runnable script, or a published third-party report.
