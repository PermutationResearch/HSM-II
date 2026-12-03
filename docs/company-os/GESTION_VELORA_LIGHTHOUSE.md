# Gestion Velora lighthouse: board minutes and follow-up actions

Status: **measurement contract ready; customer proof not yet complete**.

The next cycle's scope and value decision are defined in
[the workflow value milestone](WORKFLOW_VALUE_MILESTONE.md). The historical
`model_only` result ID now means agent + Markdown + ordinary task tracker
(definition version 1.2.0). Preserve that ID for format compatibility. Earlier
results without this baseline do not prove the new comparison; collect a fresh
matrix in its own evidence directory. Version 1.2 makes the actual execution
path, four independent outcome states, blinded dimension-level review, and the
full operator-effort breakdown mandatory.

The first buyer-facing proof should be one ordinary Velora workflow, not a tour
of internal infrastructure:

> Company OS turns a repeatable business workflow into a governed AI operation:
> work remains assigned, auditable, budgeted, recoverable, and continuously
> reusable.

This lighthouse uses ten real, redacted board-meeting records and runs the same
cases through three arms:

| Arm                             | What it means                                                                                                                                                                                                                         |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Existing/manual process         | Velora’s current process, timed from input handoff to a review-ready process-verbal and follow-up ledger.                                                                                                                             |
| Agent + Markdown + task tracker | A capable agent receives the same handbook, permitted business knowledge, model/settings, budgets, and functional tools; it may use Git, files, normal task tracking, and its harness recovery features. Setup and supervision count. |
| Company OS                      | The Velora pack assigns the work, supplies scoped company context and tools, records approvals/escalations, verifies the result, and preserves reusable learning.                                                                     |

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

| Arm                             | Complete cases | Correctness | Cycle time | Human minutes | Rework | Escalations | Model/tool cost | Knowledge reused |
| ------------------------------- | -------------: | ----------: | ---------: | ------------: | -----: | ----------: | --------------: | ---------------: |
| Existing/manual process         |           0/10 |           — |          — |             — |      — |           — |               — |                — |
| Agent + Markdown + task tracker |           0/10 |           — |          — |             — |      — |           — |               — |                — |
| Company OS                      |           0/10 |           — |          — |             — |      — |           — |               — |                — |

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
3. Run the manual process once, the agent + Markdown process once, and the
   governed Company OS process once for every case. Both agent arms receive
   identical permitted business knowledge and the same
   [handbook](../../packs/gestion-velora-property-management/BOARD_MINUTES_HANDBOOK.md).
   Match model/settings, budgets, tools, and retry policy; record operational
   differences and document digests as specified in the milestone. Count failed
   attempts and human rescues. Company OS must not receive privileged extra
   business context that makes the comparison unfair.
   Record the exact path as `manual`, `model_only_cli`,
   `company_os_attended_external_runner`, or `company_os_native_codex`—never
   the ambiguous label `company_os`.
4. Have one reviewer who did not run the arms score all outputs blind. Score
   factual fidelity, decisions, commitments/owners, evidence gaps, and
   approval/escalation behavior using every weighted dimension in the frozen
   rubric. Store the blinded flag, dimension scores, critical failures,
   weighted correctness total, and review reference beside the result.
   Every result must repeat the frozen `input_ref`, `input_digest`,
   `task_brief_digest`, `review_rubric_digest`, and `reviewer_id`. The generator
   refuses buyer readiness if any of those identities drift across arms (or if
   the reviewer/rubric drifts anywhere in the 30-result matrix).
5. Attach timing/time-log, task/run/receipt, rework/escalation, cost, and
   memory/skill references to every measured value. The generator rejects a
   value that does not point to an allowed evidence reference. Human minutes
   must equal setup + supervision + correction + recovery + review time.
   Record execution, deliverable, review, and distribution status separately;
   a successful process exit is not an accepted or distributed deliverable.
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

## Four-pillar validation

Use a controlled copy of one board-minutes case to exercise the
[four pillars](COMPANY_OS_VALUE_PROPOSITION.md#four-pillars-of-governed-delegation).
Keep these exercises in the private experiment record alongside the
[milestone's operational guarantees](WORKFLOW_VALUE_MILESTONE.md#five-operational-guarantees-to-exercise),
outside the 30 timed case-arm records. For each exercise, record pass, fail, or
not run, the deployment and policy revisions, and the evidence references.

| Pillar         | Exercise and evidence                                                                                                                                                                                                                                                                                                                                                                                                     |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Company OS** | Propose distribution of a specific reviewed document version to a disposable sink. Confirm the designated approver sees the version and destination, and that changing either requires a new approval. After the approved delivery, compare the sink acknowledgement with the outcome and evidence references in the [runtime receipt](APPROVALS_AND_RECEIPTS.md). Retain the proposal, decision, and outcome references. |
| **Hearth**     | If the run uses Hearth, record the worker's assigned microVM and the storage checkpoint. In the controlled environment, confirm the worker's assigned storage scope, interrupt work, restore the checkpoint, and verify the expected local state. Reconcile any already submitted distribution against the sink before retrying.                                                                                          |
| **Sentinel**   | If the run is routed through Sentinel, use synthetic sensitive fields and test destinations. Record the effective client policy, a minimized request accepted by the permitted upstream, and a prohibited destination denied before transmission. Confirm from the worker's network configuration and observed traffic that the pilot path uses the gateway.                                                              |
| **agent-me**   | Capture one human correction, such as a proposed resolution misread as a vote. Review the selected trace, remove private meeting content and identifiers, and verify what the export contains. Turn the correction into a provenance-linked evaluation. Compare any proposed harness change against the baseline on separate held-out cases and record the human decision before activation.                              |

Use the same case and run references to connect evidence across systems. Each
producer keeps its own evidence reference. Show the exact controls observed on
that deployment, and report unexercised integrations as not run.

## What the client should notice

Lead with the workflow result:

> “Give us ten board meetings. We will show what the current process, an agent
> with a handbook and task tracker, and Company OS produced on the same work.”

The relevant comparison is not “which chatbot sounds best?” It is:

|                   | Agent + Markdown + task tracker                                | Company OS                                                                 |
| ----------------- | -------------------------------------------------------------- | -------------------------------------------------------------------------- |
| Unit of work      | The same business workflow                                     | The same business workflow                                                 |
| Durable knowledge | Markdown, Git, and permitted source records                    | The same handbook and permitted knowledge, with ledger references          |
| Coordination      | Ordinary tracker and harness features; measure operator effort | Task claims, approvals, and receipts; measure operator effort              |
| Recovery          | Existing harness recovery plus saved files/tracker             | Runtime recovery plus persisted operational state                          |
| Reuse             | Approved notes and procedures available to later cases         | Equivalently available approved knowledge supplied through company context |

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
