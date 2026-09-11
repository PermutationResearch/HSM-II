# Velora board-minutes handbook

Prepare a draft process-verbal and follow-up action ledger from the supplied
meeting record. This procedure can be read directly by an agent in any harness.
It contains no private company facts and grants no authority to send documents.

## Inputs

Use only the company/property context granted for this task: meeting record,
attendees, agenda, decisions, commitments, supporting evidence, and the active
document profile and locale. Identify missing inputs explicitly. Do not infer
legal identity, tax treatment, payment instructions, or missing commercial terms.

For the comparison, use the same input bundle, handbook, document profile,
task brief, and permitted sources in both agent arms. Ordinary task tracking and
versioned files are available to the agent baseline.

## Procedure

1. Confirm the supplied company/property identity, meeting date, requested
   locale, and active document profile. Escalate missing or contradictory
   information to the company administrator.
2. Separate verified facts, decisions, commitments, exceptions, and unresolved
   questions. Preserve the distinction between a proposal and an approved
   decision. Preserve amounts and dates exactly as supported by the source.
3. Cite the source for each substantive decision and commitment. In the action
   ledger, record the action, owner and due date when stated, source reference,
   and any missing information. Mark absent owners/dates as unknown.
4. Prepare the draft process-verbal using the active profile and locale.
   Preserve draft, evidence, privacy, and approval indicators. For bilingual
   output, retain the meaning and uncertainty of the original record.
5. Include an unresolved-items section for unclear owners, missing agenda or
   evidence, ambiguous decisions, unverified claims, and legal interpretation
   requiring human review. Never invent legal threats, fines, or promises.
6. Hand off the draft and ledger for independent review. Record requested
   corrections and the resulting version. Draft completion does not imply
   approval for distribution.

## Review and distribution

Human review is required before external distribution. Distribution requires
explicit approval for the document version and intended recipients. Preserve
recipient, source, and approval evidence. In Company OS, the existing host
effect/approval gateway enforces authorization; the handbook or a model's
assertion cannot grant it. In the comparison baseline, the operator uses the
chosen task tracker and existing approval process; measure the work involved.

The lighthouse produces drafts. Distribution/retry exercises use a disposable
sink and controlled copies. After an interrupted external action, record an
unknown outcome as unresolved and seek confirmation before retrying.

## Handoff and provenance

Include the draft path/version, action ledger, unresolved questions, source
references, review status, and next responsible person. Keep the input, task
brief, active profile, and handbook digests with the run evidence, including an
immutable copy of the exact documents read. Approved reusable knowledge may be
saved in Markdown for subsequent tasks; record its source and reviewer.

This handbook summarizes [the board-minutes workflow](workflows/board-minutes.json),
[document governance](policies/document-governance.json),
[communication approval](policies/communication-approval.json), and
[consequential-action rules](approval-rules/consequential-actions.json).
Those JSON files remain the existing runtime declarations. Review and freeze
them together with this handbook before the experiment.

For a reproducible copy, use the repository's offline
`scripts/gestion-velora-knowledge.mjs` freeze/render helper as described in
[the Markdown knowledge boundary](../../docs/company-os/MARKDOWN_KNOWLEDGE_BOUNDARY.md).
It preserves this handbook and the four declarations above, not private meeting
inputs or the active profile. Preparation does not prove that a run consumed
the context and does not authorize execution or distribution.
