# Governed property evidence compiler

Model `company_os.property_evidence.v1` extends the governed compiler to documentary
property questions. It compiles a closed question to one SQL query over an exact
immutable source snapshot. The agent provides neither SQL nor joins.

This adapter reports dated source observations. It does not establish bank
settlement, physical cash custody, payer authority, current intercom functionality
or current insurer lifecycle state. Human meaning approval and a separate
query-instance reconciliation certificate remain required before publication.

## Source contract

The existing authenticated enterprise-context snapshot API accepts a manifest
containing `property_evidence`. No new database, table, grant or ingestion route
is introduced. Evidence remains explicitly asserted; source digests and a human
acknowledgment do not turn it into server-verified retained bytes.

The separate [bound property contract](./RETAINED_PROPERTY_EVIDENCE.md) adds
retained byte verification and explicit snapshot freshness without changing
these asserted v1 semantics or existing approvals.

The closed `PropertyEvidence` type contains:

- Documents with an explicit building key, date, role and digest.
- Invoice revisions with supplier-scoped identity, face amount and optional currency.
- Separate payment acknowledgments with an explicit reported status, method,
  amount, date and optional invoice balance.
- Intercom observations with a dated status and separate directory, call-routing,
  prerequisites or management-registration aspect.
- Unit-to-broker associations and separately namespaced insurer claim references.
- Broker statements scoped to explicitly enumerated incident IDs and a date.
- Actual annex observations identifying covered units; an unidentified lead is
  insufficient.

Every observation carries its own building key and a citation matching a declared
document ID, digest, date and source locator. Tenant and source authority come
from authenticated admission and the stored source relationship. They are never
inferred from document text or a folder name. The payload has no fields for raw
message bodies, resident names, contacts or access-device codes; source locators
should identify evidence without copying those details.

## Typed questions

Compile through the existing `company_analytics_compile` tool or authenticated
`POST .../governed-analytics/compile` route. These entry points also accept the
[GraphQL query frontend](./GOVERNED_GRAPHQL_COMPILER.md), which lowers into the
same typed question and retains the same governance and evidence requirements.
For example, a typed JSON request is:

```json
{
  "source_id": "20000000-0000-0000-0000-000000000001",
  "query": {
    "model": "company_os.property_evidence.v1",
    "snapshot_id": "30000000-0000-0000-0000-000000000001",
    "building_key": "example-building",
    "question": {
      "kind": "selected_invoice_reconciliation",
      "invoices": [{ "supplier_key": "example-supplier", "invoice_number": "EXAMPLE-1" }]
    }
  }
}
```

The example IDs are placeholders, not live tenant bindings. Every parameter,
including the complete question and snapshot, is fixed in the immutable
definition. Changes produce a different candidate. Recompilation checks the
complete definition, semantic manifest and source-evidence digest at review,
execution and publication.

| Question kind                                                         | Supported result                                                                              | Enforced limit or refusal                                                               |
| --------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| `selected_invoice_reconciliation`                                     | Selected invoice faces, acknowledgments, currency-separated totals and dated invoice balances | No vendor-wide balance or bank settlement inferred; ambiguous acknowledgments refuse    |
| `invoice_payment_review`                                              | Original faces and later reported payment values remain separate, with a numeric difference   | No fresh payable inferred; unknown currency and unexplained differences stay explicit   |
| `heating_annex_coverage`                                              | Distinct documented unit coverage from an identified annex                                    | Missing original annex evidence refuses; empty `units` selects the whole declared annex |
| `dated_intercom_observations`                                         | Individual dated statuses and aspects through the requested date                              | Refuses a current pending count; directory listing is not successful call routing       |
| `incident_associations`                                               | Distinct selected units, broker identities, separate insurer identities and scoped statements | Refuses a current open-claim count; unit overlap does not merge namespaces              |
| `current_pending_count`, `current_open_claim_count`, `payment_action` | None                                                                                          | Deterministic compiler refusal                                                          |

Amounts are decimal strings. Source lexemes remain unchanged; computed totals
and differences are canonical decimal text without floating-point transport,
rounding or currency conversion. Bounded counts and source ordinals are typed
integers. A payment acknowledgment with no currency can use the exact linked
invoice's explicit currency; the original acknowledgment still retains null and
the result identifies `linked_invoice_face` as the basis. Two dollar signs alone
do not establish an ISO currency code or a monetary difference unit.

## Governance and correctness

The existing compile, review, contract GET, certification, deprecation and query
routes serve both compiler domains. Recorded-order requests remain compatible.
Property reporting requires current `analysis` and `metric` policies; financial
questions additionally require `invoice` and `supplier` policies. These remain
company-wide entity/use policies, not principal-specific field grants.

Meaning approval checks the exact stored domain's semantic digest. Property
certification must reference the exact source snapshot pinned in the question,
not merely another snapshot owned by the same source. Current policies, source
scope, meaning approval and certificate status are rechecked before publication.

Property measurement sets use the existing model/key/version/parameters/unit/rows
envelope. Their rows contain the complete structured answer: every amount,
observation, date, status, citation, namespace and refusal. Normalization excludes
only top-level runtime `as_of`. It never substitutes compiler results for supplied
gold. A citation-only disagreement therefore fails even when monetary totals
match. Expected values stay private and are not returned by contract GET.

Successful property results identify `structured_evidence` encoding. Missing
evidence and invalid requests produce reason-coded refusal receipts. Unsupported
current claims can also appear as explicit refusal codes alongside supported
historical facts. A computed answer that differs from certified gold returns
`422 authoritative_result_mismatch` with a failed canonical receipt and no answer
rows. The existing 500-group limit and database statement timeout still apply.

These guarantees apply to the receipted structured result. Free-form AgentChat
prose has no new numerical or semantic verifier; consumers must retain the
returned refusal codes and documentary scope when presenting an answer.

## Verification

The HTTP runner retains the original 22 recorded-order cases and adds seven
property cases. It builds one production-router executable and runs the same
hash-verified binary on fresh and upgraded owned databases. It also exercises
property compilation through the actual ToolRegistry and HTTP admission path.
The GraphQL frontend adds five more HTTP tests to this same runner; see its
[verification section](./GOVERNED_GRAPHQL_COMPILER.md#verification) for the
expanded suite and current acceptance results.

```sh
HSM_ENTICY_PROPERTY_FIXTURE=/absolute/private/http-private-fixture.json \
  bash scripts/company-os-governed-analytics-http-test.sh
```

The optional private fixture has `property_evidence` plus five `cases`, each with
`case_key`, typed `query`, and either complete `expected_rows` or a reason-coded
`refusal`. The runner pins its bytes before execution. It uses owned synthetic
test principals and database IDs, never a live company mapping or actual owner
signoff. Git fixtures contain synthetic data only. Without a private fixture,
the same test exercises a synthetic five-question fixture.

Verification completed on 2026-11-29:

- All 29 Rust compiler tests passed, including ten property tests and the
  existing recorded-order tests. Strict all-target compiler Clippy and Rustdoc
  passed with warnings denied.
- Standalone PostgreSQL checks passed five complete structured-answer cases
  and four company/source/snapshot/building scope probes.
- All 29 production HTTP cases passed on both fresh and upgraded owned
  databases, using the same SHA-256-verified executable. The existing `radars`
  feature was enabled to mount the real snapshot ingestion route. Migration
  replay, read-only capabilities and owned-cluster cleanup passed.
- The private Enticy replay produced four complete answers matching the frozen
  independent gold, plus the expected missing-annex refusal, on each database.
  Actual responses, query/model references and receipt/certificate IDs were
  retained outside Git. Test authority and database bindings were synthetic;
  these are not live Enticy certificates.
- Removing distinct incident aggregation in isolated emitted SQL produced the
  wrong count and failed gold comparison. Restoring the original passed again;
  shared production source was not counterfactually changed.
- Scoped hooks passed where applicable. The drift guard passed with two
  unrelated generated-file warnings; shared-tree doctor reported no fatal
  conditions and three existing untracked-migration warnings. Whole-runtime
  Clippy and the full root unit suite were not run.

The live Enticy rollout still requires an authenticated domain owner to review
the source projection and its meaning, bind the real tenant/source and certify
exact instances. No owner review or operating database change is implied by
test-fixture approvals.
