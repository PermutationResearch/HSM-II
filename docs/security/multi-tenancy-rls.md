# Multi-Tenancy via Row-Level Security

**Status:** scaffolding shipped (migration `20260520150000__rls_scaffolding.sql`),
enforcement pending application wiring.

## The current state

Per-company isolation in Company OS is **structural, not enforced**:

- Every per-tenant table has a `company_id UUID NOT NULL REFERENCES companies(id)` column
- Every handler in `src/company_os/mod.rs` accepts `company_id` from the URL path and uses it in `WHERE` clauses
- **Nothing in Postgres prevents** a buggy handler from omitting the `WHERE company_id = ...` filter

That's adequate for design partners on dedicated infra, **not** adequate for shared multi-tenant production.

## The plan

Two-phase rollout. Phase 1 is shipped; Phase 2 is the gated follow-up.

### Phase 1 — scaffolding (✅ shipped)

Migration `20260520150000__rls_scaffolding.sql`:

1. Creates `hsm_admin` Postgres role with `BYPASSRLS` for migrations / admin ops
2. Creates `app_current_company_id()` helper that reads the `app.current_company_id` GUC
3. Enables RLS on 15 per-company tables but creates policies in the `NO FORCE` state — so existing connections without the GUC keep working
4. Each table gets a policy: `USING (company_id = app_current_company_id())`

This is non-breaking. The database is **ready** to enforce isolation; nothing yet does.

### Phase 2 — turn on enforcement (pending)

Three things in order:

#### 2a. Application sets the GUC per transaction

The Rust connection acquisition must unconditionally run:

```rust
sqlx::query("SET LOCAL app.current_company_id = $1")
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
```

at the top of every transaction that touches a per-tenant table. The right place is a thin wrapper around `pool.begin()` in the Company OS handler entry path.

#### 2b. Privileged operations use `hsm_admin`

Migrations, cross-tenant analytics, and background workers that genuinely need to see multiple tenants connect as `hsm_admin` (BYPASSRLS). Everything else uses the standard application role.

#### 2c. Flip every table to `FORCE`

A follow-up migration:

```sql
ALTER TABLE tasks FORCE ROW LEVEL SECURITY;
ALTER TABLE goals FORCE ROW LEVEL SECURITY;
-- … all 15 tables
```

At this point, a missing `SET LOCAL` causes deterministic empty results instead of silent cross-tenant reads.

## Per-table coverage matrix

The migration enables RLS on these tables (anything per-company). New per-company tables added later must also be added to the list **and** the FORCE migration.

| Table | RLS enabled | Policy keyed on |
|-------|:-----------:|-----------------|
| tasks | ✅ | company_id |
| goals | ✅ | company_id |
| projects | ✅ | company_id |
| company_agents | ✅ | company_id |
| company_memory_entries | ✅ | company_id |
| governance_events | ✅ | company_id |
| spend_events | ✅ | company_id |
| agent_run_traces | ✅ | company_id |
| task_run_snapshots | ✅ | company_id |
| task_handoffs | ✅ | company_id |
| company_credentials | ✅ | company_id |
| company_eval_packs | ✅ | company_id |
| runtime_daemons | ✅ | company_id |
| dead_star_contributors | ✅ | company_id |
| dead_star_royalty_events | ✅ | company_id |

Tables intentionally **not** RLS-protected (global-state by design):

- `companies` itself (lookup table)
- `migrations` (sqlx internal)
- `agent_bindings` (operator-scoped, not company-scoped)

## Verifying enforcement works

After Phase 2c, this query from a non-admin role should return zero rows even if `tasks` has data:

```sql
RESET ROLE; -- or use the app role
SELECT count(*) FROM tasks;  -- → 0, because no GUC is set
```

And after setting the GUC:

```sql
SET LOCAL app.current_company_id = '<known-company-uuid>';
SELECT count(*) FROM tasks;  -- → only that company's tasks
```

Either result confirms enforcement. A non-zero count with no GUC set is a regression.

## What this does NOT solve

- **Connection pool segmentation.** Even with RLS, a runaway query for Company A still consumes a connection from the shared pool. For noisy-neighbor protection you also need per-tenant pool quotas (PgBouncer or app-level).
- **Cross-tenant data exfiltration via logs.** RLS doesn't prevent `tracing` from emitting another tenant's data into the same log stream. Logging needs tenant-aware redaction separately.
- **Cross-tenant LLM context leakage.** The memory retrieval and prompt-shaping code paths must also include `company_id` filters — RLS catches the Postgres read, but a model running in process can in principle see anything in its prompt. Separate audit needed.

## SOC 2 / audit posture

After Phase 2c, the audit story becomes:

> "Tenant isolation is enforced at the database layer via Postgres Row-Level Security. Application code cannot read another tenant's data even if a handler is buggy — the GUC required to unlock reads is set per-transaction and scoped to the request's `company_id`. Cross-tenant operations require a separately-credentialed `hsm_admin` role used only by migrations and named admin tooling, with every use logged via `governance_events`."

That's a defensible posture. Phase 1 alone is not.
