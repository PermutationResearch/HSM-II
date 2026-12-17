# AgentChat Sales Proof Pack

This pack keeps the pitch tied to working Company OS surfaces. Use it for founder calls, investor updates, short demos, and first customer conversations.

## One-Line Positioning

AgentChat is where people delegate work. Company OS shows who authorized an action, what the agent did, and what evidence supports the result.

## The proof wedge

The buyer should see one measurable workflow before seeing the control-plane
architecture. The first lighthouse is Gestion Velora board minutes and
follow-up actions: ten identical redacted cases run through the existing
process, a model-only process, and Company OS. The scorecard records
correctness, cycle time, human minutes, rework, escalations, model/tool cost,
and knowledge reuse, with every number linked to a task, run, receipt, timing
log, cost record, or independent review.

The scorecard is not complete until the records exist. Do not turn the
architecture or the current personal Velora experience into a savings claim.
Use [`GESTION_VELORA_LIGHTHOUSE.md`](GESTION_VELORA_LIGHTHOUSE.md) as the
replay brief and show one complete evidence-linked Company OS trace alongside
the numbers.

For that trace, start with the exact proposed distribution, the authorized
reviewer's decision, and the receipt that can be checked against the outcome.
For a technical walkthrough, use the Hearth isolation and restore exercise,
Sentinel's allowed and blocked traffic, and the agent-me evaluation from a
reviewed correction. Show evidence for completed exercises and report pending
checks explicitly, using the scope and status from the
[four-pillar validation](GESTION_VELORA_LIGHTHOUSE.md#four-pillar-validation).
Use the [canonical positioning](COMPANY_OS_VALUE_PROPOSITION.md) for the
capability boundaries, including receipt coverage and the status of fine-tuning.

## Five-Minute Demo Script

### 0:00-0:30 - The Problem

Most AI tools stop at the answer. Companies need work to continue after the conversation: tasks, ownership, approval, evidence, and memory.

Say:

> ChatGPT helps a person think. AgentChat helps a company operate.

### 0:30-1:20 - The Front Door

Open `/workspace/start`.

Show the four default surfaces:

- Chat: operator intent enters AgentChat.
- Task ledger: work becomes Beads.
- Approvals: risky actions wait for review.
- Proof receipts: completed work has evidence.

Say:

> The first screen is intentionally simple. Chat is the front door. Company OS is the operating layer underneath.

### 1:20-2:15 - Run The Proof

Click `Run first proof` or use the proof demo in `/workspace/start`.

Narrate:

- AgentChat captures intent.
- Company OS creates or updates a task.
- The worker stream runs with bounded context.
- The output is treated as incomplete until it has evidence.

### 2:15-3:00 - Show The Ledger

Open `/workspace/beads`.

Show:

- Ready work.
- Graph view.
- Bead actions.
- Comments/dependencies.

Say:

> This is the difference from a chatbot. The conversation becomes operational state.

### 3:00-3:45 - Show Control

Open `/workspace/approvals`.

Say:

> Agents should not be trusted blindly. Company OS separates normal automation from risky decisions that require review.

### 3:45-4:30 - Show Receipts

Open `/workspace/runs`.

Show:

- Context used.
- Tool calls.
- Policy or reputation decisions.
- Evidence and final outcome.

Say:

> The value is not just doing work. It is doing work the company can inspect later.

### 4:30-5:00 - Close

Say:

> AgentChat is the AI control room. Company OS is the memory, task, policy, data, security, and learning layer that makes AI useful inside a business.

Ask:

> Which workflow in your company currently falls through the cracks after someone says, "I'll follow up"?

## 10-Slide VC Deck Outline

1. Title: AgentChat, the AI control room for company work.
2. Problem: AI answers do not become accountable work.
3. Category: Company OS turns conversations into operations.
4. Product: Chat, task ledger, approvals, receipts.
5. Demo: one spoken request becomes verified work.
6. Product architecture — Company OS approvals and receipts, Hearth execution, Sentinel data controls, and agent-me learning from reviewed corrections.
7. Technical proof — show the observed controls and outcomes from the Velora case, including which exercises are still pending.
8. Buyer: teams that need delegation without losing control.
9. First buyer workflow — board minutes, follow-up actions, and controlled distribution for property managers.
10. Ask: capital/customer pilots to turn repeat workflows into proof-backed agent operations.

## Homepage Proof Strip

The public landing page should always contain a compact proof ledger:

- AgentChat: intent becomes work.
- Beads ledger: work stays visible.
- Approvals: risk waits for review.
- Receipts: results carry evidence.

Current implementation: `web_interface/index.html` section `#sales-proof`.

## Claim-To-Proof Map

| Public claim                   | Code/module surface                                                                                                       | Test/evidence gate                                                                            | Demo screen                                                                                                     |
| ------------------------------ | ------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| Intent becomes work            | `web/company-console/app/api/agent-chat-reply/stream/route.ts`, `web/company-console/app/lib/agent-chat-stream-server.ts` | `scripts/agent-chat-endpoint-check.sh`, `web/company-console/scripts/agent-chat-e2e.test.mjs` | `/workspace/start`                                                                                              |
| Work becomes a task ledger     | `src/harness/beads_ledger.rs`, `src/harness/beads_viewer.rs`, `web/company-console/app/workspace/beads/page.tsx`          | `web/company-console/scripts/product-surface-contract.test.mjs`                               | `/workspace/beads`                                                                                              |
| Risky actions pause            | `web/company-console/app/workspace/approvals/page.tsx`, task human-gate APIs                                              | `company-os-e2e-smoke.sh`, inbox route checks                                                 | `/workspace/approvals`                                                                                          |
| Results carry evidence         | `web/company-console/app/components/console/VerifiedRunTimeline.tsx`, `web/company-console/app/lib/verified-task-run.ts`  | `web/company-console/scripts/verified-task-run-contract.test.mjs`                             | `/workspace/runs`                                                                                               |
| Voice can become reviewed work | `web/company-console/app/components/workspace/VoiceToVerifiedTaskPanel.tsx`, `config/FREEFLOW_COMPANY_OS.md`              | `web/company-console/scripts/voice-to-verified-task-contract.test.mjs`                        | `/workspace/voice`                                                                                              |
| Agent evidence supports review | `src/company_os/reputation_v1.rs`, `web/company-console/app/api/sentinel/reputation/[[...path]]`                          | typed reputation contract tests; live acceptance still required                               | Agent cards, Beads triage, Sentinel panels; observation by default, existing human approval policy when enabled |
| Market readiness is measurable | `scripts/company-os-market-readiness.sh`, `scripts/company-os-browser-smoke.mjs`                                          | `runs/market-readiness/*/report.md`                                                           | report artifact                                                                                                 |

## Business Panel Synthesis

- Christensen: the job is not "answer my prompt"; it is "make sure important company work does not get dropped."
- Godin: the repeatable story is "your company learns every time work gets done."
- Taleb: the differentiator is controlled delegation, not reckless autonomy.
- Meadows: the system leverage point is converting chat into persistent operating state.
- Doumont: for nontechnical buyers, lead with the visible path: chat -> task -> approval -> receipt.

## Quality Check

```yaml
evidence: strong
tradeoffs: explicit
actionability: high
missing_data:
  - customer proof metrics
  - pricing validation
  - deployment/security review for production buyers
```
