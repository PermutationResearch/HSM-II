# Schema catalog (agent tools)

Agents get a **persisted catalog** of Postgres schemas/tables/columns with **business semantics**, plus **safe read-only SQL** and **schema evolution** context.

## Agent tools

| Tool | Purpose |
|------|---------|
| `company_schema_catalog` | List sources (`company_os`, optional `external`) and table counts |
| `company_schema_search` | Search tables/columns by name or business text |
| `company_schema_describe` | Full structure + semantic fields for one table |
| `company_sql_query` | `SELECT` / `WITH` / `EXPLAIN` only; auto-`LIMIT`, 30s timeout |
| `company_schema_evolution` | Migration changelog + catalog fingerprint snapshots |

First call to `company_schema_catalog` **auto-syncs** the Company OS ledger (`public` schema).

## HTTP API (console)

- `GET/POST /api/company/companies/:id/schema-catalog/sources` — list / sync
- `GET …/schema-catalog/search?q=`
- `GET …/schema-catalog/describe?table_schema=&table_name=`
- `POST …/schema-catalog/query` — `{ "sql": "SELECT …", "limit": 100 }`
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

External sources are cataloged for search/describe; inline SQL is **company_os only** today.

## Semantic metadata

Per table: `business_name`, `description`, `domain_role` (finance / operations / …).

Per column: `business_description`, `semantic_tags`, `is_likely_pii`.

Operators can extend semantics later via API (future) or `context_map` memory artifacts.

## Evolution

1. **`schema_migration_changelog`** — ingested from repo `migrations/*.sql` (version, title, summary).
2. **`schema_catalog_snapshots`** — fingerprint when table/column set changes after sync.

Use `company_schema_evolution` before writing queries that depend on new columns.

## Safeguards (`company_sql_query`)

- Single statement; no `;` batches
- Only `SELECT` / `WITH` / `EXPLAIN`
- Blocks `INSERT`, `UPDATE`, `DELETE`, DDL, etc.
- Default `LIMIT 100` (max 500)
- 30s query timeout

## Code

- `src/company_os/schema_catalog.rs`
- `migrations/20260525200000__schema_catalog.sql`
- `src/tools/schema_catalog_tools.rs`
