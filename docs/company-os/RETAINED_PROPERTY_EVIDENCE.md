# Retained property evidence and snapshot freshness

`company_os.property_evidence.bound.v1` adds mandatory retained document bytes
and explicit snapshot freshness to the property compiler. It preserves the
original documentary facts, SQL, amounts, namespaces and refusals. The original
asserted model remains available with its existing contracts and approvals.

## What is verified

The server decodes uploaded bytes and checks their SHA-256 against each declared
property document digest. It stores the exact bytes in
`company_business_retained_documents`, in the same transaction as the new source
snapshot. PostgreSQL independently generates the stored digest and byte length.
Rows and their generated metadata are immutable, tenant-isolated and linked to
the exact snapshot. Read-only analytics can select integrity metadata, but cannot
select the private content column or write the table.

Subsequent admission checks validate the immutable server-hashed bindings. They
do not re-download an external object or rehash bytes on every query. Every
declared manifest document must have a matching retained row. Missing bindings,
wrong IDs, digest differences, foreign scope and oversized records refuse.

This proves byte integrity. It does not establish document authorship, correct
extraction, accurate business interpretation, bank settlement or current business
state. The snapshot's business projection retains `evidence_state: asserted`.
Human meaning approval, asserted-fact acknowledgment and exact-instance
reconciliation certification remain separate requirements.

## Intake

Use the existing authenticated endpoint:

```text
POST /api/company/companies/:company_id/intelligence/enterprise-context/snapshots
```

Supply the existing snapshot fields and `manifest.property_evidence`, plus
`retained_documents`, an array of strict objects containing `document_id` and
standard-base64 `content_base64`. IDs must cover the manifest documents exactly,
without duplicates or undeclared entries. Each decoded file must contain 1 byte
to 2 MiB; the combined decoded size is limited to 8 MiB and the document count
to 500. The request body limit is 12 MiB. Paths, URLs and caller-supplied
verification flags are not retention inputs.

For example, an operator can prepare the added field from a mapping of document
IDs to their local original files:

```python
import base64
from pathlib import Path

def retained_documents(document_paths):
    return [
        {
            "document_id": document_id,
            "content_base64": base64.b64encode(Path(path).read_bytes()).decode("ascii"),
        }
        for document_id, path in sorted(document_paths.items())
    ]
```

The original file bytes must match the existing declared digests. Hashing the
structured projection or substituting a generated summary is not verification
of the original source. The intake response and receipt expose only binding
metadata, never uploaded content. A successful response includes
`retained_document_bindings` and
`document_byte_integrity: server_hashed_immutable_bytes`.

The endpoint preserves existing authenticated validation and connector authority
checks. Snapshot and retained rows commit atomically; a failed upload creates
neither. Retained intake refuses future capture timestamps. Existing snapshots
cannot be upgraded in place: retain originals with a new immutable snapshot.
Bytes remain retained with that snapshot until authorized company erasure; the
separate blob-artifact retention cutoff does not govern this table.

## Compile and certify

Use the existing compile endpoint or `company_analytics_compile` tool:

```json
{
  "source_id": "20000000-0000-0000-0000-000000000001",
  "query": {
    "model": "company_os.property_evidence.bound.v1",
    "snapshot_id": "30000000-0000-0000-0000-000000000001",
    "building_key": "example-building",
    "question": {
      "kind": "invoice_payment_review",
      "invoice": { "supplier_key": "example-supplier", "invoice_number": "EXAMPLE-1" }
    },
    "freshness": { "mode": "historical_snapshot" }
  }
}
```

These IDs are placeholders. The runtime derives company authority from admission
and resolves retained rows itself; callers cannot attach or assert binding proof
inside a query. The new model has no flag to downgrade its byte requirement.
The exact bindings, question, snapshot, freshness policy and model are bound into
the immutable query identity and human-reviewed contract.

GraphQL uses the same pipeline:

```graphql
query BoundQuestion($input: BoundPropertyEvidenceInput!) {
  boundPropertyEvidence(input: $input) {
    answer
  }
}
```

Its input matches the typed query without `model`. `freshness.mode` is an enum;
`max_age_seconds` is a GraphQL `Int`, used only for the recent mode. Complete
answers remain mandatory, including citations and refusals.

## Freshness meaning

| Mode                  | Rule                                                                                                           |
| --------------------- | -------------------------------------------------------------------------------------------------------------- |
| `historical_snapshot` | The exact pinned snapshot has no wall-clock age expiry; chronology and retained-byte requirements still apply. |
| `recent_snapshot`     | The stored capture timestamp must be within the reviewed `max_age_seconds`, from 1 to 604800 inclusive.        |

Recent mode, for example, is
`{"mode":"recent_snapshot","max_age_seconds":3600}`. Duration comparisons are
exact; fractional seconds beyond the approved bound refuse. Future capture
times refuse in both modes. SQL `as_of` must equal the actual stored snapshot
capture time, rather than a newly generated current timestamp.

Recency describes snapshot intake/capture age. A new upload of an old invoice
does not establish a current external source, current intercom functionality or
an open insurer claim. The compiler preserves original documentary dates and
refusals. Choosing a different mode or age changes the query identity and needs
new review and certification; it cannot revive an expired certificate silently.

The runtime checks evidence and freshness at compilation, review, certification,
execution and locked publication admission. Historical mode accepts a valid old
snapshot without weakening legacy contracts' existing 24-hour rules. Successful
bound result metadata identifies `source_integrity` as
`retained_document_bytes_verified`, with `business_claims: asserted`.

## Verification scope

Synthetic retained-source fixtures contain actual known bytes, with independent
handwritten totals, differences, counts and refusals. The existing private
Enticy projection is retained for compatibility replay, but does not supply all
original document bytes. Those records remain asserted; this feature does not
retroactively verify them or create live Enticy approvals.

Verification completed on November 29, 2026 (America/Toronto):

- All 52 compiler tests passed, including the eight bound-contract tests and
  the additional GraphQL path. Strict compiler Clippy and Rustdoc passed.
- All 42 production HTTP cases passed on fresh and upgraded owned databases,
  using the same SHA-256-verified executable. Migration replay, read-only
  capabilities and temporary-cluster cleanup passed, with all 16 gates green.
- Eight actual synthetic bound answers, across both databases, preserved full
  handwritten gold while reporting verified byte integrity for eight documents
  per snapshot. The private Enticy projection separately retained its asserted
  compatibility results; no original Enticy document verification is claimed.
- The byte-intake tests refused wrong hashes, malformed base64, missing/extra/
  duplicate documents, future capture, oversized bytes and foreign scope.
  Fake verification labels did not substitute for stored proof. Read-only
  content access and ordinary byte updates/deletes were denied.
- An old historical snapshot succeeded while recent mode refused it. After a
  real 30-second freshness window elapsed, new certification and execution
  under the existing certificate refused. A missing retained row after explicit
  owned-fixture corruption also refused, with no answer returned.
- Source-counterfactual testing caught a duration implementation that rounded
  away fractional seconds: the buggy executable failed the public test, and an
  independently built original executable passed. All 13 original semantic
  source pins remained unchanged.

The first HTTP attempt passed 40 of 42 cases. It exposed a missing middleware
receipt for unauthenticated snapshot intake and a fixture whose empty ontology
definition map prevented its intended missing-contract check. The exact intake
path was added to the central refusal recorder and the fixture was corrected;
the complete suite then passed on both databases. Failed evidence is preserved.

The final executable SHA-256 was
`7d12572ef4d25b02f0566fb15edc255ba13cb486e05d3ce41a75ccf106059af1`.
All 90 frozen compiler/runtime/acceptance files remained unchanged during the
successful run. Scoped hooks passed where applicable. The drift guard passed
with two unrelated generated-file warnings; shared-tree doctor reported no fatal
conditions and four untracked prototype-migration warnings. Whole-runtime
Clippy and the full root unit suite were not run.

No deployment, live tenant binding, actual owner certification or operating
database migration is implied by the owned-fixture verification.
