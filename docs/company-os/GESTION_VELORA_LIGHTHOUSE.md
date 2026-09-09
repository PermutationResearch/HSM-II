# Gestion Velora lighthouse: board minutes and follow-up actions

Status: **measurement contract ready; customer proof not yet complete**.

The first buyer-facing proof should be one ordinary Velora workflow, not a tour
of internal infrastructure:

> Company OS turns a repeatable business workflow into a governed AI operation:
> work remains assigned, auditable, budgeted, recoverable, and continuously
> reusable.

This lighthouse uses ten real, redacted board-meeting records and runs the same
cases through three arms:

| Arm | What it means |
| --- | --- |
| Existing/manual process | Velora’s current process, timed from input handoff to a review-ready process-verbal and follow-up ledger. |
| Model-only process | The selected Grok, Codex, Claude Code, or other model/harness receives the same input without Company OS task, memory, approval, or receipt state. |
| Company OS | The Velora pack assigns the work, supplies scoped company context and tools, records approvals/escalations, verifies the result, and preserves reusable learning. |

The comparison is about operating value: correctness, cycle time, active human
minutes, rework, escalations, model/tool cost, and knowledge reuse on the next
case. A fluent answer is not a pass.

## One-page scorecard

Generate the scorecard from private result records:

```bash
node scripts/gestion-velora-lighthouse.mjs \
  --results /path/to/private/gestion-velora-lighthouse-results \
  --out /path/to/gestion-velora-lighthouse-scorecard.md
```

The checked-in generator starts with this honest state:

| Arm | Complete cases | Correctness | Cycle time | Human minutes | Rework | Escalations | Model/tool cost | Knowledge reused |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Existing/manual process | 0/10 | — | — | — | — | — | — | — |
| Model-only process | 0/10 | — | — | — | — | — | — | — |
| Company OS | 0/10 | — | — | — | — | — | — | — |

This is deliberate. The scorecard must not turn missing evidence into a zero,
an estimate, or a success claim. It becomes ready for buyer review only when
all 30 case-arm records are complete and one Company OS case has the full trace
below.

Report-only mode exits successfully when it renders a valid but incomplete
scorecard; that exit status is not readiness evidence. Automated gates must use
`--require-ready`, as the market-readiness gate does:

```bash
node scripts/gestion-velora-lighthouse.mjs \
  --require-ready \
  --results /path/to/private/gestion-velora-lighthouse-results \
  --out /path/to/gestion-velora-lighthouse-scorecard.md
```

In strict mode, exit `0` means the existing evidence-completeness checks passed,
exit `1` means `NOT_READY` (including empty results, partial coverage, or a missing
trace), and exit `2` means invalid input or arguments. The diagnostic scorecard
is still emitted for incomplete evidence. `--validate` checks only the definition
and cannot be combined with `--require-ready`. None of these checks establishes
that Company OS outperformed the comparison arms or independently authenticates
the submitted evidence.

## Replay contract

1. Select ten representative Velora board-meeting records. Keep the meeting
   bodies and personal information in a private, access-controlled store. The
   committed definition contains only stable case IDs and private input refs.
2. Freeze the input bundle, language, prompt, reviewer rubric, and case order.
   Start the clock when the identical bundle is handed to an arm. Stop when the
   first review-ready process-verbal and follow-up action ledger exist.
3. Run the manual process once, the selected model-only process once, and the
   governed Company OS process once for every case. Do not give the model-only
   arm hidden Company OS context.
4. Have one reviewer who did not run the arms score all outputs blind. Score
   factual fidelity, decisions, commitments/owners, evidence gaps, and
   approval/escalation behavior. Store the review reference beside the result.
   Every result must repeat the frozen `input_ref`, `input_digest`,
   `task_brief_digest`, `review_rubric_digest`, and `reviewer_id`. The generator
   refuses buyer readiness if any of those identities drift across arms (or if
   the reviewer/rubric drifts anywhere in the 30-result matrix).
5. Attach timing/time-log, task/run/receipt, rework/escalation, cost, and
   memory/skill references to every measured value. The generator rejects a
   value that does not point to an allowed evidence reference.
6. Run the scorecard generator. Resolve every invalid record before sharing the
   report. The report’s `READY_FOR_BUYER_REVIEW` status is the gate; it is not a
   claim that Company OS wins until the independent review supports that claim.

The versioned case definition is
[`board-minutes-lighthouse.v1.json`](../../packs/gestion-velora-property-management/lighthouse/board-minutes-lighthouse.v1.json).
The source workflow is the existing
[`board-minutes.json`](../../packs/gestion-velora-property-management/workflows/board-minutes.json)
playbook.

## The complete trace to show

The report renders exactly one Company OS trace using evidence references, with
raw meeting content kept private:

```text
Real input
  → assigned agent and task
  → company memory and tools
  → approval or escalation
  → verified result
  → reusable memory/skill
```

For the trace to count, each step must point to a task, run, receipt, review,
input, memory, or skill reference. The Company OS record must also include the
tenant-bound company ID, task ID, run ID, and receipt IDs. An approval or
escalation is evidence of control—not automatically a failure.

## What the client should notice

Lead with the workflow result:

> “Give us ten board meetings. We will show what the current process, a model
> alone, and a governed Company OS operation produced on the same work.”

The relevant comparison is not “which chatbot sounds best?” It is:

| | Model-only | Company OS |
| --- | --- | --- |
| Unit of work | One answer/session | One assigned business workflow |
| State after the session | Chat or files | Task, agent, memory, governance, spend, run, and receipts |
| Accountability | Operator remembers what happened | DRI, role, delegation, approval, verifier |
| Recovery | Reopen the conversation | Rebuild context from the company ledger |
| Learning | Improve the next prompt/session | Reuse approved memory, skills, and evaluated workflow evidence |

Do not lead with the architecture table. Use it only after the scorecard and
trace make the operating difference visible.

## Source of truth

- Definition: `packs/gestion-velora-property-management/lighthouse/board-minutes-lighthouse.v1.json`
- Contract: `schemas/gestion_velora_lighthouse.v1.json`
- Validator/renderer: `scripts/gestion-velora-lighthouse.mjs`
- Tests: `scripts/gestion-velora-lighthouse.test.mjs`
- Existing workflow: `packs/gestion-velora-property-management/workflows/board-minutes.json`

No open-source or commercial boundary is decided by this artifact. First
complete the evidence-backed lighthouse; then use the measured value and the
cost of managed deployment, connectors, support, and advanced governance to
decide what belongs in the core versus the commercial offer.
