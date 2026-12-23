# Governed GraphQL compiler frontend

GraphQL is an input language for the existing governed compiler. A supported
document lowers to the same closed recorded-order or property query as typed
JSON, then follows the existing PostgreSQL compiler and admission path. The
caller supplies no SQL, relationship expression or access-policy override.

## Submit a query

Use `company_analytics_compile` or
`POST /api/company/companies/:company_id/governed-analytics/compile` with the
same authenticated principal and source as a typed request:

```json
{
  "source_id": "20000000-0000-0000-0000-000000000001",
  "query": {
    "language": "graphql",
    "document": "query Review($input: PropertyEvidenceInput!) { propertyEvidence(input: $input) { answer } }",
    "operation_name": "Review",
    "variables": {
      "input": {
        "snapshot_id": "30000000-0000-0000-0000-000000000001",
        "building_key": "example-building",
        "question": {
          "kind": "invoice_payment_review",
          "invoice": {
            "supplier_key": "example-supplier",
            "invoice_number": "EXAMPLE-1"
          }
        }
      }
    }
  }
}
```

IDs and source names above are placeholders. Company authority comes from
runtime admission. The property model is fixed by the frontend; it is not an
input field. Other input names and enum values follow the existing snake_case
typed vocabulary. Standard GraphQL input literals are also supported.

For recorded orders, use:

```graphql
query Orders($input: RecordedOrdersInput!) {
  recordedOrders(input: $input) {
    measurements
  }
}
```

Its input contains `metric`, `currency`, `recorded_from`, `recorded_to`, and
optional `dimensions` and `status`, matching the recorded-orders typed query.
For an ungrouped query, omit `dimensions` or pass `[]`; explicit null is refused
by the existing typed contract. An explicit null `status` means no status filter.
The complete schema is exported as `company_os_governed_compiler::graphql::SDL`.

This endpoint compiles a draft. Its response remains the existing receipted
draft-registration JSON envelope. It is not a general GraphQL resolver service
or an alternate execution API. Meaning review, instance certification, contract
retrieval and execution continue through the existing governed routes/tools.

## Supported language and admission

The [retained-evidence contract](./RETAINED_PROPERTY_EVIDENCE.md) also adds
`boundPropertyEvidence(input: BoundPropertyEvidenceInput!) { answer }`. It
requires immutable server-hashed document bindings and an explicit historical
or recent snapshot freshness mode. The original roots retain their contracts.

The original frontend accepts one query operation and one root field, either
`propertyEvidence(input: PropertyEvidenceInput!) { answer }` or
`recordedOrders(input: RecordedOrdersInput!) { measurements }`. The required
leaf selects the complete structured result, including documentary limitations
and refusal codes. Field projection cannot omit those qualifications.

Variables and literals are checked against the closed schema before lowering.
Unsupported fields, inputs, operations and selections refuse. Aliases, fragments,
directives, introspection, mutations, subscriptions and multi-root documents are
outside this first language version. Document and input bounds apply before
compilation; execution retains the existing row and timeout limits.

The frontend bounds documents to 32 KiB and applies a separate 32 KiB budget
to decoded variable strings, keys and scalar estimates. Nesting is limited to
16 levels, input nodes/tokens to 8,192, collections to 500 items and variables
to 32. Identifiers use GraphQL `String`; enum literals are unquoted, while JSON
variable enum values are strings. Domain validation still checks dates, UUIDs,
currency, conditional question fields and evidence independently of SDL typing.

Equivalent GraphQL and typed JSON requests produce the same governed query
identity. The existing semantic model digests and SQL lowering remain authoritative.
Frontend syntax grants no approval or access capability. Tenant/source/snapshot/
building checks and current reporting policies run on the lowered request.
Human meaning approval and exact-instance certification remain separate steps,
and their status is checked again before result publication.

All property evidence constraints and refusals described in
[the property compiler contract](./PROPERTY_EVIDENCE_COMPILER.md) still apply.
In particular, absent annex evidence refuses, historical intercom observations
do not establish a current pending count, and broker references do not establish
a current open insurer-claim count. Source evidence remains asserted until a
retained-byte verification mechanism is implemented.

## Verification

The compiler package has public lowering tests for both domains and invalid
GraphQL inputs. The production HTTP acceptance runner exercises the existing
typed cases alongside GraphQL compilation, human review, reconciliation,
certification, execution and refusal receipts:

```sh
HSM_ENTICY_PROPERTY_FIXTURE=/absolute/private/http-private-fixture.json \
  bash scripts/company-os-governed-analytics-http-test.sh
```

The optional private fixture uses the same frozen five-question property
evidence and independent expected answers as the typed replay. Synthetic
tenant IDs, principals and approvals are created only in owned test databases.
Without that fixture the runner uses a synthetic five-question set. Actual
GraphQL-path responses are retained in `HSM_PROPERTY_GRAPHQL_HTTP_CASE` records.

Compiler verification passed 43 tests, including 14 GraphQL tests, with strict
all-target Clippy and Rustdoc. Coverage includes variables/defaults, scalar and
enum coercion, complete selections, authority/SQL injection refusals, duplicate
fields across all parser-ignored separators, block-string boundaries and limits.
An isolated buggy-source executable failed the CR-comment duplicate-field
regression; an independently built original-source executable passed the same
test. The initially reused private target produced an invalid control, which is
preserved and excluded from the proof. A durable replay recipe is in
`tests/mutations/governed-graphql-duplicate-input` for a clean committed checkout.

Production HTTP acceptance passed on November 29, 2026 (America/Toronto):

- All 34 tests passed on fresh and upgraded owned PostgreSQL databases, using
  the same SHA-256-verified executable. Migration replay, read-only capability
  checks and temporary-cluster cleanup passed.
- The frozen private Enticy replay returned four complete answers matching
  independent gold and the missing-annex refusal on each database. All ten
  actual GraphQL-path responses were independently compared with the frozen
  expectations after the run; expected answers were excluded from model tools.
- Real ToolRegistry-to-HTTP GraphQL compilation retained draft-only authority.
  Equivalent typed and GraphQL inputs shared candidate/query identities.
  Missing authentication, foreign scope, unsupported syntax, missing meaning
  approval/certification, changed limits and denied reporting policy refused
  with governance receipts.
- All 74 frozen compiler/runtime/acceptance files remained unchanged. Scoped
  hooks passed where applicable. The drift guard passed with two existing
  unrelated generated-file warnings; shared-tree doctor reported zero fatal
  conditions and three existing untracked-migration warnings.

The executable SHA-256 was
`c4ff61184d4deffc93455a549d8ebd09e9757a3ef5a9a98d303107d4dbf97633`.
Private actual answers, receipts and complete gate evidence are retained outside
Git. Two earlier queued HTTP builds were deliberately stopped before compilation
to include concrete lexical fixes; their evidence and superseded source freezes
are preserved. They are not positive acceptance results. Whole-runtime Clippy
and the full root unit suite were not run; the actual production library and
router were built and exercised by this acceptance suite.

This remains a bounded GraphQL frontend for the two governed domains on
PostgreSQL. No live Enticy tenant binding, owner approval or deployment is
implied by test-fixture authority. Free-form agent prose has no new semantic
verifier; consumers must preserve the structured result's evidence and refusals.
