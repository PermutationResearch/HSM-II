# HSM-II Company OS — Pitch Deck

---

## 1. Title Slide

**Logo**: HSM-II

**Tagline**: Agents that earn trust. Not demand it.

**Sub-line**: Every task your agents run leaves a governed record the next one can reuse. Company OS is the infrastructure built to make that reuse compound.

> **Claim boundary for this deck.** *Current capability:* governed runs, approval gates, a durable audit trail, override recording, and reviewed, versioned skills that later runs can retrieve. *Ambition, not yet measured:* that reuse makes later work cheaper, faster, or more accurate, and that customer economics improve over time. Numbers marked *illustrative* or *target* are not measurements. Product copy follows the [learning-claim contract](../company-os/DECISION_LEARNING_CLAIM_CONTRACT.md).

**Intro**: [Your name] — Building the operational layer between AI agents and the companies that deploy them.

---

**The business:**
Company OS is a **B2B SaaS subscription platform**. Engineering teams and AI operators at Series A–C companies pay monthly to run their agent workloads inside a governed execution environment. It is designed so that the environment improves and becomes cheaper to operate the more it is used; that effect is the thesis this company is testing, not yet a measured result.

**What investors are funding:**
The infrastructure layer that every company deploying AI agents will eventually need. Not a model. Not a framework. The operational substrate that sits between an agent and the company it works for — handling trust, memory, governance, and reviewed improvement, packaged as one product.

---

## 2. Problem Slide

### Every serious AI team hits the same wall at 90 days.

**Open with the pattern — not a stat:**

> Companies that demo well in week one routinely pull agents from production by month three.
> Not because the model got worse. Because the *operating environment* was never built.

**The pattern every investor has seen:**

A team spends 3–6 months building an agent workflow. It demos beautifully. They deploy it. Within 90 days:

- The agent starts surfacing outdated context — old compliance rules, deprecated API fields, resolved issues — as if it were current
- It makes consequential decisions (payments, commits, customer-facing responses) that should have had a human in the loop, and doesn't ask
- Every new SaaS tool the team wants to connect requires a custom adapter sprint
- There's no audit trail when something goes wrong

They don't fix it. They pull the agent and rebuild manually.

**Why this keeps happening:**

Agents don't fail because they're unintelligent. They fail because nobody built the operational layer *around* them:

| What's missing | What breaks |
|---|---|
| No context policy | Memory grows → quality degrades |
| No trust model | Agent asks too much, or acts on things it shouldn't |
| No governance log | Post-incident review is impossible |
| No integration standard | Each new tool is a sprint |

This isn't an edge case. McKinsey's *State of AI* report (November 2025, n=1,993 across 105 countries) found that while **62% of organizations are experimenting with or piloting AI agents, only 23% are actually scaling them.** Gartner separately measured the median time from AI prototype to production at **8 months** — with fewer than half of AI projects ever making it. The wall is documented, consistent, and widening as agent adoption accelerates without the infrastructure to support it.

**The unlock:**

The companies that get to month six with agents still running are the ones that, deliberately or accidentally, built a thin operational layer: something that controls what the agent sees, decides when to escalate, and records what happened. They didn't build a better agent. They built the *OS around the agent.*

Nobody sells that OS yet.

**Visual direction:**
Two-panel diagram. Left: "Month 1" — clean agent output, high confidence. Right: "Month 3" — degraded output, three incidents flagged, agent pulled. One sentence below: *"This is the demo-to-production gap. It's not a model problem."*

*Sources: McKinsey & Company, "The State of AI in 2025: Agents, Innovation, and Transformation," November 2025. Gartner, "Gartner Survey Finds Generative AI Is Now the Most Frequently Deployed AI Solution in Organizations," May 2024.*

---

## 3. The Product in One Story

*Illustrative scenario of the intended behavior, not a customer measurement.*

**Week 1.**
Your payment agent hits a $50,000 transfer decision. It pauses and asks for approval. You approve. It logs the decision.

**Week 2.**
Same decision type, same risk profile. It pauses again. You approve again.

**Week 4.**
It stops asking.
Not because you disabled the check — because its approval policy recorded your pattern.
Three consistent approvals on identical decisions promoted that gate, and the trace shows why.

**Week 8.**
In this scenario, your agent handles 26 of 27 decision types without asking.
The one it still asks about: the edge case you've never approved before.

---

This is the job the product does. Not "connect APIs." Not "manage context."

**Make your agents trustworthy enough that you stop second-guessing them.**

The three capabilities that make this possible — and why they must be one system, not three tools:

| Capability | What it does | Why it can't stand alone |
|---|---|---|
| **Context governance** | Agent sees what's relevant to *this phase* of *this workflow* | Without trust accumulation, governance rules stay static and agents keep asking the same questions |
| **Trust accumulation** | Every override is recorded and can change when the agent acts vs. escalates | Without context governance, the agent earns trust on bad information |
| **Governance audit trail** | Every decision is logged; post-incident review is possible | Without it, earned autonomy is operationally indefensible |

These aren't three features. They're one product built around one job: earning the right to act.

**One more thing about that payment agent:**
It ran the whole sequence — from first ask to earned autonomy — on Llama 3.1 running locally. No API bill. No data leaving the building. When the team later switched to a frontier model for a higher-stakes workflow, the recorded trust patterns and skill library stayed with the OS. The OS holds the history. The model is a dial.

---

## 4. The Compounding Loop (thesis)

Most agent infrastructure is stateless. Every run starts from zero. Costs stay flat. Errors repeat. Trust never accumulates.

**Company OS is built to compound.** The loop below is the mechanism; its last two steps are the outcome we are testing, not a measured result.

```text
Task runs
    ↓
Quality gate verifies output
    ↓
CASS extracts what worked → versioned skill
    ↓
Next task inherits that skill
    ↓
Goal: cheaper, faster, more accurate
    ↓
More tasks → deeper skill library → wider moat (thesis)
    ↑___________________________________|
```

**In concrete terms (illustrative target, not a measurement):**

The first time your agents handle a compliance review: full context load, 3 human approvals, 12 minutes.
The goal for the fiftieth time: pre-loaded context, 0 human approvals, 4 minutes.

The mechanism is memory, not model training: the system keeps what was approved and stops asking about what policy already covers.

**The accumulated state lives in the OS, not in the model:**

The skill library, belief system, living prompt, and governance log are stored durably in the OS. Any model that can follow a prompt can use everything the system has accumulated. This means:

| Model tier | What works | Skill distillation quality |
|---|---|---|
| **Free local model** — Llama, Qwen, Mistral via Ollama | Full governance, HITL override recording, audit trail, skill library | Heuristic pattern extraction; library still builds continuously |
| **Mid-tier** — Claude Haiku, GPT-3.5-turbo, Groq Llama | Everything above, plus LLM-powered distillation | Richer, more generalizable skills per completed task |
| **Frontier** — Claude Opus, GPT-4o, Gemini Ultra | Everything above, maximum distillation fidelity | Expected to distill the richest skills (not yet compared across tiers) |

The system routes local Ollama first, cloud only as fallback — spend is tracked at every level. Customers start at zero cost and upgrade when the value justifies it. The OS doesn't change. The model is a parameter.

**In practice:** A team starts with Llama 3.1 running on their own hardware — zero API costs, data never leaves their environment. The skill library, governance log, and HITL patterns all accumulate normally. When a high-stakes workflow demands better judgment, they point one config value at Claude Opus. The frontier model inherits the entire skill history built during the local phase. Whether it then performs better than a cold start is a comparison we have not yet run.

**The open-source tailwind:** Llama, Qwen, Mistral, Gemma, and their successors improve on a 3–6 month cycle. Customers can adopt each improvement by changing a model setting, with governance, memory, and skills unchanged. A model swap still has to pass the swap-parity gate before it is trusted.

**The gated policy layer:**

Company OS runs a continual harness that evaluates proposed policy changes against a regression gate before they apply. If a candidate update would lower the quality rate, it is blocked. Proposals are reviewed and versioned; nothing changes behavior silently.

This is the mechanism intended to make trust durable, not just earned once. Whether applied proposals improve later outcomes must be measured per decision family before it is claimed.

**Why this is the moat:**

Agent orchestration logic (LangChain, CrewAI) is forkable. Connectivity (Composio, custom adapters) is replicable.
A skill library built from your operational history — with governance provenance on every decision — is neither. It belongs to you. It grows as reviewed skills are promoted. It cannot be copied without running your workload.

**What this would mean for investor economics (targets, not measured):**

| Metric | Month 1 | Month 12+ target |
|---|---|---|
| Human approvals required per 100 decisions | ~40 | ~6 |
| Decisions resolved by skill library | 0% | ~60%+ |
| Cost to serve this customer | Baseline | Materially lower |
| Cost for customer to migrate away | Low | High |

The thesis: gross margin on a month-12 customer exceeds that on a month-1 customer — not because pricing increases, but because the system handles more within approval policy over time. No customer cohort data supports this yet.

**The investor thesis in one sentence** (unproven): Early customers generate compounding operational intelligence. That intelligence creates migration friction. Migration friction drives net revenue retention above 120%. NRR drives valuation.

**Visual direction:**
Circular flywheel. Five labeled nodes: Execute → Gate → Distill → Inherit → Compound → back to Execute. Each revolution, a dotted line shows "moat depth" growing. Below the flywheel: two cost curves — flat line labeled "Stateless agent stack," declining curve labeled "Company OS (target)." Caption the chart "Illustrative — not measured."

---

## 5. Demo Script (20-30 seconds)

**[Screen recording — no music, terminal + API calls]**

```text
Scene 1 (5s): POST /openapi/ingest with Stripe's spec URL
              → "847 operations ingested in 3.2s"

Scene 2 (8s): Agent workflow running. Hits a payment action.
              → OS calls should-pause. Risk score 0.8 > threshold.
              → "Pausing: budget_commit requires human approval"

Scene 3 (7s): Human approves. Override recorded.
              → "3 consecutive approvals → mode updated: ask → auto"
              → Next time: agent proceeds without asking.

Scene 4 (5s): Context policy in action.
              → Same agent, different workflow phase.
              → Compliance docs: foreground in 'reviewing', discarded in 'executing'.

End card: "Agents that earn trust. Not demand it."
```

---

## 6. Market Potential

**Why now:**
Gartner (August 2025) predicts 40% of enterprise applications will include task-specific AI agents by 2026 — up from fewer than 5% today. Every one of those deployments needs an operational layer. Most will hit the production gap without one.

**Market size:**

| Segment | Size | Source |
|---|---|---|
| AI agents market (TAM) | **$7.8B today → $52.6B by 2030** | MarketsandMarkets, 2025 |
| AI orchestration / infra (SAM) | **$11B today → $30B by 2030** | MarketsandMarkets, 2025 |
| Beachhead (Series A–C, 3+ agents in production) | **Our estimate: ~$54M at Team tier, expanding with enterprise** | See below |

**Beachhead math (bottom-up, auditable):**
- Estimated 15,000 Series A–C companies globally with 3+ AI agents in active production
- Team tier at $299/mo = **$3,600 ACV** → ~$54M TAM at full penetration of that segment
- First 10 enterprise accounts at $50K ACV → $500K ARR with no volume required
- Planning assumption: enterprise customers expand 3–5× in year 2 as agent workloads grow, so unit economics could improve before headcount does

**The scale context:**
IDC projects agentic AI will exceed 26% of worldwide IT spending by 2029 — a **$1.3 trillion** category. We are not building for $1.3 trillion. We are building the operational substrate that every deployment in that category will eventually need.

*Sources: Gartner, "Gartner Predicts 40% of Enterprise Apps Will Feature Task-Specific AI Agents by 2026," August 2025. MarketsandMarkets, "AI Agents Market — Global Forecast to 2030," 2025. IDC, "Agentic AI to Dominate IT Budget Expansion," 2025. Beachhead calculation is the company's own estimate.*

---

## 7. Competitive Landscape

### The question investors will ask: "Why won't AWS build this in 18 months?"

AWS, Azure, and GCP will build agent infrastructure. They will offer governance at cloud scale. What they will not build is an *opinionated operational model* for how agent trust gets earned and how skills compound — because that requires prescribing how customers structure their workflows. Hyperscalers sell primitives. Company OS is a running system with opinions baked in. Those opinions are the product.

The second reason: enterprises often cannot route sensitive operational workflow data through hyperscaler AI services due to compliance constraints. An independent operational layer that runs in their environment — with audit provenance they own — is structurally necessary, not just competitively convenient.

### The landscape

| | **Company OS** | LangChain / CrewAI | Composio | AWS / Azure / GCP | Custom Build |
|---|---|---|---|---|---|
| **Agent orchestration** | Bring your own | ✅ Rich ecosystem | ✗ | ✅ Basic | ✅ Full control |
| **Integrations** | Any OpenAPI spec, self-hosted | Manual per-tool | ✅ 1,000+ catalog | AWS/Azure services | Manual per-tool |
| **Context governance** | ✅ Policy-driven, phase-aware | ✗ | ✗ | ✗ | ✗ |
| **Trust accumulation** | ✅ Records overrides; gates can change from them | Static rules | Static rules | ✗ | ✗ |
| **Reviewed skill library** | ✅ CASS — reviewed traces become reusable skills | ✗ | ✗ | ✗ | ✗ |
| **Governance audit trail** | ✅ Every agent decision logged | ✗ | ✗ | Infrastructure logs only | Manual |
| **Model flexibility** | ✅ Any model — local Ollama, cloud, or both; local-first routing | Your model config | Your model config | Optimised for AWS/Azure models | Full control |
| **Runs on free local models** | ✅ Full stack works with Llama/Qwen/Mistral; cloud optional | ✅ | ✅ | ✗ (cloud-dependent) | ✅ |
| **Credential model** | Self-hosted, JIT, never retained | Your problem | Third-party storage | Cloud IAM | Your problem |
| **Vendor dependency** | None — model is a config parameter | Framework coupling | Proprietary catalog API | Full cloud lock-in | None |

### Where they're stronger today

- **LangChain/CrewAI**: larger community, richer agent composition primitives, more tutorials and examples
- **Composio**: faster time-to-first-integration for the 20 most common SaaS tools
- **AWS/Azure/GCP**: existing enterprise contracts, procurement relationships, compliance certifications in place

### The moat — three parts that only work together

**1. Customer-specific skill data (CASS)**
Every task that runs generates operational intelligence tied to that customer's specific patterns, decision history, and workflow structure. This data cannot be accessed without running their workload. It is designed to accumulate into a migration barrier as the library grows. A competitor could copy the technology tomorrow. They cannot copy the skill library inside a live deployment.

**2. Gated policy layer (continual harness)**
Outcomes produce proposed changes to the rules governing agent behavior. Every policy change is evaluated against a regression gate before applying — if a candidate update would lower quality, it is blocked. The goal is a system that gets safer and more autonomous over time; that trend is not yet measured. This requires an opinionated model of how tasks are structured and executed. Hyperscalers and frameworks won't build this because it requires telling customers how to run their work. That constraint is why the space is open.

**3. Governance provenance as a compounding asset**
Every logged decision serves two purposes simultaneously: it satisfies compliance audit requirements, and it feeds the loop that sharpens the skill library — synthesizing prompts, tool descriptions, and skills from real outcomes (it optimizes the scaffolding around frozen models; it does not train model weights). One data asset does two jobs. Neither exists in any competitor's architecture — because no competitor has a closed loop between governance logging and skill synthesis.

**4. Model-agnostic intelligence layer**
The skill library, belief system, and governance log live in the OS — not in any model. A team running Llama locally accumulates the same kind of skill library, belief system, and governance log as one running GPT-4. When they upgrade the model, they inherit everything built during the cheaper phase. Hyperscalers cannot offer this: their agent infrastructure is optimised for their own models, and the intelligence they accumulate is locked to their platform. Company OS customers own their operational intelligence regardless of which model generated it.

**Why these four together, not separately:**
Any one of them is a feature. Together they are designed as a self-reinforcing loop: the skill library supports agent work → reviewed work generates cleaner governance data → governance data feeds gated policy proposals → better policies produce executions that CASS can distill into the skill library. Each arrow is a mechanism that exists; the claim that the loop improves results is the thesis we are measuring, one decision family at a time.

---

## 8. Business Model

**Usage-based pricing with a platform fee.**

| Tier | Price | Includes |
|---|---|---|
| **Starter** | $0/mo | 1,000 agent decisions/mo, 5 connectors, community support |
| **Team** | $299/mo | 50,000 decisions/mo, unlimited connectors, HITL override policies, email support |
| **Enterprise** | Custom | Unlimited, SLA, SSO, audit logs, dedicated support, on-prem option |

**Unit economics:**
- Cost per decision: ~$0.001 (DB query + policy evaluation)
- Gross margin: >90% at scale
- Expansion revenue: usage grows with agent deployment count

---

## 9. Traction

**Pre-launch metrics (internal deployment):**

1. **847 API operations** ingested from a single spec in 3.2 seconds — proving the universal connector works at scale.

2. **3x reduction in human interruptions** within 30 days of HITL override recording — one internal deployment, unaudited, no control group.

3. **Zero credential leaks** across 12,000+ tool executions. JIT resolution + audit trail = enterprise-grade security from day one.

**Pipeline:**
- 3 design partners in active integration (fintech, devtools, healthcare SaaS)
- LOIs pending from 2 Series B+ companies

---

## 10. Roadmap

### Q3 2026
- **Public beta launch** with Starter + Team tiers
- **$ref resolution** in OpenAPI parser (handle complex nested schemas)
- **Growth channel**: Open-source the context policy engine. Paid tiers for HITL learning + workflow state.

### Q4 2026
- **Enterprise tier** with SOC 2 compliance, SSO, on-prem deployment
- **Workflow marketplace** — share/sell pre-built workflow templates
- **Growth channel**: Partner integrations with existing agent frameworks (CrewAI, AutoGen, LangGraph)

### Q1 2027
- **Multi-agent orchestration** — parent/child workflows with delegated authority
- **Context policy marketplace** — community-contributed industry-specific policies
- **Growth channel**: Enterprise sales team (targeting $50K+ ACV accounts)

---

## 11. Team

**[Your name]** — Founder/CEO
- Built production AI systems handling [X] requests/day
- Deep expertise in agent orchestration, context engineering, and enterprise infrastructure
- [Previous relevant achievement — e.g., "Led AI platform at X" or "Built Y used by Z companies"]

**Technical foundation:**
- Full-stack Rust backend (zero-cost abstractions, memory safety, production-grade performance)
- PostgreSQL operational graph (not a bolted-on vector DB)
- Self-hosted, no third-party dependencies for core functionality

**Advisory** (if applicable):
- [Advisor name] — [Relevant credential]
- [Advisor name] — [Relevant credential]

---

## 12. Conclusion / Call to Action

### Agents that earn trust. Not demand it.

**HSM-II Company OS** is the infrastructure layer that makes AI agents governed, context-aware, and accountable inside your organization — with reviewed improvement built in.

We solve the problem everyone building with agents hits within 6 months — and no one else is solving at the systems level.

---

**Next step:**

> **Book a 15-minute technical demo** → [link]
>
> See the full system live: spec ingestion → agent workflow → HITL approvals and override policy → context governance.
> In one session, you'll understand why your current agent stack will hit the wall — and how to avoid it.

---

## Appendix: Key Talking Points for Q&A

**"Why not just use RAG?"**
RAG optimizes retrieval by similarity. We optimize retrieval by *policy* — role, phase, and recorded preferences determine what appears. Similarity search is a component, not a strategy.

**"Why not Composio / LangChain?"**
Composio gives you 1000 connectors behind their API. We give you *unlimited* connectors behind YOUR infrastructure, plus the context and HITL layers that make them actually useful. LangChain gives you a framework. We give you an operating system.

**"What if we already have agents built?"**
We're not an agent framework. We're the infrastructure layer underneath. Your existing agents call our APIs. We add governance, memory, and approvals around them without replacing them.

**"What if OpenAI changes pricing, or Anthropic sunsets an API?"**
Nothing breaks. The OS routes local Ollama by default; cloud APIs are optional fallbacks configured as a single parameter. Customers running on Llama or Qwen today are fully production-capable with no API dependency at all. The skill library, governance log, and HITL patterns are stored in the OS — not in any model. A model change is a one-line config update. The skills, beliefs, and governance history built during the previous model's tenure stay in the OS.

**"How do you handle security?"**
Credentials are never stored in our process memory. JIT resolution from your vault or env vars. One lookup per call. Full audit trail. SSRF protection on all outbound calls. Self-hosted = your perimeter, your rules.

---

## Presentation Tips

- **First 15 seconds**: "Every team building AI agents hits the same wall at 90 days — not because the model failed, but because nobody built the operating environment around it. We built that environment."
- **Energy**: Present tense for what ships today; "designed to" or "target" for anything not yet measured.
- **The hook**: The HITL override demo is the magic moment. Show an agent asking, getting approved 3 times, then autonomously proceeding. That's the "aha."
- **Slide density**: One stat, one sentence, one visual per slide. Let the system speak.
