# Safe local PostgreSQL diagnostics

Prefer the Company OS health and API surfaces before opening a database
session:

```bash
curl -fsS http://127.0.0.1:3847/api/company/health
```

Direct PostgreSQL is a diagnostic lane, not an alternate Company OS effect or
settlement path. Do not write task, memory, receipt, policy, identity, or
ledger state with `psql`.

## Connect without literal credentials

Use the operator-configured local database URL or a PostgreSQL service entry.
Do not paste a credential into documentation, chat, shell history, or logs.
Force a read-only transaction and a bounded statement timeout:

```bash
PGOPTIONS='-c default_transaction_read_only=on -c statement_timeout=5000' \
  psql -X --no-psqlrc "$HSM_COMPANY_OS_DATABASE_URL"
```

Inside the session, start with identity and connection evidence:

```sql
BEGIN READ ONLY;
SELECT current_database(), current_user, inet_server_addr(), inet_server_port();
SELECT version();
COMMIT;
```

For schema inspection, query `information_schema` or `pg_catalog` in the same
read-only transaction. Use exact tenant/company filters for business tables;
an unscoped sample can mix tenants and create misleading evidence.

## Failure handling

- Connection refused: verify the selected local host/port and service state.
- Authentication failure: verify the configured role; do not substitute a
  broader role.
- Permission denied: preserve the error and use the owning API or request the
  exact missing diagnostic authority.
- Timeout: narrow the query or inspect the plan; do not remove the timeout as
  the first response.
- Disk pressure: measure and escalate. Do not delete PostgreSQL or Cargo data
  to manufacture recovery.

Production and break-glass work must follow
[`DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md`](./DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md).
Read-only local diagnosis is not release, recovery, or settlement evidence by
itself.
