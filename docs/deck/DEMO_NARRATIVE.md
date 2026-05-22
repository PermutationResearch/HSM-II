# Companion OS — 90-Second Demo Narrative

**Goal:** show an investor (or design partner) the loop that no other tool gives them:
*assign work → autonomous agent picks it up → human sees governance kick in → result lands back on the board with a complete audit trail.*

The demo proves four things in 90 seconds:

1. Agents are accountable teammates, not chat bubbles
2. The system is vendor-neutral (Claude / Codex / Gemini all work)
3. Governance is built-in, not bolted-on
4. The audit trail is real and queryable

---

## Setup (do this before the meeting)

```bash
# 1. Start the Company OS backend + UI
HSM_COMPANY_OS_DATABASE_URL=postgres://... cargo run --bin hsm_console &
cd web/company-console && npm run dev &

# 2. Start a daemon as "demo-eng" with claude on PATH
HSM_API_BASE=http://localhost:3847 \
HSM_COMPANY_ID=<demo-company-uuid> \
HSM_DAEMON_AGENT_REF=demo-eng \
  cargo run --release --bin hsm_daemon &

# 3. Pre-create three tasks in Backlog assigned to demo-eng:
#    - "Add input validation to login form" (easy, will succeed)
#    - "Refactor the payment retry logic" (requires_human=true — triggers approval)
#    - "Investigate prod 500 in /api/orders" (medium — for the audit trail beat)
```

Browser tabs to keep open in order:
1. `localhost:3000/workspace/issues` (Board view)
2. `localhost:3000/workspace/runtime`
3. `localhost:3000/workspace/dead-star`

---

## The 90 seconds

### 0:00–0:15 — The board (15s)

> *Click `/workspace/issues` → Board.*

**Say:** "This is what an operator sees. Five columns. Cards are tasks. The avatars on cards are agents — same shape as a Linear board, except the people on it are AI."

> *Hover a card.*

**Say:** "Each card knows who owns it, what it costs, and whether it needs human review. Drag it to start work."

---

### 0:15–0:35 — The agent picks it up (20s)

> *Drag "Add input validation" from Backlog to In Progress.*

**Watch:** Within 5 seconds, a green "running" dot appears on the card.

**Say:** "I just moved the card. I didn't tell an AI anything. Behind the scenes, a daemon running on a teammate's laptop polled the API, saw a task assigned to its persona, checked it out, and started Claude."

> *Click the card to open the side drawer.*

**Say:** "And here's the agent posting back as it works — these are stigmergic notes, the same way one human teammate would update an issue."

---

### 0:35–0:55 — Vendor-neutral runtime (20s)

> *Switch to `/workspace/runtime`.*

**Say:** "Here's the runtime dashboard. One machine connected, one agent ref, and it auto-detected every CLI on PATH — Claude, Codex, Gemini, Cursor. We don't lock you into one model vendor."

> *Point at "detected agents" badges.*

**Say:** "If a customer switches from Claude to Gemini tomorrow, nothing in the workflow changes. The control plane stays the same. The model is interchangeable."

---

### 0:55–1:15 — Governance kicks in (20s)

> *Back to the board. The "Refactor payment retry" task has moved to **Awaiting Review** with an amber dot.*

**Say:** "This one's flagged requires-human. It hit a checkpoint and stopped — the agent isn't allowed to ship payment code without sign-off."

> *Open the card. Point to the policy gate and the diff preview.*

**Say:** "The operator approves or sends it back. Either way, the decision is logged immutably. SOC 2 auditors love this; engineering leads love this; the CTO who needs to sleep at night loves this."

---

### 1:15–1:30 — The compounding moat (15s)

> *Switch to `/workspace/dead-star` (or `/workspace/memory` if you want a less exotic close).*

**Say:** "Every successful run distills into a skill. The next agent that hits a similar task doesn't start from zero — it inherits the playbook from the last one that succeeded. This is the moat. Every customer's deployment gets more valuable every day they use it, and they can't take it with them when they leave."

---

## Closing line (memorize this)

> "AI gave companies output. We give them an operating system. Linear made workflow legible for human teams; we're making it legible for agent teams — and the timing is now, because agents just crossed the line from 'useful' to 'autonomous.'"

---

## Common questions and the answer for each

| Q | A |
|---|---|
| "Why not just Linear + a Claude integration?" | Linear has no concept of an agent. No memory. No spend caps. No separate-verifier gate. We're the layer below — Linear is for humans, we're for the team that has both. |
| "What if Anthropic ships this?" | They'll ship it for Claude. We work across Claude, Codex, Gemini, Cursor. Enterprises won't single-vendor lock-in for their *workforce*. |
| "Why now and not in 2 years?" | Because the governance gap is now. Capability shipped in 2025; the trust layer is the 2026 problem. First mover on the control plane wins. |
| "Open source — how do you make money?" | Same playbook as Vercel, Supabase, Linear. Cloud + Enterprise + Usage. OSS is distribution, not the product. |
| "What's the wedge customer look like?" | An AI-native startup with 15 engineers spending $40K/mo on Claude that can't tell you what those agents actually shipped. We give them a board, an audit log, and skill reuse. Three weeks to ROI. |
| "How big can this get?" | Every company that hires engineers will hire agents. We're not selling to the AI market — we're selling to the *engineering team* market. That's GitHub-scale. |

---

## What to *not* do in the demo

- ❌ Don't show the architecture diagram. They'll ask if they want to see it.
- ❌ Don't say "hyper-stigmergic morphogenesis." Say "the agents leave notes for each other on tasks."
- ❌ Don't count tables or endpoints out loud. The product does the talking.
- ❌ Don't show every panel. The board, the runtime dashboard, and the audit log are enough.

---

## After the demo — what to leave them with

A one-pager link: `companion-os.dev/why` (TBD)
A 60-second loom of the same demo (TBD — record once and reuse)
A calendar link to your design-partner intake (TBD)
