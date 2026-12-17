# Schema catalog (agent tools)

Agents get a **persisted catalog** of Postgres schemas/tables/columns with **business semantics**, plus **versioned approved analytics queries** and **schema evolution** context.

## Agent tools

| Tool                             | Purpose                                                                                                                                                               |
| -------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `company_schema_catalog`         | List sources (`company_os`, optional `external`) and table counts                                                                                                     |
| `company_schema_search`          | Search tables/columns by name or business text                                                                                                                        |
| `company_schema_describe`        | Full structure + semantic fields for one table                                                                                                                        |
| `company_analytics_compile`      | Compile a typed JSON or GraphQL recorded-order/property question through authenticated HTTP admission and register/retrieve its draft; separate human review required |
| `company_analytics_contract_get` | Read pinned semantic meaning and review requirements for an exact compiled version, without expected answers                                                          |
| `company_sql_query`              | Execute an exact approved version and exact instance certificate; lossless decimal validation, bounded results and an immutable receipt                               |
| `company_schema_evolution`       | Migration changelog + catalog fingerprint snapshots                                                                                                                   |

First call to `company_schema_catalog` **auto-syncs** the Company OS ledger (`public` schema).

The Governed Analytics deployment profile exposes `company_analytics_compile`
`company_analytics_contract_get`, `company_sql_query` and session-scoped
`recall_tool_output`. The compile tool is a database mutation that authors a
proposal: its registry metadata retains mutation policy, `database:write`
permission and pinned evidence. It exposes no approval operation and executes no
analytical query. Its model schema is closed to `source_id`, the typed `query`,
and an optional `company_id` resolved using the existing Company OS scope defaults.
Only source/query enter the HTTP body; the server derives company authority from
the admitted principal. Structured HTTP refusal details are returned to the agent. Successful compilation
returns a compact reference and bindings, without SQL; read the exact meaning with
the contract tool. Spill previews remain recoverable through digest-checked,
pinned recall pages. AgentChat also requires an explicit sealed-policy allow for
all four tools, including recall; profile visibility alone grants no authority.
The separate `openrouter-gateway-v1` credential boundary is
unsupported for this profile until its capability configuration is reviewed.

The [GraphQL frontend](./GOVERNED_GRAPHQL_COMPILER.md) accepts a strict query
envelope in the same `query` field. After authenticated admission, it lowers into
the existing closed domain types before reporting-policy checks and SQL compilation. It introduces no execution or
approval tool. The complete answer/measurements selection is required so
projection cannot omit documentary refusals or limitations.

[Bound property queries](./RETAINED_PROPERTY_EVIDENCE.md) additionally require
retained document bytes and an explicit snapshot freshness mode. The same tool
accepts their typed model or the `boundPropertyEvidence` GraphQL root. Byte
integrity is distinct from the asserted business facts and human certification.

## HTTP API (console)

- `GET/POST /api/company/companies/:id/schema-catalog/sources` — list / sync
- `GET …/schema-catalog/search?q=`
- `GET …/schema-catalog/describe?table_schema=&table_name=`
- `POST …/schema-catalog/query` — disabled compatibility endpoint; raw SQL is always refused
- `POST …/governed-analytics/compile` — authenticated recorded-order or property-evidence question to a registered draft
- `POST …/governed-analytics/queries/:query_key/versions/:query_version/review` — device-authorized owner/admin human review of an exact version
- `GET …/governed-analytics/queries/:query_key/versions/:query_version/contract` — pinned meaning metadata without gold
- `POST …/governed-analytics/certifications` — human exact-instance source reconciliation review
- `POST …/governed-analytics/certifications/:certificate_id/deprecate` — human withdrawal
- `POST …/governed-analytics/query` — exact approved query version, parameters and certificate
- `GET …/schema-catalog/evolution`

### Sync external DB (preview, not stored URL)

```json
POST …/schema-catalog/sources
{
  "database_url": "postgres://…",
  "source_name": "warehouse",
  "include_schemas": ["public"]
}
```

External sources are cataloged for search/describe. Agent-facing arbitrary SQL is not supported.

The [property evidence compiler](./PROPERTY_EVIDENCE_COMPILER.md) accepts a closed
`company_os.property_evidence.v1` question bound to an exact immutable source
snapshot and building. It reuses these same routes, tools and human governance
checks, with whole-answer reconciliation and explicit missing-evidence/current-state
refusals. Source observations remain explicitly asserted; human review does not
verify retained source bytes.
The expanded adapter passed 29 Rust tests and 29 HTTP cases on each of fresh
and upgraded databases, including the private five-question Enticy replay.

The [governed compiler prototype](./GOVERNED_COMPILER_PROTOTYPE.md) now has a
runtime adapter for authenticated draft registration, human review and exact
approved-query execution. It derives company scope from admission, validates
source ownership and requires company-wide entity/use policies for the
server-owned `external_report` purpose. Compilation grants no approval.
V3 passed 19 Rust and 19 PostgreSQL compiler tests, strict compiler Clippy and
rustdoc, and all 22 HTTP cases on both fresh and upgraded databases using one
verified executable. See the prototype's verification section
and [isolated HTTP runner](../../scripts/company-os-governed-analytics-http-test.sh).

## Semantic metadata

Per table: `business_name`, `description`, `domain_role` (finance / operations / …).

Per column: `business_description`, `semantic_tags`, `is_likely_pii`.

Operators can extend semantics later via API (future) or `context_map` memory artifacts.

## Evolution

1. **`schema_migration_changelog`** — ingested from repo `migrations/*.sql` (version, title, summary).
2. **`schema_catalog_snapshots`** — fingerprint when table/column set changes after sync.

Use `company_schema_evolution` before proposing a new approved query version that depends on new columns.

## Safeguards (`company_sql_query`)

- Raw SQL is refused in every deployment profile
- The request names an exact approved query key and positive version
- SQL digest and parameter contracts are checked against the immutable registry definition
- Execution uses the read-only lane with bounded rows and timeout. On the three source tables (`company_orders`, `company_customer_source_records`, `company_business_sources`) PostgreSQL itself returns only the caller's company's rows, even to an approved query with no company predicate (`scripts/company-os-analytics-source-rls.test.sh`). On 2026-12-09, 111 other tables that carry `company_id` and that the read-only lane may read had no row-level security: there, isolation rests on the approved SQL's own predicate. A failed query returns a fixed message and the `analytics_query_failed` code; the database's error text stays in the server log
- Typed result validation and an immutable execution receipt are required before publication
- Compiler-owned definitions are recompiled and compared with their immutable registry version, typed semantic manifest and digest
- Compiled results require human meaning approval and exact-instance reconciliation certification, checked again before publication
- Exact decimal-string comparisons refuse mismatches without returning gold answers
- Compiled execution defaults to 500 groups; an explicit limit other than 500 is refused
- Applicable `external_report` policies are checked before compiled execution and again before receipt publication; exact-purpose/wildcard deny overrides allow, and required missing allows refuse
- Compilation/review use authenticated admission and governance receipts; review requires a device-authorized owner/admin human

The current data policy registry is company-wide by entity kind and purpose.
It does not provide principal-specific source, field or metric grants. Persistent
quality monitoring and verified retained source bytes remain future work. Current
source reconciliation retains explicitly acknowledged asserted evidence and requires
independent typed measurements; a resolved event alone is insufficient.

## Code

- `src/company_os/schema_catalog.rs`
- `migrations/20260525200000__schema_catalog.sql`
- `src/tools/schema_catalog_tools.rs`
- `src/company_os/governed_analytics.rs`
- `src/company_os/governed_analytics/compiled.rs`
- `src/company_os/governed_analytics/policy.rs`
- `crates/company-os-governed-compiler/`
