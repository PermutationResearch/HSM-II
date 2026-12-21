# Retained-byte property evidence

`company_os.property_evidence.bound.v1` composes the existing documentary property model with mandatory retained-document bindings and explicit snapshot intake freshness. All asserted v1 source types, facts, SQL and whole-answer semantics remain unchanged. The new model has its own immutable contract, semantic manifest, query identity and certification binding.

Every declared source document requires an immutable server-generated retained row identity, exact source document ID, SHA-256 digest and byte length. Intake checks uploaded bytes against the declared digest; the database generates digest and length from private immutable content. Runtime admission, review, certification, execution and publication revalidate canonical binding metadata and current retention eligibility. Query results and model-facing metadata do not expose private retained content. There is no caller `verified` flag or integrity downgrade mode.

This proves which retained bytes the source declarations refer to. It does not authenticate the author, establish that extraction or interpretation is correct, prove settlement or payer authority, or make historical observations current. Human meaning review and independent full-answer reconciliation remain required. Currency uncertainty, separate insurer/broker namespaces, explicit reported statuses and all existing refusal codes remain intact.

Queries require one freshness mode:

- `{ "mode": "historical_snapshot" }`: no wall-clock age expiry for this specific immutable snapshot. Future capture/document dates still refuse, and required bytes must remain eligible under retention policy.
- `{ "mode": "recent_snapshot", "max_age_seconds": 86400 }`: snapshot intake must fall within the exact reviewed window, bounded to 1..604800 seconds. The comparison includes fractional seconds. This is recent intake, which can be a new upload of old evidence. It does not establish the latest remote source, a complete current inventory or present business state.

A newer unrelated snapshot does not invalidate an explicitly historical answer. A fresh upload does not unlock current pending/open-claim counts or payment actions. Source document dates and observation dates are preserved; neither is replaced by intake time. SQL rows must report the actual immutable capture timestamp, even for history.

The retained metadata set covers all manifest documents, with at most 500 documents, 2MiB per document and 8MiB total. The compiler checks metadata shape, exact coverage and digest linkage; authenticated runtime code owns intake hashing, storage provenance and eligibility checks. Binding order is canonicalized by document ID before it enters the immutable contract and identity.

The JSON query adds mandatory `freshness` to the existing snapshot/building/question fields and uses the new model discriminator. Existing asserted queries keep their existing model and contracts.

```graphql
query Bound($input: BoundPropertyEvidenceInput!) {
  boundPropertyEvidence(input: $input) {
    answer
  }
}
```

GraphQL input omits `model` and includes the same mandatory freshness object. Only freshness `max_age_seconds` adds an Int input; literals/variables must fit signed 32-bit integers, and the bound model further restricts the positive range. Floats and numeric strings are refused, without changing monetary string encoding or either existing GraphQL root.

The pure APIs accept separately loaded v1 evidence and server-resolved DocumentBindings. They do not fetch storage or assert that metadata proves bytes. The immutable contract pins the complete binding set, its digest, the base semantic manifest, new code/retention law, mandatory integrity and exact freshness mode. Canonical measurement comparison still retains the complete supplied answer and removes only runtime as_of.
