# Decision Evidence for Company OS: Design Extraction from `franken-evidence`

Date: 2026-08-31

## Decision

Company OS should independently implement the useful **design pattern** in
`franken-evidence` 0.4.9: a small, validated decision explanation with progressive
human renderings. It should not import or copy the crate today.

The reusable ideas are:

1. one typed record for what was chosen, the labeled probability distribution,
   the quantitative factors behind it, calibration evidence, and fallback state;
2. validation at every construction and deserialization boundary;
3. progressive “Decision Cards,” from a one-line run-story summary to raw,
   comparable diagnostics; and
4. outcome-linked calibration and decision deltas that make the record improve
   over time.

The published crate demonstrates these ideas with a nine-field record,
validation, JSONL export, and level 0–3/HTML/Markdown renderers
([schema](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/lib.rs.html#58),
[validation](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/lib.rs.html#305),
[export](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/export.rs.html#132),
[renderers](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/render.rs.html#64)).
Company OS needs a stronger form because its decisions are tenant-scoped,
receipt-backed, policy-versioned, outcome-linked, and sometimes authoritative.

Direct dependency adoption remains blocked. Version 0.4.9 declares Rust edition
2024 and `LicenseRef-MIT-OpenAI-Anthropic-Rider`, while the Company OS workspace
declares a Rust 1.84 MSRV. The published package also does not provide enough
license text to clear the custom rider
([published manifest](https://docs.rs/crate/franken-evidence/0.4.9/source/Cargo.toml.orig#1-17)).
Standard decision-theory concepts, validation rules, and progressive-disclosure
UI patterns may be independently implemented without crate code or imports.

## What to extract, and what to correct

| Published pattern | Keep | Correct for Company OS |
|---|---|---|
| Chosen action plus posterior | A compact quantitative decision record | Label every probability in the record; never rely on vector position. |
| Expected loss by action | Make tradeoffs inspectable | Add only when the loss definition is outcome-backed and versioned; never synthesize loss from an unrelated score. |
| Calibration score | Surface whether confidence deserves trust | Compute Brier/ECE from linked outcomes with window, sample count, bins, censoring, and policy version. Never accept a self-asserted scalar. |
| Fallback boolean | Make primary-path failure visible | Persist a machine reason code, triggering condition, source policy, resulting path, and receipt reference. |
| Top features | Show why the model moved | Preserve all named factor contributions needed to recompute logits/scores; derive “top factors” only for presentation. |
| Builder plus validated deserialization | Prevent malformed evidence | Keep fields private and expose only validated constructors/deserialization; public mutable fields in the crate can bypass validation. |
| Level 0–3 cards | Progressive explanation | Render from the canonical typed record, escape every target format, include evidence links, and persist comparable deltas. |
| Rotating JSONL | Portable offline artifact | Keep Postgres/traces authoritative. Import/export must report every rejected line and schema mismatch. |

Two source behaviors must not be reproduced. `JsonlExporter::append` serializes
without validating the public record
([source](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/export.rs.html#167)),
and `read_jsonl` silently skips corrupt or invalid lines anywhere while not
checking the schema version
([source](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/export.rs.html#275)).
The crate's posterior is also an unlabeled `Vec<f64>`
([source](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/lib.rs.html#75));
that is too ambiguous for Company OS replay or audit.

## Target contract: private `DecisionEvidenceV1`

Introduce an internal Company OS module, initially `pub(crate)` only. All fields
remain private; `try_new`, typed incremental builders, and validated
deserialization are the only construction paths.

```text
DecisionEvidenceV1
├── schema_version, decision_id, decision_family, decided_at
├── company_id, task_id?, run_id?, trace_id?, selection_decision_id?
├── chosen_action
├── candidates[]
│   ├── label
│   ├── probability?          # only under a named probability contract
│   ├── raw_score?            # retain pre-softmax/additive value
│   ├── eligible
│   └── constraint_codes[]
├── factors[]
│   ├── name, observed_value, coefficient?, contribution, candidate_label?
│   └── source_ref?
├── calibration?              # computed snapshot, never caller opinion
│   ├── method, target, window_start, window_end, sample_count
│   ├── brier_score, ece, bin_spec, censored_count
│   └── policy_version, dataset_digest
├── fallback?
│   ├── reason_code, trigger, original_path?, resulting_path
│   └── policy_version, receipt_ref?
├── expected_loss?            # P2 shadow-only at first
│   ├── loss_function_version, units, candidate_losses[]
│   └── outcome_definition, dataset_digest, estimate_window
├── policy/model/prompt/input digests and evidence refs
└── validation_version
```

Required invariants:

- IDs are tenant-consistent; the chosen action appears exactly once in
  `candidates` and is eligible.
- Candidate labels are unique and nonempty. A probability contract is all-or-none:
  every candidate is labeled, finite, nonnegative, and the sum is within a named
  tolerance of 1.0.
- Raw scores and factor contributions are finite. When the producer declares a
  recomposable linear score, `bias + Σ contribution` must match the stored raw
  score within a versioned tolerance.
- Every fallback has a registered machine reason code. Free text is explanatory,
  never the grouping key.
- Calibration and expected loss require their method/version, outcome target,
  sample/window metadata, and dataset digest. Missing provenance means the field
  is absent, not zero.
- Serialization is possible only for a validated value. Deserialization returns
  structured validation errors; it never silently repairs evidence.

## Company OS seams

### Trace router: first producer

[`trace_router.rs`](../../src/company_os/trace_router.rs) is the correct P0
producer. It already extracts named features, computes two learned scores and a
two-way softmax, retains only the winning confidence, gates novelty/risk/low
confidence to a frontier model, persists the decision, and mirrors a subset onto
the run trace.

Change the internal prediction boundary to preserve, before choosing:

- both labeled probabilities: `thin_local` and `substantive_rlm`;
- both raw label scores;
- bias and every `weight × observed_value` contribution, labeled by candidate;
- chosen action, threshold, novelty result, risk result, learned-policy state,
  router version, and policy digest; and
- a reason-coded fallback/escalation record.

Do not infer expected loss here in P0. `confidence` may remain for compatibility,
but it becomes a projection of the chosen labeled probability, not the only
retained probability. Extend `router_context_json`, `log_decision`, and export
schema v2 additively so training rows and old readers remain understandable. The
governed review/eval/canary/activation loop in
[`trace-router-lane.md`](../company-os/trace-router-lane.md) remains the authority.

### Flywheel selector and calibration: preserve explanation, learn from outcomes

[`flywheel_selector.rs`](../../src/company_os/flywheel_selector.rs) already
separates an advisory recommendation from admission authority and persists named
score components, capability fit, Beads evidence, selector version, and context
digest. Emit `DecisionEvidenceV1` with raw score and factor contributions, but do
not relabel its deterministic additive score as a probability or posterior.

[`flywheel_calibration.rs`](../../src/company_os/flywheel_calibration.rs) already
joins sealed exploration decisions to outcomes, retains propensities, reasons,
censoring, temporal holdout, support diagnostics, and effective sample size.
Reuse that discipline for outcome-linked calibration. Exploration propensity is
the probability of assignment, not automatically the probability that a choice
is correct; Brier/ECE applies only after a separate predictive target is declared.

### Model governance: P2 shadow consumer

[`model_governance.rs`](../../src/company_os/model_governance.rs) already excludes
models without current governed eval evidence, applies a quality floor and
high-water ratchet, compares candidates to an incumbent, and considers price.
This is the right P2 shadow site for expected loss because hard eligibility is
already explicit. Expected loss must rank only the candidates that remain after
quality, safety, authority, evidence freshness, budget, and human gates. It must
not turn a blocked candidate into an eligible one.

### State-first runtime, channels, and admission: receipts and authority

[`state_first_runtime/mod.rs`](../../src/company_os/state_first_runtime/mod.rs)
already validates fallback reason codes against prepared policy, budgets fallback
count, and writes fallback receipts. Reuse its reason-code and receipt discipline;
do not create a parallel boolean-only fallback vocabulary.

[`agent_channel.rs`](../../src/company_os/agent_channel.rs) already supports typed
task-decision evidence and governed channel receipts. Channel messages should
carry a reference plus a compact Decision Card, not an independent mutable copy
of the evidence.

[`admission_control.rs`](../../src/company_os/admission_control.rs) remains the
execution authority. Decision evidence can explain recommendations, holds,
releases, and claims, but it cannot grant admission or bypass dependency, gate,
capacity, budget, evidence, or principal checks.

### Run stories and quality cockpit: progressive Decision Card

[`run_story.rs`](../../src/company_os/run_story.rs) should project one card per
decision evidence reference:

- **Level 0 — Glance:** chosen action, chosen probability when valid, fallback
  reason badge, policy version, and one evidence link.
- **Level 1 — Why:** all candidate probabilities/raw scores, the leading positive
  and negative factors, hard-constraint summary, and calibration status.
- **Level 2 — Inspect:** complete factor table, probability distribution,
  threshold/gate evaluation, provenance/digests, outcome when available, and a
  comparable prior-decision delta.
- **Level 3 — Debug:** canonical structured record, validation version, source
  refs, and import/replay diagnostics.

This implements the quality-cockpit rule that every number has a “show me why”
path to a run story and complements its intent/plan/evidence/action/result model
([product contract](../company-os/agent-quality-observability-product.md#3-run-stories)).
Cards are projections, never the system of record. HTML and Markdown renderers
must escape untrusted labels and factor names; the published crate escapes HTML
([source](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/render.rs.html#706))
but interpolates names directly into Markdown
([source](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/render.rs.html#730)).

## Roadmap and acceptance criteria

### P0 — Typed evidence and progressive cards

Deliver:

1. private validated `DecisionEvidenceV1` types and structured error codes;
2. trace-router production that preserves both labeled probabilities, both raw
   scores, and all factor contributions;
3. additive Postgres/trace/export persistence with identity and policy/input
   digests; and
4. Level 0–3 Decision Card projections in run stories.

Acceptance:

- Unit/property tests reject empty/duplicate labels, non-finite numbers,
  incomplete or non-normalized probability sets, unknown fallback codes,
  ineligible chosen actions, and contribution/score mismatches.
- A fixed trace-router fixture round-trips with exactly two labels, probabilities
  summing to `1 ± 1e-12`, raw scores, bias, and every nonzero factor contribution;
  recomputing softmax and scores matches stored values within `1e-12`.
- For 100 sampled new router decisions, chosen `confidence` equals the stored
  chosen-candidate probability and no decision has an unlabeled probability.
- A persisted record can be located from both the run story and trace-router
  decision; tenant, run/task, router version, policy digest, and input digest agree.
- Snapshot tests cover all four card levels, fallback/no-fallback, missing
  calibration, long Unicode, and hostile HTML/Markdown strings. Level 0 fits 120
  Unicode scalar values and every card links to the same canonical record.
- Existing routing outputs and governance activation gates are unchanged by the
  evidence emission path; an evidence-write failure is observable and follows a
  documented fail-open/fail-closed policy appropriate to the call site.

### P1 — Outcomes, calibration, fallback observability, and durable deltas

Deliver:

1. outcome links for eligible decision families;
2. multiclass Brier score and fixed-bin ECE snapshots by decision family and
   policy version, including as-of window, sample count, bins, and censoring;
3. a registered fallback reason vocabulary and receipts across router/runtime;
4. Postgres-persisted deltas against the prior comparable decision; and
5. strict JSONL import reports.

“Comparable” means same company, decision family, candidate-label set, target,
and compatible schema/policy lineage. A delta reports added/removed candidates,
probability/score/factor changes, gate changes, fallback changes, and later
outcome changes. It is not merely an in-memory previous record keyed by free-text
component, as the crate's `DiffContext` is
([source](https://docs.rs/franken-evidence/0.4.9/src/franken_evidence/render.rs.html#397)).

Acceptance:

- Golden fixtures establish the exact multiclass Brier formula, ECE bin edges,
  empty-bin behavior, temporal cutoff, and deterministic output. Results match an
  independent reference calculation within `1e-12`.
- Calibration is not emitted below a declared minimum sample size; every emitted
  snapshot includes policy version, target, window, sample count, censored count,
  bin counts, and dataset digest. Re-running at the same as-of boundary is byte
  stable after canonical serialization.
- At least 99% of fallback/escalation decisions in a bounded canary carry a known
  reason code; the remainder are explicitly counted as contract violations, not
  grouped into an empty/unknown bucket. Each runtime fallback links its receipt.
- Every new evidence record either links a persisted comparable delta or records
  the reason no comparison exists. Delta replay from the two source records is
  deterministic.
- JSONL import returns `ImportReport { accepted, rejected, headers, schema_errors,
  line_errors[] }`; `accepted + rejected + non_record_lines` equals physical line
  count. Invalid middle lines, invalid tail lines, unknown schema versions, and
  duplicate decision IDs are surfaced. Default governed import fails closed on
  any rejection; an explicit recovery mode still writes a receipt and preserves
  every rejected line reference.

### P2 — Shadow expected-loss governance after hard constraints

Deliver a versioned, shadow-only loss model for one bounded family, preferably
cost-aware model recommendation. Define outcomes and units before fitting: for
example quality regression penalty, task failure/safety penalty, latency, and
cost. Record each term separately; the scalar total is a projection.

The order is mandatory:

```text
hard authority/safety/evidence/quality/budget constraints
    -> eligible candidate set
    -> expected-loss estimate inside that set
    -> shadow recommendation
    -> eval + review + bounded canary
    -> only then a separately governed activation proposal
```

Acceptance:

- 100% of shadow decisions identify the loss-function version, units, outcome
  definition, term values, estimate window, sample count, dataset digest, and
  uncertainty interval; every candidate is independently proven eligible first.
- Replay from frozen inputs reproduces candidate losses and ranking within the
  declared numeric tolerance. Missing/stale inputs produce `no_estimate` with a
  reason code, never a zero loss.
- Shadow output has no runtime or admission authority, demonstrated by tests that
  perturb or delete it without changing the selected production model/task.
- Offline/holdout evaluation reports calibration, realized loss, quality-floor
  violations, safety violations, latency, cost, and subgroup coverage against the
  current policy. Promotion is blocked on any hard-constraint violation or missing
  current evidence, regardless of lower estimated loss.
- Any activation proposal uses existing distinct review, eval, canary, rollback,
  and receipt machinery; expected loss never creates a second promotion path.

## Non-goals

- No direct `franken-evidence` dependency, source copying, or MSRV increase while
  the custom license rider and toolchain decision remain unresolved.
- No replacement of governance events, task events, refusal/fallback receipts,
  Postgres ledgers, trace artifacts, validation proofs, or replay boundaries.
- No canonical JSONL ledger and no acceptance of silent record loss.
- No fabricated posterior from an additive relevance score, no calibration score
  without linked outcomes, and no expected loss without a versioned loss model.
- No reduction of complete factor contributions to a lossy `top_features` list.
- No Decision Card treated as proof; it is a readable projection with links to
  typed evidence and receipts.
- No probability or loss optimization that overrides Company OS hard constraints,
  admission authority, human gates, or fail-closed model-governance rules.
- No cross-company or cross-decision-family comparisons without an explicit,
  reviewed compatibility contract.

## Recommended implementation order

Start with P0 on the two-label trace router because its scores, softmax, factors,
version, persistence, export, and governed activation path already exist. That
produces immediate operator value without inventing decision theory. Then attach
outcomes and calibration in P1, borrowing the as-of/censoring/support discipline
already present in Flywheel calibration. Only after those measurements are stable
should P2 introduce expected loss as shadow model-governance telemetry.

