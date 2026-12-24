# Multi-Tenancy via Row-Level Security

**Status:** historical 2026-05 scaffolding plan; current shared-hosting posture
unproven. Migration `20260520150000__rls_scaffolding.sql` shipped, and later
tenant-bound migrations and tests exist, but this file has not been reconciled
against the full current schema and every live read/write/cache/prompt path.
Until that inventory and exact-candidate proof exist, TM-03 in the
[Company OS system threat and abuse model](company-os-threat-model.md) is the
release posture: shared multi-tenant serving remains closed.

## Current inventory (2026-12-24, migration head `20261223020000`)

The statements below come from a generated inventory, not from this plan.
`scripts/company-os-tenant-isolation-inventory.mjs` reads the live catalog
(read-only) and writes
[`config/company-os-tenant-isolation-inventory.v1.json`](../../config/company-os-tenant-isolation-inventory.v1.json):
every public table with a `company_id` column or a row-level-security policy,
its RLS state, its policies with their predicates, its owner, and the grants
held by the five database authority lanes. The generator refuses to run when
the database migration head differs from the repository head, and
`scripts/company-os-tenant-isolation-inventory.test.mjs` fails whenever a new
migration lands without a regenerated inventory, so this section cannot
silently go stale the way the 2026-05 table below did.

| Coverage class       | Tables | Meaning today                                                                            |
| -------------------- | -----: | ---------------------------------------------------------------------------------------- |
| `enforced`           |    278 | RLS enabled with a policy, including 137 with `FORCE`                                    |
| `structural_only`    |    254 | `company_id` exists, PostgreSQL enforces nothing                                         |
| `derived_scope`      |      3 | no `company_id`; scoped through a join to a company-scoped parent (bead outbox children) |
| `rls_without_policy` |      0 | would be an accidental deny-all                                                          |
| `policy_without_rls` |      0 | would be an inert policy                                                                 |

The inventory covers 535 scoped tables, read from a freshly migrated,
disposable PostgreSQL 16 database.
`company_erasure_outbox` (migration 20261013010000) is `structural_only` by
design, like `company_deletion_receipts`, because its rows must outlive the
deleted company's cascade and are drained when no tenant context exists. This inventory is historical evidence from the recorded migration
head; it must be regenerated for the integrated release candidate.

What `enforced` means now, and how it differs from the plan below:

- **The tenant context is signed, not a bare GUC.** `app_current_company_id()`
  is `SECURITY DEFINER` and returns `NULL` unless three transaction-local
  settings are present and agree: the company id, the current transaction id,
  and a SHA-256 signature over the guard secret, company id, `session_user`,
  transaction id, and backend pid. A session with no context, a stale context
  from another transaction, or a forged company id without the guard secret
  sees zero rows on every enforced table. The inventory records the SHA-256 of
  this function's definition so a change to the fail-closed path shows up as
  drift.
- **`NO FORCE` is not a gap for the lanes.** `FORCE ROW LEVEL SECURITY` only
  affects table owners. The inventory records `hsm_company_migration_owner`,
  `hsm_review_ledger_owner` and `hsm_vcs_ledger_owner` as owners. The runtime, executor, reconciler, and read-only lanes are not
  owners, and none of the five lanes has `BYPASSRLS` or superuser. The only
  bypass role in the inventory is `hsm_admin`.
- **Three declared cross-tenant policies.** `spend_events` carries a permissive
  `spend_events_global_read` policy (`USING (true)`) so analytics and
  reconciliation can read across companies; table grants decide which lanes
  may `SELECT`, and inserts stay tenant-bound
  (`migrations/20260911020000__spend_events_tenant_write_rls.sql`). The
  contract test pins every policy without a tenant predicate; adding another
  means extending that allowlist in review. The other two are
  `company_orders` and `company_business_sources`
  (`migrations/20261209010000__analytics_source_tenant_rls.sql`): the read-only
  lane is bound to its company by a restrictive policy, but the runtime lane is
  not, because some handlers set no tenant context. They count as `enforced`
  above, yet for the runtime lane only the handler's `WHERE` clause isolates
  them. `company_customer_source_records` had the same open policy, which
  cancelled the isolation added three days later;
  `migrations/20261223010000__restore_customer_source_isolation.sql` drops it.
- **The historical exceptions list is wrong now.** `agent_bindings` has a
  `NOT NULL company_id` and is `structural_only`, not operator-scoped.

The gap this inventory makes explicit: the 254 `structural_only` tables
(the 2026-05 baseline plus the tables added since) are isolated only by each
handler's `WHERE` clause. 210 of them accept `INSERT`, `UPDATE`, or `DELETE`
from at least one runtime lane, and 8 have a nullable `company_id`
(`company_command_execution_claims`, `company_command_execution_receipts`, `company_extension_kill_switches`, `company_mcp_connectors`, `company_passport_sessions`, `company_reputation_events`, `host_cli_auth_exchanges`, `human_access_events`). That, plus everything the inventory does not see, is
what TM-03 calls unproven.

### Adversarial database-layer probes

The latest isolated-schema probe at migration head `20261223020000` is recorded
in [`2026-12-24T15-16-01Z-database-layer-probe.json`](../company-os/evidence/tenant-isolation/2026-12-24T15-16-01Z-database-layer-probe.json).
It covered all 535 scoped tables in a freshly migrated database that
`scripts/company-os-tenant-isolation-probe-seed.sql` had filled with one row
for each of two companies in every table that carries `company_id`. All four
serving lanes passed: zero absent-context or forged-context leaks and zero
signed count mismatches. With signed context the runtime lane read its own rows
on 261 enforced tables and the read-only lane on 270. Seed before probing: on an
empty database every lane passes without having read a row.

With no context the runtime lane could still read 246 `structural_only` tables
and the declared open ones. The rows are synthetic, so this measures the
schema, not any installation's data.

The 2026-09-15 probe used `scripts/company-os-tenant-isolation-probe.mjs` to read every scoped table as
each of the four serving lanes under three contexts, inside rolled-back
transactions: no context, a forged signature over a real company id, and the
exact signed context the runtime installs. Result at migration head
`20260914040000` (evidence under `docs/company-os/evidence/tenant-isolation/`,
contract-tested by `scripts/company-os-tenant-isolation-probe.test.mjs`):

- **0 rows** leaked on any of the 172 enforced tables under absent or forged
  context, for `hsm_company_runtime`, `hsm_company_executor`,
  `hsm_company_reconciler`, and `hsm_company_readonly`;
- the signed context returned exactly the superuser baseline for the probed
  company on every enforced table the lane may read (the runtime lane saw rows
  on 19 of them, so the positive case is not vacuous);
- `spend_events` is readable without context by the runtime and read-only
  lanes, which is the declared analytical exception;
- the migration owner bypasses the policy on 53 `NO FORCE` tables, which is
  why FORCE still matters for that role and for nothing else;
- the gap: the runtime lane can read **110** structural-only tables without any
  tenant context (read-only lane 37, reconciler 13, executor 8).

This proves the PostgreSQL layer for the exact schema. It does not exercise
HTTP handlers, so it does not close TM-03 for the structural-only tables.

What this inventory does **not** establish, and what a shared-hosted release
still needs from the exact candidate:

- handler predicates on the 254 `structural_only` tables, and the adversarial
  forged-tenant, absent-context, wrong-role tests against every enforced table
  through the HTTP layer rather than through `psql`;
- read paths that open a transaction without installing signed context: on an
  enforced table they return empty rather than raising, which a handler can
  misreport as "no data";
- caches, logs, traces, prompts, embeddings, artifacts, exports, and provider
  copies, which are tracked separately in
  [`company-os-data-lifecycle.md`](company-os-data-lifecycle.md).

Regenerate after a migration, or check a database against the committed file:

```bash
node scripts/company-os-tenant-isolation-inventory.mjs --database-url "$HSM_COMPANY_OS_DATABASE_URL" --write config/company-os-tenant-isolation-inventory.v1.json
node scripts/company-os-tenant-isolation-inventory.mjs --database-url "$HSM_COMPANY_OS_DATABASE_URL" --check
node --test scripts/company-os-tenant-isolation-inventory.test.mjs
```

## Original 2026-05 baseline

When this plan was written, per-company isolation in Company OS was
**structural, not enforced**:

- Every per-tenant table has a `company_id UUID NOT NULL REFERENCES companies(id)` column
- Every handler in `src/company_os/mod.rs` accepts `company_id` from the URL path and uses it in `WHERE` clauses
- **Nothing in Postgres prevents** a buggy handler from omitting the `WHERE company_id = ...` filter

That baseline was adequate for design partners on dedicated infrastructure,
**not** for shared multi-tenant production. Do not infer the current schema's
coverage from this historical table.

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

| Table                    | RLS enabled | Policy keyed on |
| ------------------------ | :---------: | --------------- |
| tasks                    |     ✅      | company_id      |
| goals                    |     ✅      | company_id      |
| projects                 |     ✅      | company_id      |
| company_agents           |     ✅      | company_id      |
| company_memory_entries   |     ✅      | company_id      |
| governance_events        |     ✅      | company_id      |
| spend_events             |     ✅      | company_id      |
| agent_run_traces         |     ✅      | company_id      |
| task_run_snapshots       |     ✅      | company_id      |
| task_handoffs            |     ✅      | company_id      |
| company_credentials      |     ✅      | company_id      |
| company_eval_packs       |     ✅      | company_id      |
| runtime_daemons          |     ✅      | company_id      |
| dead_star_contributors   |     ✅      | company_id      |
| dead_star_royalty_events |     ✅      | company_id      |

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
