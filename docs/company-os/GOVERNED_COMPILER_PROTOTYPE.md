# Governed compiler prototype: recorded orders

The separate [property evidence adapter](./PROPERTY_EVIDENCE_COMPILER.md) extends
this governed path to documentary property questions. Its verification status
and source-evidence limits are documented there.

The agent submits a closed business question. A deterministic compiler chooses
expressions, relationships and SQL; the model supplies no SQL. HSM registers the
result as an immutable query version. Human meaning approval and a separate
certificate for the exact query parameters and reconciliation evidence are
required before compiled results can be published.

The pure package is `crates/company-os-governed-compiler/`. Runtime integration
lives in `src/company_os/governed_analytics/` and its parent module. This is an
implementation prototype, not a deployment or domain-owner certification.
The recorded-orders V3 HTTP acceptance passed all 22 cases on both fresh and
upgraded databases using the same frozen executable. The expanded property
acceptance subsequently passed all 29 cases on both database paths.

```mermaid
flowchart LR
  Q[Typed question] --> C[Deterministic compiler]
  C --> D[Immutable definition and semantic digest]
  D --> M[Human meaning review]
  E[Source snapshot and exact reconciliation] --> I[Human instance certification]
  M --> X[Read-only execution]
  I --> X
  P[Current principal and policy] --> X
  X --> V[Compare computed values with certified evidence]
  V --> R[Recheck authority and write receipt]
  R --> A[Publish validated result]
```

## Domain and meaning

Model `company_os.recorded_orders.v1`, compiler
`company_os.governed_compiler.runtime.v3`.

Grain is one stored `company_orders.id` within one company and non-null source
namespace. It does not deduplicate separate stored records of the same purchase.

| Metric                    | Definition                                             | Unit              |
| ------------------------- | ------------------------------------------------------ | ----------------- |
| `order_count`             | Count matching stored orders                           | orders            |
| `recorded_amount_total`   | Sum stored amounts, casting each from float to numeric | selected currency |
| `recorded_amount_average` | Same sum divided by matching order count               | currency/order    |

These are recorded amounts, not recognized revenue. Every request fixes one
uppercase three-letter currency; there is no conversion. Null, NaN or infinite
amounts invalidate monetary results. Negative amounts remain valid. The source
columns are double precision, so this adapter cannot recover original accounting
precision. An accounting adapter needs authoritative decimal or minor-unit data.

Supported dimensions, at most two:

- `customer_segment`: current source-specific mirror segment, joined on company,
  selected source and external customer ID. Unmatched orders retain a null
  segment. Canonical customer primary-source display fields do not define this
  relationship.
- `order_status`: stored provider status, including null. No status is excluded
  unless requested explicitly.
- `recorded_day`: UTC day of ingestion `created_at`, not source order date.

Periods are explicit RFC3339 half-open intervals. Segments are current, not
historical. Product allocation and order-line measures have no supported
relationship and refuse. Ambiguous source customer keys invalidate the result
rather than multiplying order grain or choosing an arbitrary match.

## Versioned semantic contract

`SemanticManifest` defines the terms, grain, units, relationship cardinality,
source mapping and evidence requirements. It pins six repository source files,
including the customer mirror migration and ingestion path. These code pins
establish implementation provenance, not the truth of external source data.

The full typed manifest and its SHA-256 digest are embedded in each immutable
compiled definition. The digest participates in the definition key and request
digest. Changing source pins or semantic content creates a distinct candidate;
it cannot silently reuse an earlier meaning approval.

Only the compiler chooses expressions, identifiers and joins. Caller values are
bound parameters. Company, source and currency are fixed by enum constraints.
Date/status bindings can reuse a calculation shape, but every exact parameter
instance needs its own evidence certificate. At review and execution HSM
recompiles and compares the SQL, schemas, units, manifest and validation contract.
Older runtime.v1/v2 artifacts must be recompiled and reviewed.

The static AgentChat prefix establishes contract precedence over summaries and
unsupported chat claims. `company_analytics_contract_get` returns the exact
version's manifest, schemas, review status and requirements with pinned tool
output. It grants no authority and returns no expected reconciliation answers.
Execution checks current authority independently of prompt or memory retention.

## Human meaning review and instance certification

All routes begin `/api/company/companies/:company_id/governed-analytics`. Existing transport bearer,
principal admission and company scope remain mandatory.

| Operation                                       | Authority and result                                                                                                                                                             |
| ----------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `POST …/compile`                                | Admitted tools principal submits only `source_id` and typed `query`; registers/reuses an immutable draft and governance receipt                                                  |
| `POST …/queries/:key/versions/:version/review`  | Active device-backed owner/admin human reviews exact meaning; approval requires current digest and confirmations for definitions, grain, relationships and evidence requirements |
| `GET …/queries/:key/versions/:version/contract` | Read-only admitted principal and current data-use policy; returns meaning metadata without gold measurements                                                                     |
| `POST …/certifications`                         | Active owner/admin human certifies exact parameters against a current resolved reconciliation and source snapshot                                                                |
| `POST …/certifications/:id/deprecate`           | Active owner/admin human withdraws a certificate; remains possible after policy or compiler support changes                                                                      |
| `POST …/query`                                  | Exact approved version, parameters and `certificate_id`; compute, validate, reconcile and receipt before publication                                                             |

Review approval includes:

```json
{
  "decision": "approved",
  "rationale": "Domain review with cited evidence",
  "meaning_attestation": {
    "model_digest": "sha256:<current semantic digest>",
    "definitions_confirmed": true,
    "grain_confirmed": true,
    "relationships_confirmed": true,
    "evidence_requirements_confirmed": true
  }
}
```

Certifying one query instance includes:

```json
{
  "query_key": "<compiled key>",
  "query_version": 1,
  "parameters": { "<required parameter>": "<exact bound value>" },
  "reconciliation": { "case_key": "<case>", "sequence": 2 },
  "note": "Review of the source and independent expected measurements",
  "acknowledge_asserted_evidence": true
}
```

HSM loads expected and observed typed measurement sets from existing
reconciliation events. A `resolved` status alone, empty objects or matching
arbitrary JSON are insufficient. Model digest, company/source, query/version,
parameters, unit, dimension grain, freshness and exact canonical decimal values
must agree. The human identity comes from authenticated admission, never a
caller-supplied signature. This is an attested review, not a claim of an external
cryptographic signature.

Source snapshot bytes currently have no server verification pipeline. This
prototype accepts explicitly acknowledged **asserted** evidence and retains that
state. Manually labelling a snapshot `verified` is refused; a status label cannot
replace verification. The certificate does not prove that a human investigated
correctly or that a connector export is complete.

Certificates and revocations are append-only. A deprecated certificate cannot
be revived by issuing a fresh ID for identical reconciliation evidence. A new
evidence reference requires a new review. Expected rows stay internal to the
certification comparison and are excluded from the model-facing metadata path.
Other authorized enterprise-context APIs are not claimed to hide all existing
reconciliation objects.

## Execution safeguards

- Current company-wide `external_report` allows are required for `order`,
  `metric`, `analysis`, and `customer` if the segment relationship is used.
  Exact-purpose or wildcard deny wins. Missing allows refuse. These policies do
  not express principal-specific metric, source or field grants.
- The read-only lane validates the current meaning approval and exact active
  instance certificate before SQL. The separately locked publication transaction
  rechecks principal, policies, approval, certificate and reconciliation head.
  Changed permission context prevents publication.
- Computed measurements use canonical decimal strings without f64 comparisons
  or tolerances. A mismatch yields `422 authoritative_result_mismatch`, a failed
  execution receipt and a reason-coded refusal, with no numerical answer.
- Compiled successful output uses `hsm.company_os.governed_analytics.result.v2`.
  Legacy operational approved SQL retains result.v1; the restricted analytics
  profile refuses such legacy artifacts.
- At most 500 groups may be returned. The SQL checks overflow before the outer
  limit. Omitted compiled limit means 500; any explicit other value refuses.
- PostgreSQL gets a transaction-local 30-second `statement_timeout`, with a
  31-second client backup. Database cancellation returns 504
  `analytics_query_cancelled`; the backup returns `analytics_query_timeout`.
  The blocked-query test checks backend cancellation while its source lock is
  still held. Timeout produces a refusal receipt and no numerical receipt.
- Inline null, freshness and uniqueness checks remain active. `as_of` is the
  oldest filtered order observation, not proof of a complete source export.

The model-facing analytics profile exposes exactly `company_analytics_compile`,
`company_analytics_contract_get`, `company_sql_query` and session-scoped
`recall_tool_output`. It has no approval,
certification, shell, arbitrary SQL or external-action tool. The compile tool
retains mutation policy and `database:write`; metadata is read-only and pinned.
General operational capabilities remain separate.

The compile tool returns a compact registered reference and parameter bindings,
without SQL or a duplicate full manifest. Large tool outputs retain the existing
governed spill store. Exact recalled pages are digest-checked, session-scoped and
pinned; neither the registry nor the native transport spills those bounded pages
again. A preview must be recalled before treating it as a complete contract or
result. No arbitrary filesystem or cross-session retrieval is added.

The publication gate governs the structured analytics result and its canonical
receipt. Arbitrary AgentChat prose has no new numerical verifier. Consumers
must use receipted result fields as the authoritative values; model explanations
and chat summaries do not become certified evidence.

The deployment profile is a capability ceiling, not a grant. AgentChat's sealed
run policy must explicitly allow all four tools, including `recall_tool_output`.
The default task-worker baseline permits recall only for the separate opt-in
compression pilot; this prototype does not widen that baseline. Tool permission,
company authentication, source policies and human certification still apply.
Installing a tool does not override a sealed-policy denial.

`HSM_CREDENTIAL_BOUNDARY=openrouter-gateway-v1` is currently unsupported with the
analytics profile: that separate task-worker credential allowlist does not admit
the analytics tools. This prototype does not widen it. The HTTP acceptance fixture
uses the existing disabled credential boundary, with Company OS authentication
and query policies still enforced. Gateway deployment needs its own reviewed
capability configuration and acceptance test.

## Migrations and verification

Three forward migrations repair registry locking without adding UPDATE grants,
add narrow read-only source projections, and add immutable instance certificates
with tenant-bound receipt references. They have not been applied to an operating
database. Fresh and HEAD-baseline upgrade rehearsal use disposable owned clusters.

```sh
governed_aot_cargo() {
  env HSM_CARGO_ENGINE=cargo RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= \
    RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= \
    bash scripts/cargo-reliable.sh "$@"
}
governed_aot_cargo test --offline -p company-os-governed-compiler --tests
governed_aot_cargo build --offline -p company-os-governed-compiler --bin company-os-governed-compiler
HSM_GOVERNED_COMPILER_BIN="${HSM_CARGO_TARGET_DIR:-target}/debug/company-os-governed-compiler" \
  python3 crates/company-os-governed-compiler/tests/postgres_correctness.py
bash scripts/company-os-governed-analytics-http-test.sh
```

The HTTP runner uses the production router, role-separated NOINHERIT database
logins, actual worker delegation and human device tokens. Synthetic primitive
fixtures and hand-calculated gold are separate from compiler SQL. It retains
manifest, lockfile, source hashes and stage logs. It builds once through the build
queue, copies and verifies the executable's SHA-256, then explicitly runs the
ignored suite against both fresh and upgraded databases without rebuilding.
No operating database is cloned or modified. The optional private property
fixture loads a local source projection into disposable databases. Filtered
zero-test runs are not verification.

Verification recorded on 2026-11-29:

- Authoritative compiler verification passed 19 Rust tests, 19 owned PostgreSQL
  tests, strict all-target Clippy and strict rustdoc. Ordinary Cargo/rustc used
  fresh targets with all four wrapper variables cleared. Earlier wrapper-affected
  observations and an unexpected green counterfactual remain preserved but are
  not counted as authoritative evidence.
- An isolated, source-pinned decimal-transport counterfactual failed all three
  metric assertions in its selected test. Restoring the verified executable
  passed all three; shared production source was not mutated.
- The integrated production HTTP target typechecked and built with all four
  wrapper variables cleared. The same SHA-256-verified executable passed all 22
  tests on fresh and upgraded databases, including authenticated tool dispatch,
  human admission, certificate withdrawal, numerical reconciliation, source
  namespaces, bounded execution, PostgreSQL cancellation and contract recall.
  Full migration replay, read-only capability checks and owned-cluster cleanup
  passed. No operating database or live source evidence was used.
- The first V3 fresh HTTP run passed 20 tests and failed two because required
  nullable dimensions were incorrectly rejected after correct measurements.
  Required-property validation now respects explicit schema nullability. Both
  regressions passed in the final fresh and upgrade runs above.
- V2 deadline counterfactual ran the full 16-test fresh HTTP suite: 15 passed and
  the intended deadline case failed when only the database timeout was disabled.
  Its exact source was restored. This proves the regression test detects that
  omission; it does not establish the final V3 suite passes.
- Prior fresh/upgrade read-only privilege probes passed. Removing the new grant
  migration produced the expected missing source-column privilege failure.
- Scoped compiler admission structural tests passed 2 tests. The global inventory
  still reports 2 pre-existing workspace-baseline-selftest authority findings,
  reproduced against unchanged HEAD. Canonical envelope recognition also exposes
  its missing governance receipt. Receipt inventory counts are refreshed to 332
  routes/331 writers, with the missing-receipt ceiling kept at 0 and the existing
  gap named explicitly; the global receipt gate remains failed.
- Scoped hooks passed where applicable; YAML and Console lint hooks were skipped
  for no matching files. The drift guard passed TypeScript safety checks with two
  unrelated generated-file warnings. Shared-tree doctor reported no fatal
  conditions and three warnings for these untracked migrations. Full root unit
  tests and whole-runtime Clippy were not run.

Before live use, a domain owner must review the definitions and independent
source evidence. Persistent connector quality monitoring, verified retained
source bytes, additional domain adapters, GraphQL, federation and multi-fact
measures remain separate work. Discovery output alone is never certification.
