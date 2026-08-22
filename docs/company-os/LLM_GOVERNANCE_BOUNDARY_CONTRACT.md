# LLM governance boundary contract

Status: canonical v1 architecture contract for regulated and financially sensitive Company OS
deployments.

## Principle

The model is not the governance layer. Company OS establishes identity, authority, semantic
meaning, query safety, and result evidence before a model is allowed to explain anything.

The model may be powerful at language, synthesis, summarization, and visualization. It must not be
given database credentials, an unrestricted corporate database connection, or authority to decide
whether a retrieval or mutation is permitted.

## Required order

Every governed intelligence request follows this order. A later stage may not substitute for an
earlier one:

```text
transport identity
    -> canonical tenant/principal identity
    -> permission and delegation admission
    -> ontology/entity/relationship/definition binding
    -> deterministic query lookup
         | hit -> approved query
         | miss and policy allows -> generated SQL validation
         | miss and policy denies -> refusal
    -> read-only execution and snapshot
    -> result integrity + units + definitions + freshness + reconciliation
    -> immutable execution receipt
    -> approved model explains the receipt
```

The reusable stage boundary is [`crates/company-os-core/src/governed_intelligence.rs`](../../crates/company-os-core/src/governed_intelligence.rs).
Its consuming types are one-way: permission enforcement consumes an identity, ontology binding
consumes an authorized identity, planning consumes an ontology-bound context, SQL validation
consumes a plan, and explanation input can only be produced from an established result.

## Company OS implementation

### Identity and permissions

The governed analytics HTTP route admits the tenant through the verified mutation envelope, then
opens a Company-scoped read-only transaction and calls
`require_governed_principal_read_only_tx` before loading an approved query definition. The
principal and permission context are revalidated in the receipt transaction; a permission change
between retrieval and publication refuses the result.

Canonical identity and delegation rules live in `src/company_os/work_package_governance.rs` and
`src/company_os/tool_catalog.rs`. Principal tokens are verified by Company OS. They are never model
parameters.

### Ontology and definitions

An approved query version carries an immutable `ontology_version`, `definition_versions`, result
schema, units, and validation policy. An ontology binding is not a prompt instruction: it is part
of the approved query authority and is returned with the result receipt. New governed adapters
must use `OntologyContract` and provide explicit entity, relationship, and definition sets that
are a subset of the admitted permission scope.

Migration `20260817010000__governed_analytics_ontology_scope.sql` persists explicit entity and
relationship arrays. New query versions with no entity scope are rejected at the database trigger;
legacy versions that predate the migration remain immutable and are refused by the runtime until a
new version supplies the scope.

If the ontology or definition binding is missing, empty, stale, or outside the admitted scope,
the request is refused. The model must not be asked to guess a business definition, join, unit, or
entity mapping.

### Deterministic queries before generated SQL

`company_analytics_query_definitions` and
`company_analytics_query_versions` are the deterministic query registry. Only the latest approved
event authorizes execution. The governed intelligence stage selects a deterministic plan whenever
one exists, even if a caller also supplies generated SQL.

Generated SQL is an exceptional fallback. It requires explicit policy, a single bounded `SELECT`
or `WITH … SELECT`, no mutating statements or dangerous functions, a row bound, and a final
read-only database-lane validation. The regulated `governed-analytics` deployment profile does
not expose raw SQL to the model: its model-facing registry contains only the exact approved-query
tool, and the raw `schema-catalog/query` route returns `403`.

### Result establishment

The execution route uses a database-enforced read-only repeatable-read transaction and records the
Postgres snapshot. Before publication it validates:

- required non-null result columns;
- an allowlisted result-column set (unexpected columns are refused before model projection);
- units for numeric values;
- ontology and definition-version authority;
- freshness/as-of timestamps and maximum age;
- configured data-quality checks;
- required reconciliation checks;
- permission continuity between retrieval and receipt publication.

The immutable execution receipt stores the bound parameters, SQL digest, permission digest,
snapshot digest, result digest, semantic context, validation state, quality state, and warnings.
An invalid result is returned as a refusal, not as a model-completable gap.

### Model explanation boundary

The model receives a projection of the established result: receipt identity/digest, rows, units,
ontology version, definition versions, freshness, integrity, and reconciliation status. It does
not receive SQL, database URLs, bearer tokens, credential material, permission internals, raw
tool inputs, or private reasoning. The model may explain, summarize, or visualize these facts; it
cannot approve a query, alter a permission, promote an assumption, or turn a refusal into a value.

The answer receipt binds the selected provider/model/version, provider-reported model identity,
execution receipt, claim validation, faithfulness status, and final output digest. A model answer
without an execution receipt is conversational guidance only and is not authoritative Company OS
analytics.

## Deployment policy

Use `HSM_COMPANY_OS_DEPLOYMENT_PROFILE=governed-analytics` for regulated/reporting-only lanes. In
that profile:

- model tool discovery and execution are allowlisted to `company_sql_query`;
- `company_sql_query` accepts an exact `query_key` and positive `query_version`, never raw SQL;
- automatic provider failover is disabled;
- the approved model provider, model ID, and model version must be pinned;
- streaming is disabled until provider-reported identity can be receipt-bound;
- the read-only database credential is held by the Company OS lane, never by the model.

The default `operational` profile intentionally preserves the broad Company OS tool surface for
ordinary work. It must not be used as evidence that a regulated deployment is governed; sensitive
workloads must opt into the governed profile and its admission/receipt gates.

## Non-goals and safety boundaries

- This contract does not make a model a policy engine.
- This contract does not treat a schema search result as permission to retrieve rows.
- This contract does not treat a model-generated SQL string as approved merely because it parses.
- This contract does not infer zero, currency, freshness, reconciliation, or definitions from
  missing data.
- This contract does not expose raw private model reasoning in desktop timelines or receipts.

The native Company OS desktop is a projection and explanation surface. It reads ledger-backed
receipts and sanitized activity; it is not a database client and cannot become an alternate
governance authority.

## Verification

Focused core tests:

```bash
RUSTC_WRAPPER= cargo test -p company-os-core governed_intelligence --lib
```

The existing governed analytics and schema-catalog tests remain the database-level evidence for
tenant admission, approved-query immutability, read-only execution, SQL safety, and receipt
publication. Run them with the repository's reliable Cargo helper when changing those lanes.
