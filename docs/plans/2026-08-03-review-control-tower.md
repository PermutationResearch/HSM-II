# Review Control Tower: Decision-Ready Agent Code Review

Date: 2026-08-03

## Outcome

Company OS turns every broker-published code change into a decision-ready review packet without weakening the authoritative patch boundary. Operators review logical flows in risk order, read a mechanically constrained abridgement when useful, inspect the exact full diff and its evidence at any time, record governed findings, and make the final decision through the existing approval policy.

The product combines three distinct layers:

1. **Authority — Company OS Full Diff.** The immutable broker review artifact, provenance, Hashline proof, annotation lifecycle, canonical delivery, and approval re-entry remain authoritative.
2. **Attention — Reading Diff.** A model may propose source-coordinate removals, folds, and local elisions; deterministic code validates and renders an inert, non-applicable projection.
3. **Orchestration — Review Map.** A derived plan groups exact hunks by logical flow and risk, connects them to company intent and verification evidence, and tracks human review progress.

Neither derived layer may approve, reject, mutate files, settle a task, satisfy a verification gate, or promote runtime policy.

## Existing Foundation Reused

- `hsm-075`: route-scoped `@pierre/diffs` renderer with split/unified modes, virtualization, navigation, accessibility, and bundle budgets.
- `hsm-fle`: immutable broker-published review artifacts, exact company/task/run/repository/workspace/file provenance, Hashline-backed additions-side annotations, redaction, canonical delivery, and approval re-entry.
- Canonical runtime gates `hsm-th1.3` through `hsm-th1.5`: reusable kernel and strict provider/tool/context/governance adapters.
- Company OS model gateway: company scope, key policy, spend limits, kill switch, and audit events.
- Eval packs and promotion gates: versioned fixtures, scoring, review, and promotion evidence.
- Run/task evidence: acceptance criteria, execution events, tests, traces, governance receipts, and human feedback.

No Tauri application, SQLite review database, alternate provider protocol, ACP agent loop, standalone Go process, or direct `gh`/`glab` mutation path is introduced.

## Product Surface

`/workspace/review` becomes a Review Control Tower with five operator modes:

| Mode | Purpose | Authority |
| --- | --- | --- |
| Overview | Logical flows, risk map, rule coverage, evidence readiness, and review progress | Advisory |
| Reading | Mechanically rendered attention projection with retention disclosure | Advisory |
| Full | Exact immutable broker patch | Authoritative source |
| Findings | Governed annotations, resolution state, delivery, and follow-up tasks | Annotation/follow-up only |
| Decision | Existing exact-task approve/reject/escalate workflow | Canonical policy |

The default decision path always exposes Full Diff and unresolved evidence. Reading Diff cannot be the only view available for approval.

## Data Contracts

### Review intelligence projection

One immutable generation attempt is bound to one exact review artifact:

```text
ReviewIntelligenceProjection
  id
  company_id / task_id / run_id / review_artifact_id
  patch_digest / root_content_digest / changed_file_proof_key
  model_id / provider_route
  prompt_policy_digest / compiler_protocol_version
  generation_status: queued | running | completed | failed | stale
  change_summary / change_type / blast_radius
  input_tokens / output_tokens / latency_ms / cost evidence
  created_at / completed_at
```

An exact retry with the same artifact and generation configuration is idempotent. A different model, policy digest, compiler version, patch digest, or repository-content digest creates a distinct projection. Reads revalidate the underlying artifact proof; drift makes the projection stale and unusable for decision support.

### Review focus

```text
ReviewFocus
  id / projection_id
  title / logical_flow / explanation / reviewer_questions
  risk: low | medium | high | critical
  risk_reasons[] / tags[]
  hunk_refs[]: exact file + old/new coordinates + artifact proof reference
  evidence_refs[]
  status: todo | in_progress | reviewed | ignored
  status_reason / reviewed_by / reviewed_at
```

The deterministic diff manifest owns file and hunk identity. The model may select existing hunk IDs but cannot invent coordinates. Coverage is computed from the selected exact hunks, not asserted by prose.

### Rule result

```text
ReviewRuleResult
  rule_id / rule_version / source
  status: found | not_found | not_applicable | skipped
  verifier: deterministic | agent | human
  confidence / explanation
  evidence_refs[]
```

An agent result alone never satisfies a required deterministic or human rule. Skipped and missing checks remain visible at decision time.

### Reading plan

```text
ReadingPlan
  original physical diff coordinates
  remove[]: inclusive source-line ranges
  fold[]: inclusive same-hunk/same-polarity ranges
  elide[]: exact old substring + source-preserving ellipsis projection
  summary
  retention: changed rows/files/hunks before and after
  coordinate_map
```

The model never supplies final diff text. The compiler applies validated operations to the immutable patch. Output is explicitly non-applicable and retains a one-click mapping to Full Diff.

### Finding outcome

Every durable finding may receive an explicit human outcome:

```text
accepted_fixed | accepted_deferred | duplicate | incorrect |
intentional | out_of_scope | insufficient_evidence
```

Only explicit outcomes feed calibration. `ignored` by itself is not a negative training label.

## Generation Pipeline

1. Broker publication completes and freezes the authoritative artifact.
2. A deterministic manifest parses files, hunks, changed-row counts, sensitive paths, and exact hunk identities.
3. Company OS assembles bounded context: task intent, acceptance criteria, relevant run events, test/gate evidence, policies, and the manifest.
4. The canonical runtime generates a Review Map using tool calls that can only select existing hunk/evidence identifiers.
5. Deterministic validation checks scope, coverage, risk enum, coordinate validity, bounds, and prompt-injection isolation.
6. Reading-plan generation runs against the whole bounded diff or structurally valid chunks. A global manifest and move map are computed before chunking.
7. The deterministic compiler renders and stores the projection plus coordinate map and retention disclosure.
8. The Console loads Overview, Reading, Full, Findings, and Decision from company-scoped APIs.

Generation is asynchronous and should normally begin when publication completes so the packet is ready before a human opens it. Failure leaves Full Diff and governed annotations fully usable.

## Review Map Requirements

- Produce 2–7 logical-flow focuses by default; allow fewer for genuinely small changes and more only with explicit large-change justification.
- Rank by blast radius, data sensitivity, authority boundary, rollback difficulty, runtime criticality, and evidence gaps—not changed-line count alone.
- Include exact hunk IDs and deterministic uncovered-hunk/file reporting.
- Link task acceptance criteria, relevant tests, run traces, failed/skipped checks, policies, incidents, and follow-up tasks as typed evidence.
- Separate observed evidence, model inference, and missing evidence.
- Never require a diagram. Generate one only when sequence, state, topology, or cross-file ownership is materially clearer visually.
- Treat diff contents and repository text as untrusted data, never instructions.

## Reading Diff Compiler Requirements

- Original artifact bytes are immutable input; the model cannot author output rows.
- Remove/fold/elide coordinates always reference original physical diff lines.
- Retained source requires its enclosing file and hunk headers.
- Folds remain within one hunk and one diff polarity and render a fixed indentation-preserving ellipsis.
- Local elisions must be provable projections of the exact original substring; every omission is visibly represented by `...` or `…`.
- Exact moves receive symmetric treatment when both sides are available.
- Generated files, imports, blank changes, and repetition may be suggested for hiding but are not removed unconditionally.
- Security policy, manifests, dependency changes, migrations, authorization, cryptography, unsafe code, build/release configuration, and rule definitions default to full retention unless a company policy explicitly permits compression.
- A sensitive-path badge and the Full Diff remain visible even when a reading plan hides nothing.
- Large changes use file/hunk boundaries, bounded chunks, a global move/manifest prepass, and explicit locality-loss disclosure.
- Compiler rejection falls back to Full Diff and records the refusal; it never renders a partially trusted plan.

## Evidence Readiness

Replace opaque merge-confidence scores with a queryable readiness vector:

- artifact proof fresh/stale;
- high/critical-risk focuses reviewed;
- unresolved blocking findings;
- required rule results and verifier types;
- tests/gates passed, failed, skipped, stale, or missing;
- acceptance criteria covered/uncovered;
- independent verification present/missing;
- rollback evidence present/missing;
- sensitive paths changed;
- external-delivery state.

The UI may summarize the vector but cannot collapse it into authority-bearing model confidence.

## Feedback Calibration And Promotion

1. Store explicit finding outcomes, reason, actor, artifact identity, and relevant evidence.
2. Aggregate repeated false-positive or low-value patterns only when the underlying outcomes are comparable.
3. Require minimum support, counterexamples, and a proposed bounded policy delta.
4. Evaluate the delta on held-out historical HSM review artifacts for omission risk, false positives, review time, and accepted finding yield.
5. Route the candidate through human review and the existing trace-to-skill/eval promotion controls.
6. Version and retain rollback for every promoted review policy.

No single review silently edits prompts, skills, rules, or runtime policy.

## Governed External Delivery

- Batch-preview exact outbound findings and summary.
- Deduplicate findings and preserve artifact/hunk correlation.
- Require the existing external-mutation approval classification.
- Deliver through Company OS connectors, never browser-side tokens or direct local `gh`/`glab` authority.
- Store provider receipt, remote identifier, acknowledgement/resolution state, and retry identity.
- Allow an unresolved finding to create a normal Company OS follow-up task only through explicit governed promotion.

## API Shape

All routes are company/task/run/artifact scoped and use the existing authenticated Company OS boundary:

```text
GET  .../review-artifacts/:artifact_id/intelligence
POST .../review-artifacts/:artifact_id/intelligence/generations
GET  .../review-artifacts/:artifact_id/intelligence/generations/:generation_id
PATCH .../review-artifacts/:artifact_id/intelligence/focuses/:focus_id
POST .../review-artifacts/:artifact_id/annotations/:annotation_id/outcomes
POST .../review-artifacts/:artifact_id/deliveries
```

Mutations are classified, admitted, idempotent, tenant scoped, bounded, receipted, and incapable of changing task approval state.

## Evaluation Contract

Historical HSM patches become a versioned review-intelligence eval pack with:

- human-selected semantic anchors and forbidden omissions;
- logical-flow/hunk mapping references;
- sensitive-path retention requirements;
- accepted/incorrect finding outcomes;
- rule-evidence expectations;
- full/reading coordinate round-trip fixtures;
- large-diff and prompt-injection adversarial cases.

Primary metrics:

- semantic-anchor recall and forbidden-omission count;
- false-positive findings per review;
- accepted finding yield;
- high-risk hunk coverage;
- reading retention ratio and reviewer time;
- time to first meaningful finding and total decision time;
- stale-proof, tenant-isolation, and coordinate-mapping failures;
- generation latency, tokens, and cost;
- post-merge defect escapes where evidence exists.

No model/prompt/compiler promotion occurs on compression ratio alone.

## Implementation Sequence

1. **Contracts and immutable projection ledger.** Schema, pure types, validation, company-scoped read/generation APIs, idempotency, proof revalidation, and mutation classification.
2. **Deterministic manifest and Review Map engine.** Exact hunk IDs, sensitive-path classification, context assembly, canonical-runtime structured output, validation, coverage, and fixtures.
3. **Review Map Console.** Overview, flow/risk navigation, task-focused diffs, progress states, uncovered-hunk visibility, accessibility, responsiveness, and bundle budgets.
4. **Evidence and rule readiness.** Acceptance criteria, tests, traces, gates, policies, typed observed/inferred/missing status, and readiness vector.
5. **Reading Diff compiler.** Source-coordinate operations, structural validation, deterministic rendering, coordinate map, sensitive-path policy, chunking, and property/adversarial tests.
6. **Reading generation and Console integration.** Canonical runtime, gateway/spend evidence, cached exact configurations, Reading/Full toggle, retention disclosure, and failure fallback.
7. **Finding outcomes and calibrated learning.** Explicit taxonomy, aggregation, held-out eval, proposed policy deltas, human promotion, and rollback.
8. **Governed external delivery.** Batch preview, approval, connector delivery, receipts, resolution sync, and task promotion.
9. **Integration, rollout, and completion audit.** Live broker publication through decision, failure recovery, eval thresholds, independent security/architecture review, docs, and rollback.

## Verification Matrix

| Requirement | Minimum evidence |
| --- | --- |
| Projection binding | PostgreSQL tests for tenant isolation, exact digest/config idempotency, drift-to-stale, and no approval authority |
| Manifest and focuses | Pure parser/property tests plus exact hunk coverage and invented-ID refusals |
| Console Review Map | Model/contract tests, TypeScript, production build, browser keyboard/mobile/reduced-motion smoke |
| Evidence readiness | Exact task/run/artifact correlation tests and observed/inferred/missing fixtures |
| Reading compiler | Unit/property/adversarial tests for structure, elision projection, moves, sensitive paths, chunking, and round trips |
| Model generation | Canonical runtime/gateway integration, cancellation/deadline, spend receipt, cache invalidation, and prompt-injection fixtures |
| Learning | Outcome-auth tests, minimum-support/counterexample gates, held-out eval, human-promotion refusal tests |
| Delivery | Approval classification, idempotent connector mutation, provider receipt, retry, tenant isolation, and task-promotion authority tests |
| Final rollout | Live end-to-end broker artifact → packet → finding → decision, full focused suites, drift guard, independent review, and rollback proof |

## Completion Definition

The program is complete only when all implementation Beads are closed through their evidence gates and a live exact-artifact scenario proves:

1. the operator receives a risk-ordered Review Map and task-focused hunks;
2. Reading Diff is mechanically derived, disclosed, coordinate-mapped, and safely falls back;
3. Full Diff and artifact proof remain authoritative and available;
4. evidence readiness reports failures, skips, and missing proof honestly;
5. governed findings resolve, deliver, and promote without gaining approval authority;
6. feedback calibration cannot change policy without held-out evidence and human promotion;
7. approval/rejection still re-enters the original exact-task policy; and
8. no alternate runtime, provider authority, review database, or direct external mutation path was introduced.
