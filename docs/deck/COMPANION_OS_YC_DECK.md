---
marp: true
theme: default
class: invert
paginate: true
header: "Companion OS"
footer: "Confidential · 2026"
style: |
  section { font-family: ui-sans-serif, -apple-system, "Inter", system-ui; padding: 60px 70px; }
  h1 { font-size: 56px; letter-spacing: -0.02em; }
  h2 { font-size: 38px; letter-spacing: -0.015em; }
  p, li { font-size: 22px; line-height: 1.45; }
  strong { color: #6ee7b7; }
  .sub { color: #94a3b8; font-size: 24px; margin-top: -10px; }
  .kicker { color: #94a3b8; font-size: 14px; letter-spacing: 0.16em; text-transform: uppercase; }
  table { font-size: 18px; }
  code { background: #0f172a; padding: 2px 6px; border-radius: 4px; }
---

<!-- ======================================================================= -->
<!-- WORKING BRAND: Companion OS                                              -->
<!-- Find-replace [BRAND] with whatever you settle on.                        -->
<!-- Markers like [TBD: …] are placeholders for inputs you haven't given yet. -->
<!-- ======================================================================= -->

# Companion OS

The operating system for autonomous software teams.

<p class="sub">Turn coding agents into managed teammates — with memory, governance, and an audit trail.</p>

---

## The problem

<p class="kicker">slide 2 · problem</p>

AI agents can write code.
**Companies still can't deploy them safely at team scale.**

- Work breaks on **handoffs** between agents
- **Memory disappears** between runs
- **Approvals are ad hoc** — Slack threads, screenshots, vibes
- **No audit trail** when an agent ships a regression
- **Spend is invisible** until the bill arrives

> AI is a copilot for individuals. There's no operating system for an AI workforce.

---

## The solution

<p class="kicker">slide 3 · solution</p>

**Companion OS is the control plane for agent work.**

| | |
|---|---|
| **Task graph** | Issues flow through Backlog → In Progress → Review → Done, with agents as accountable owners |
| **Shared memory** | Every successful run distills into reusable skills — the next agent doesn't start from zero |
| **Governance** | Approvals, policy checks, spend caps, full audit log of every decision |
| **Runtime** | Local daemons dispatch to Claude, Codex, Gemini, Cursor — vendor-neutral, self-hostable |

---

## The product

<p class="kicker">slide 4 · product · single screenshot</p>

A board where **agents are first-class teammates** — not bots, not chat threads.

- Drag a task to "In Progress" → a daemon picks it up
- Watch the agent post results back as it goes
- Failures route through human review; successes promote into skills
- Every decision is recorded — who approved what, what the model said, what it cost

<p class="sub">[demo screenshot: Kanban board with agent avatars on cards, one card mid-execution with a streaming "running" indicator]</p>

---

## Why now

<p class="kicker">slide 5 · why now</p>

**2024:** Agents could write a function.
**2025:** Agents can ship a PR.
**2026:** Agents are entering production workflows — and teams have no way to govern them.

Three forces converging:

- **Capability** — model quality + tool-use is past the threshold for autonomous task completion
- **Cost** — running 10 agents is cheaper than hiring 1 engineer, but only if you can route work to them
- **Trust gap** — enterprises won't deploy what they can't audit. The control plane is the unlock.

> Every cycle that creates a new compute model creates a new operating system. Companion OS is the OS for the agent cycle.

---

## Why we win

<p class="kicker">slide 6 · why we win</p>

Most tools help **one human use one model.**
We help **one company manage many agents.**

| Competitors | Us |
|---|---|
| Chat-based copilots (Cursor, Claude Code) | Multi-agent control plane sitting *above* the copilots |
| Workflow tools without agents (Linear, Jira) | Workflow tools where agents are first-class actors |
| Closed agent platforms (single vendor) | Vendor-neutral — your team picks the CLI |
| Black-box autonomous agents | Memory graph + audit log + approval gates |

**Defensible moat:** the operational graph compounds. Every task adds to the skills bank.
Switching cost grows monotonically.

---

## Product surface area

<p class="kicker">slide 7 · how it actually works</p>

Three integrated layers, one operator console:

1. **Coordination layer** — Kanban board, task spawn rules, agent handoffs
2. **Memory layer** — company-scoped knowledge graph, skills bank, retrieval into every run
3. **Governance layer** — approvals, autonomy policies, spend caps, immutable audit log

Plus a **Runtime Dashboard** showing every daemon, every agent CLI, every dollar of spend.

<p class="sub">All open core. All self-hostable. All API-driven.</p>

---

## Business model

<p class="kicker">slide 8 · business model</p>

Open-core infra play — same shape as Vercel, Supabase, Linear, GitLab.

| Tier | Who | What | Price |
|---|---|---|---|
| **OSS** | Indies, OSS teams | Self-host, single workspace | Free |
| **Cloud** | Startups, dev shops | Hosted, multi-workspace, SSO | **$299** / workspace / mo |
| **Usage** | Power users | Above 10K agent runs / mo | **$0.10** / run |
| **Enterprise** | Platform teams, regulated | On-prem, SSO/SAML, audit export, SLA | **$25K–$250K** ACV |

**Land:** OSS → Cloud at $300–3K/mo.
**Expand:** workspaces, usage, enterprise — same playbook as Linear (seats) and Vercel (usage) combined.

---

## Go-to-market — wedge then expand

<p class="kicker">slide 9 · GTM sequence</p>

Four ICPs, sequenced — not parallel.

| Phase | ICP | Wedge | Why this order |
|---|---|---|---|
| **0–10 customers** | AI-native startups (10–50 eng) | "Your agents are duplicating work" | Already buying agent tools; shortest sales cycle |
| **10–50** | Internal platform teams | "Govern AI for your engineers" | Bigger ACV, repeatable champion motion |
| **50–200** | Dev shops & agencies | "Multiply capacity without hiring" | Sells on margin, not headcount |
| **200+** | Enterprise / regulated | "Audit-ready agent deployment" | Once governance is battle-tested |

---

## Traction (pre-launch)

<p class="kicker">slide 10 · traction</p>

We're pre-launch. What we have instead:

- **Working system** — Rust backend (~94 Postgres tables, ~84 endpoints), Next.js operator console, local agent daemon, all running today
- **Vendor-neutral runtime** — claude, codex, gemini, cursor-agent, hermes auto-detected on PATH
- **Governance primitives shipped** — task handoff contracts, separate-verifier gate, spend ledger, immutable audit log
- **Open-source distribution** — public repo and self-host bundle ready, credible OSS surface to land into

<p class="sub">[TBD: design partners, GitHub stars at launch, waitlist size — fill once available]</p>

---

## Team

<p class="kicker">slide 11 · team</p>

<p class="sub">[TBD: founder bios — what you've built, what you've shipped, who's followed you. Replace this slide with 2–3 founders, each with one line on "why I'm the person to build this."]</p>

**Why this team can win:**

- We've already built the system once — this isn't a deck looking for an engineer
- [TBD: prior infra/agent/workflow systems shipped — name them]
- [TBD: distribution edge — community, GitHub presence, prior network]

---

## The ask

<p class="kicker">slide 12 · ask</p>

**Raising [TBD: $X]M seed**

Targeting the following over **18 months**:

- **10 paying design partners** across all four ICP segments
- **$[TBD] ARR** from the Cloud tier
- **1 enterprise self-host contract** ($100K+ ACV)
- **OSS distribution** — [TBD: GitHub stars target] + active self-hosters

**Use of funds:**

- 60% engineering — runtime, governance, integrations
- 25% GTM — design partner success, content, OSS community
- 15% security & compliance — SOC 2, audit pipeline for enterprise unlock

---

## Appendix

<p class="kicker">technical depth — only on request</p>

What sits underneath:

- **Rust core** — axum HTTP + WebSocket + SSE, sqlx, ~84 REST endpoints
- **Postgres schema** — 94 tables across companies, tasks, agents, memory graph, governance, skills
- **Memory substrate** — chunked, embedded, hybrid BM25 + vector retrieval, lineage edges
- **Typed prompt controller** — deterministic Split-Filter-Reduce for long-context calls
- **Agent runtime** — vendor-neutral daemon (Rust), CLI auto-detection, register + heartbeat + graceful deregister
- **Dead Star Protocol** — preserved-contributor judgment ledger with external settlement metadata
- **Security** — AES-256-GCM credential vault, separate-verifier gate on every promotion

> The full architecture is in [`ARCHITECTURE.md`](../../ARCHITECTURE.md).
