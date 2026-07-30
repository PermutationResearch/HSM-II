# Workflow Economics Contract

Status: canonical v1 contract for `hsm-scenario-lab-workflow-economics-6jr`

## Purpose and authority

Workflow Economics lets an operator ask Company OS questions such as “At 8,000 invoice runs per month, where does this stop making money?” The conversation is an input and explanation surface. It is not a calculator.

The authoritative path is:

1. resolve a tenant-scoped workflow identity and immutable workflow version;
2. take an as-of snapshot of operational evidence;
3. classify every datum as observed, operator-supplied, estimated, or derived;
4. validate units, currency, window, lineage, completeness, and null semantics;
5. run a versioned fixed-point calculator;
6. store a receipt containing the input digest, formula version, outputs, refusals, and sensitivity assumptions;
7. let the model explain only those receipt-backed results.

Scenario analysis is read-only. It cannot approve a request, dispatch work, alter a task, or silently promote an assumption into operational truth.

## Stable identity and time

Every contract is bound to:

- `company_id`: the tenant boundary;
- `workflow_key`: a stable product-owned identifier, not mutable display copy;
- `workflow_version`: the immutable definition revision that produced the cohort;
- `starts_at` and `ends_at`: a half-open observation interval `[starts_at, ends_at)`;
- `as_of`: the latest event time visible to the snapshot, at or after `ends_at`;
- `cohort`: all eligible runs, completed runs, or a versioned named cohort.

Inputs after `as_of` are refused. A later settlement requires a new snapshot and therefore a new digest; old receipts remain reproducible.

## Exact values, units, and currencies

Authoritative numeric values use canonical base-10 strings. Exponents, grouping commas, a leading `+`, insignificant leading zeroes, and trailing fractional zeroes are forbidden. This preserves exact values until the fixed-point calculator introduced by the calculator bead.

The v1 metric/unit mapping is:

| Metric | Unit | Meaning |
|---|---|---|
| `workflow_volume` | count of `workflow` | Cohort executions in the window |
| `customer_value_per_workflow` | reporting currency | Paid or explicitly assumed value attributable to one execution |
| `variable_cost_per_workflow` | reporting currency | Settled base cost that scales with one execution, excluding active review labor |
| `fixed_cost_per_window` | reporting currency | Cost allocated to the observation window regardless of volume |
| `active_human_review_seconds_per_workflow` | seconds | Human time actively spent reviewing or correcting one execution |
| `loaded_human_labor_cost_per_hour` | reporting currency | Declared loaded labor rate used to monetize active effort |
| `approval_queue_latency_seconds_per_workflow` | seconds | Elapsed waiting time; never labor cost by itself |
| `procurement_event_count` | count of `procurement_event` | Versioned commercial evidence events in the window |

Calculator outputs are typed as reporting-currency money, a count of workflows, or a dimensionless ratio. Each output uses the same known-versus-typed-unknown value model as inputs and additionally binds its formula version, input digest, source identifiers, and rounding policy.

All money must already be normalized to one ISO-style uppercase reporting currency. A mixed-currency snapshot is refused until a separately evidenced exchange-rate derivation normalizes it. The calculator never guesses a conversion rate.

Active review effort and approval queue latency are separate metrics because two hours waiting for approval is not two hours of paid labor. Later evidence work may derive active effort from review events and queue latency from timestamps, but it must never substitute one for the other.

## Evidence and null semantics

Every input carries:

- an exact known value, or a typed unknown reason;
- its unit;
- `source_type` and stable `source_id`;
- an `as_of` timestamp;
- provenance class;
- confidence class;
- for derived evidence, a formula version and all input source identifiers.

Unknown reasons are `not_observed`, `not_settled`, `not_allocated`, `withheld`, and `not_applicable`. Unknown is not zero. A known canonical `"0"` means the evidence affirmatively supports zero. A required unknown produces an `insufficient_evidence` refusal before arithmetic.

The provenance classes mean:

- `observed`: directly backed by Company OS events, receipts, contracts, or external source records;
- `operator_supplied`: explicitly entered by an accountable person for this scenario;
- `estimated`: a declared approximation with source and confidence;
- `derived`: deterministically calculated from enumerated source records under a named formula version.

There is intentionally no “LLM-computed” provenance class. A model can help elicit an operator-supplied assumption, but the record remains attributable to the operator and the engine owns all arithmetic.

## Completeness

The core v1 calculator requires workflow volume, customer value per workflow, base variable cost per workflow, fixed cost per window, active human-review seconds per workflow, and a loaded human-labor cost per hour. The labor rate is a typed, provenance-bearing input; approval queue latency is never substituted for it.

Validation derives—not accepts from the caller—one of four grades:

- `complete_observed`: all required values are known and none is operator-supplied or estimated;
- `complete_with_assumptions`: all required values are known, with at least one declared assumption or estimate;
- `partial`: some, but not all, required values are unknown or absent;
- `insufficient`: every required value is unknown or absent.

Completeness is not statistical confidence. Sensitivity bands are explicit changes to assumptions, not confidence intervals and not claims about a population distribution.

## Formula version 1

The deterministic calculator must implement these exact definitions. Monetary arithmetic is fixed-point in the reporting currency's declared scale. Division uses an explicit rounding policy recorded in the output receipt.

Let:

- `V` = workflow volume per observation window;
- `P` = customer value (or evidenced price/value proxy) per workflow;
- `B` = base variable operating cost per workflow, excluding active human-review labor;
- `H` = active human-review seconds per workflow multiplied by the loaded labor rate and divided by 3,600;
- `C` = fully loaded variable operating cost per workflow (`B + H`);
- `F` = fixed cost allocated to the observation window.

Then:

```text
revenue_or_value       = V × P
variable_cost          = V × C
total_cost             = F + variable_cost
contribution_per_unit  = P - C
contribution_total     = V × contribution_per_unit
operating_surplus      = revenue_or_value - total_cost
gross_margin_ratio     = operating_surplus / revenue_or_value
break_even_volume      = ceil(F / contribution_per_unit)
```

Required edge behavior:

- if `revenue_or_value = 0`, `gross_margin_ratio` is unknown with `zero_denominator`, not zero;
- if `contribution_per_unit = 0`, break-even is unreachable unless `F = 0`;
- if `contribution_per_unit < 0`, greater volume increases losses and break-even is unreachable;
- if `F` is unknown or not allocated, break-even and total-cost outputs are unknown/refused rather than treating `F` as zero;
- if required spend is not settled, cost and downstream outputs are unknown/refused;
- negative customer value, cost, or volume requires an explicitly versioned adjustment/refund metric; v1 ordinary inputs do not silently reinterpret it.

Customer value and price are related but not interchangeable. A paid contract or renewal can support willingness-to-pay; an internal time-saved estimate supports only an assumption. Procurement objections, security review, legal delay, rejection, and paid conversion are evidence events—not numeric scores invented by a model.

## Typed refusals

The contract emits stable refusal codes for unsupported versions, invalid identity/window/currency/unit/decimal/source, duplicate metrics, evidence after the as-of boundary, mixed currency, and insufficient evidence. Product surfaces must render the refusal and the exact missing or conflicting fields. They must not ask the model to “fill in” a refused number.

## Canonical input digest

Inputs are sorted by metric, serialized as the versioned contract, and hashed with SHA-256. The receipt records the `sha256:` digest. Input order therefore does not affect identity, while any evidence, source, confidence, window, cohort, currency, or workflow-version change does.

The digest is an integrity and reproducibility identifier. It is not an approval, signature, or claim that the assumptions are true.

## Operational evidence snapshots

The evidence implementation stores one immutable snapshot for a canonical company, workflow key/version, window, cohort, currency, and as-of request digest. Repeating that request returns the original snapshot and digest. Evidence recorded after the as-of boundary is excluded even if its business timestamp is backdated.

Run evidence is an append-only projection with exact company, workflow, task, run, terminal-generation, source-row, source-digest, and idempotency identity. A successful terminal outcome must resolve to a canonical `company_terminal_receipts` row. Failures and cancellations must resolve to the exact finished `agent_runs` row. Reopens resolve to the append-only reopen ledger; reconciliations resolve to an exact completion or rewritten terminal receipt. Mutable task state is never counted as an outcome.

Snapshot counts use distinct run identity and the latest definitive terminal evidence for each task generation. Duplicate terminal projections do not increase volume; a reopened generation removes its former terminal result and leaves the attempt censored unless a later generation settles. Attempts, admissions, retries, recoveries, reconciliation, reopens, cancellation, and censoring remain separately reported.

Spend is included only through an immutable link to an exact run-evidence row and an exact `spend_events` row with matching company and task. The snapshot re-hashes the spend source fields before inclusion. Unresolved agent identity, task mismatch, non-definitive runs, mixed units/currencies, or source-digest mismatch appear as typed exclusions rather than entering cost totals.

The snapshot ledger and its source projections are tenant-RLS protected and append-only except for company-level erasure. They are read-only analytics evidence and grant no execution, approval, settlement, or dispatch authority.

## Human review effort

Active review effort is captured through privacy-bounded append-only receipts. Each receipt binds company, workflow version, task, optional run and approval, pseudonymous reviewer hash, reviewer role, measurement method, active seconds, provenance, confidence, source identity, retention boundary, and optional correction lineage.

Supported methods are an explicit timer, an operator-entered duration, and an imported duration. Timer/import intervals must match their stated duration. Idempotency and source keys reject duplicate imports. Overlapping intervals for the same reviewer and task are rejected transactionally; the deterministic summary also unions intervals defensively. Corrections append a replacement that supersedes one prior receipt without changing workflow, task, run, or reviewer identity.

Receipt metadata cannot contain keystrokes, window titles, clipboard content, screen captures, or raw-activity streams. Retention is bounded to two years, and expired details are not eligible for active evidence reads.

Approval queue latency is derived only from the approval request's `created_at` and `decided_at` timestamps and is returned in a separate queue-latency structure. Pending or invalid intervals make that structure partial. Queue elapsed time is never added to active labor and never used to infer human cost. If no active-effort receipt exists, active effort is `unknown`, even when queue latency is known.

## Customer value, willingness to pay, and procurement

Customer-value events bind company, workflow version, optional task, canonical customer, value type, realized-versus-estimated status, amount/unit/currency, provenance, confidence, source, evidence reference, and correction lineage. Revenue, avoided cost, accelerated cash, and avoided loss require an explicit currency. Time and quality retain their native units. A realized value requires observed evidence with verified or high confidence; estimates remain visibly estimated and cannot be promoted by explanatory prose.

Procurement events form an ordered append-only timeline across discovery, security, legal, IT/integration, pilot, commercial approval, signed, rejected, renewal, and expansion. The derived timeline reports stages skipped between observed events as explicit gaps. Regressing or contradictory ordering suppresses elapsed-duration claims rather than manufacturing a clean funnel.

Only five commercial evidence types can support a willingness-to-pay assessment: accepted paid pilot, signed contract, renewal, expansion, and explicit rejection. They require a high/verified payment, contract, CRM, rejection, renewal, expansion, or paid-pilot source. Internal value estimates and LLM scores are explicitly excluded. The latest qualifying event determines the current confirmed/rejected status while all prior qualifying evidence remains cited.

Imports are idempotent by company/source and company/idempotency key. Corrections append a replacement and preserve the superseded row, workflow version, and customer identity. Both ledgers are tenant-RLS protected and grant no pricing, approval, or dispatch authority.

## Output receipt requirements

The calculator and integration beads must make every output carry:

- metric and exact value or typed unknown;
- unit and reporting currency where applicable;
- input digest and formula version;
- calculation timestamp and as-of boundary;
- provenance `derived` with source lineage;
- confidence no stronger than the weakest required input;
- rounding policy;
- scenario/baseline identity;
- refusal or threshold status when applicable.

An answer without this receipt can be conversational guidance, but it cannot be presented as an authoritative Company OS economics result.

## Measured capacity and failure behavior (6jr.10)

Measured on 2026-07-29 against local PostgreSQL by
`workflow_economics::evidence::tests::snapshot_capacity_holds_at_realistic_event_volume`:

- 4,003 window events (2,001 attempted runs; one settled terminal receipt):
  first snapshot materialization **53 ms**, cached replay of the identical
  request **3 ms**. Counts stay exact at volume — attempts never inflate
  `successful_runs`, `terminal_runs`, or `outcome_source_count`.
- Failure behavior at and beyond capacity: identical requests serialize on a
  per-request-digest advisory lock, so concurrent duplicates wait and then read
  the persisted row instead of re-aggregating; a replay always returns the
  original `snapshot_id` and `evidence_digest`. Memory scales linearly with
  window events (rows are loaded once per first materialization). Refusal
  semantics (`WorkflowNotFound`, validation errors) are unchanged by volume.
- The regression bound in the test is deliberately loose (60 s build,
  replay must not re-aggregate); it exists to catch pathological regressions,
  not to assert the measured numbers.

## Rollback notes (6jr.10)

- The four economics migrations (`20260729020000`–`20260729050000`) are
  append-only ledgers plus RLS policies; they hold no execution authority and
  can remain in place while the surfaces are rolled back.
- Backend rollback: revert commit `dc616d9` (module `workflow_economics`,
  `scenario_lab::economics{,_conversation}`, AgentChat economics lanes). The
  generic Scenario Lab run path does not depend on the economics modules.
- Console rollback: revert commit `205135f`; the scenarios page then renders
  the generic proof view for every run, including persisted economics runs.
- Persisted economics runs, snapshots, and receipts remain queryable after
  either rollback; nothing rewrites or deletes them (append-only, RLS-scoped).

## Database-layer evidence guards (6jr.10 review hardening)

- `recorded_at` integrity (migration `20260730030000`): every economics
  evidence ledger refuses future-dated `recorded_at` via trigger; tables with
  an `occurred_at` enforce `occurred_at <= recorded_at`; and the runtime
  role's INSERT grant is column-restricted to exclude `recorded_at`, so
  runtime writers always receive the server clock and cannot back-date into an
  already-observed as-of window. Historical backfill is owner-only and
  auditable.
- Snapshot grounding (migration `20260730040000`): inserts into
  `company_workflow_economics_snapshots` are validated against the
  source-guarded run-event ledger inside the transaction — aggregate counts
  are recomputed, every outcome lineage element must ground to a real terminal
  event, and every spend lineage element must ground to a real settled spend
  link. An internally digest-consistent but fabricated snapshot is refused
  with SQLSTATE 23514. If the Rust aggregation ever diverges from this guard,
  inserts fail closed rather than accepting unverified evidence.
- Provenance quarantine (scenario API): caller-supplied contracts have
  `observed`/`derived` provenance kept only where the server can verify the
  claim against the cited snapshot (volume = attempted runs; spend =
  snapshot-derived per-workflow attribution, shared with the conversational
  resolver). Everything else is persisted as `operator_supplied` with
  confidence capped at `high`; a snapshot-bound claim that contradicts the
  snapshot is refused. `llm*` source types can never ground an economics
  input.
