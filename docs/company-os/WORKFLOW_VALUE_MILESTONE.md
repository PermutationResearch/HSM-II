# Milestone: one workflow demonstrably better than agent + Markdown

Status: comparison preparation; customer measurements pending.

This is the next Company OS development-cycle priority: determine whether the
Velora board-minutes workflow delivers more accepted work with less human
supervision at an acceptable total cost. Keep Postgres and existing execution
safeguards. The result guides the next architecture investment; completion of
this milestone does not replace the existing release requirements.

## Scope for this cycle

Use the existing [Velora lighthouse](GESTION_VELORA_LIGHTHOUSE.md), its ten
case IDs, three arms, result schema, and scorecard generator. The primary
comparison is Company OS versus a capable agent with Markdown and an ordinary
task tracker. The manual arm supplies the customer's current operating baseline.

Concentrate runtime work on exclusive claims, action-bound approvals, duplicate
prevention, durable outcomes, and interruption recovery. Reliability fixes and
required maintenance remain in scope. New memory graphs, automatic skill/policy
promotion, organization modeling, and additional harness integrations require a
failure or cost measured in this workflow before joining this milestone.

For a proposed expansion, record the affected case, observed failure or cost,
the simpler approach attempted, the expected benefit, and how it will be
measured. Put this evidence in the existing work item. This is a planning rule;
it does not disable existing capabilities or mechanically gate repository writes.

## Freeze the comparison before measuring

1. The Velora operator selects ten representative redacted meeting records and
   supplies the active document profile and permitted company context. Private
   input references in the checked-in definition are placeholders, not supplied
   customer records.
2. Give both agent arms the same [portable handbook](../../packs/gestion-velora-property-management/BOARD_MINUTES_HANDBOOK.md),
   source bundle, profile, task brief, and functional tool access. The baseline
   may use files, Git, normal task tracking, and ordinary harness recovery.
   Count its setup and supervision. Company OS may automate coordination, but
   must not receive additional business knowledge unavailable to the baseline.
3. Pin the same provider/model revision, model settings, per-case token/spend
   ceilings, time limit, and retry policy. Record harness/runtime versions and
   any unavoidable differences. Use equally available prior approved knowledge
   at each case boundary; measure the effort to preserve and retrieve it. Freeze
   case order and counterbalance which arm runs first across cases.
4. Use a separate practice case to prepare both arms. Freeze the comparison
   protocol before the ten measured cases. Keep failures, retries, and human
   rescues in the results. If the protocol changes, record a new experiment;
   do not pool incomparable runs or select only successful repeats.
5. An independent reviewer applies the same frozen acceptance rubric to
   anonymized outputs from all arms. Record acceptance separately from factual
   correctness. An accepted deliverable needs usable minutes, a follow-up
   ledger, source support, and explicit unresolved items; critical invented
   decisions, owners, approvals, or disclosure failures prevent acceptance.

Keep a short private experiment record containing the protocol version/digest,
operator and reviewer, model/settings, tool permissions, budgets, limits,
case order, acceptance rubric, hourly labor rate/currency, and the numeric
decision thresholds below. Do not put customer records or credentials in Git.

## Measures and decision

The current scorecard records correctness, time to first review-ready draft,
active human minutes, rework, escalations, model/tool cost, and knowledge reuse.
Keep those definitions. Add the following to the private experiment record,
linked by case and arm, without inventing unsupported JSON result fields:

| Measure | Definition |
| --- | --- |
| Accepted cases | Independent acceptance verdict by the fixed deadline, with review reference; incomplete/failed cases stay in the denominator. |
| Human supervision | Active minutes for setup, prompting, review, corrections, approvals, and recovery, including failed attempts. Report shared setup separately. |
| Recovery | Whether interrupted work recovered, elapsed recovery time, active recovery minutes, and unresolved effects. Recovery minutes are a subset of human minutes. |
| End-to-end latency | Input handoff through accepted result or the fixed deadline; distinguish this from the scorecard's first-draft cycle time. |
| Total operating cost | Model/tool charges + infrastructure + human time at the frozen labor rate, including retries and failures. Show onboarding and engineering/support effort separately. |

Before running, the operator and reviewer record numeric thresholds for minimum
accepted cases, required human-time reduction, maximum total cost per accepted
case, and maximum end-to-end latency. These are business choices; do not infer
them from model scores or choose them after seeing results. Missing thresholds
make the decision inconclusive.

Report all paired case results and aggregate totals, not just favorable
averages. Cost per accepted case divides the entire arm's operating cost by its
accepted case count; zero accepted cases makes that ratio undefined. Likewise,
a zero baseline human-time total cannot support a percentage reduction claim.

Call the milestone successful only when Company OS meets the frozen thresholds,
has at least as many accepted cases as the agent baseline, reduces total human
supervision by the agreed amount, and passes the applicable safety exercises.
If acceptance is equal, describe the demonstrated benefit as reduced supervision.
If any comparison input or outcome is missing, report incomplete/inconclusive.
If measured value misses the thresholds, retain the simpler workflow and target
only the observed shortfall. Ten cases provide pilot evidence, not a broad
market-performance claim.

## Frozen decision thresholds (adopted default 2026-09-15)

The review's F-005 required these to be frozen before any case runs. They were
adopted on 2026-09-15 as defaults and MUST NOT be changed after the first case
result is recorded; changing them before the run requires a dated note here.

| Threshold | Value |
| --- | --- |
| Minimum accepted cases (Company OS arm) | 8 of 10, and not fewer than the agent + Markdown arm |
| Required reduction in total active human minutes vs agent + Markdown | 30% |
| Maximum total operating cost per accepted case | 1.5x the agent + Markdown arm |
| Maximum end-to-end latency per case | 2 business days from handoff |
| Frozen labor rate | 75 USD per hour, CAD converted at the day's rate |
| Review date for the decision | 2026-10-31; if no case results exist by then the milestone is recorded as not run |

## Five operational guarantees to exercise

Use controlled copies of workflow state and a disposable external-action sink.
Record these separately from ordinary throughput cases. The board-minutes task
does not establish payment safety; no invoice/payment claim follows from it.

| Guarantee | Observable exercise and required result |
| --- | --- |
| Exclusive claims | Two workers contend for one task; exactly one obtains active authority. After lease recovery, a stale worker cannot execute an effect. |
| Action-bound approvals | Try absent, expired, or reused approval and change recipients or document content after approval; dispatch is refused until the exact action is authorized. |
| Duplicate prevention | Submit the same logical distribution twice and retry after a lost response; the sink observes one effect, or the operation remains unresolved if provider semantics cannot establish that. |
| Durable outcomes | Interrupt after the sink accepts an action but before local settlement; restart preserves its identity and uncertainty, and reconciliation records the observed outcome. |
| Interruption recovery | Cancel during work and restart; new actions stop, completed work survives, and any already dispatched action remains tracked until resolved. Cancellation is not an assertion that an external action was undone. |

Record pass/fail/not-run with command, source revision, timestamps, and evidence
references. A document describing a guarantee is not behavioral evidence.

## Handbook portability and run provenance

The handbook is usable directly by either harness. It contains the procedure;
live task ownership, approval records, and unresolved effects remain operational
state. Existing JSON policies retain their runtime authority. For this experiment,
freeze the handbook and policies together and resolve discrepancies before use.

For each run, retain an immutable copy of the documents actually supplied, plus
their relative paths and SHA-256 digests, source commit when available, task brief
digest, input digest, and active profile digest. Hash file bytes even on a dirty
checkout; a commit alone does not identify uncommitted content. Record these in
the private run evidence alongside the existing result, including supplied
context and truncation/omissions. No new database schema is required to collect
this pilot evidence. Automatic capture by the runtime remains work to verify.

The first offline preparation helper is now
`node scripts/gestion-velora-knowledge.mjs`: `freeze` captures the handbook and
its four workflow/policy references, and `render` requires the independently
retained snapshot digest before producing portable Markdown. See
[Markdown knowledge boundary](MARKDOWN_KNOWLEDGE_BOUNDARY.md) for commands,
ownership and limits. Its output means prepared, not dispatched or approved;
it does not check off run-consumption evidence or collect private case inputs.

## Deliverables and next runnable step

- [x] Reuse the existing lighthouse contract and identify its limits.
- [x] Provide the shared Markdown handbook and strengthen the baseline definition.
- [ ] Freeze the private cases, model/settings, reviewer, and decision thresholds.
- [ ] Run all 30 case-arm measurements and the separate recovery/safety exercises.
- [ ] Collect document-revision evidence for every run and review the paired results.
- [ ] Decide which runtime mechanisms earned their cost; select one measured
      duplication/dependency candidate for a behavior-preserving simplification.

Validate preparation with `node scripts/gestion-velora-lighthouse.mjs --validate`.
After collecting result records, use the existing `--results` and
`--require-ready` command in the lighthouse guide. That checks evidence
completeness; the independent review above establishes the value decision.

The next operational step is to supply the private cases and freeze the
experiment record. No customer comparison or runtime guarantee has been proven
by preparing these documents.
