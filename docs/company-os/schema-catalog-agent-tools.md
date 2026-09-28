# Schema catalog (agent tools)

Agents get a **persisted catalog** of Postgres schemas/tables/columns with **business semantics**, plus **versioned approved analytics queries** and **schema evolution** context.

## Agent tools

| Tool | Purpose |
|------|---------|
| `company_schema_catalog` | List sources (`company_os`, optional `external`) and table counts |
| `company_schema_search` | Search tables/columns by name or business text |
| `company_schema_describe` | Full structure + semantic fields for one table |
| `company_sql_query` | Execute an exact approved `query_key` + `query_version`; typed validation, bounded results, and an immutable receipt |
| `company_schema_evolution` | Migration changelog + catalog fingerprint snapshots |

First call to `company_schema_catalog` **auto-syncs** the Company OS ledger (`public` schema).

## HTTP API (console)

- `GET/POST /api/company/companies/:id/schema-catalog/sources` — list / sync
- `GET …/schema-catalog/search?q=`
- `GET …/schema-catalog/describe?table_schema=&table_name=`
- `POST …/schema-catalog/query` — disabled compatibility endpoint; raw SQL is always refused
- `POST …/governed-analytics/query` — exact approved query version plus governed parameters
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
- Execution uses the database-enforced tenant read-only lane with bounded rows and timeout
- Typed result validation and an immutable execution receipt are required before publication

## Code

- `src/company_os/schema_catalog.rs`
- `migrations/20260525200000__schema_catalog.sql`
- `src/tools/schema_catalog_tools.rs`
