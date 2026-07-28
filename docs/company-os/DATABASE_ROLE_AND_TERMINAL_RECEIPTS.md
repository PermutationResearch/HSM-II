# Company OS database authority and terminal receipts

This is the security and recovery contract for migration
`20260728010000__company_ledger_roles_and_terminal_receipts.sql`.

## Role matrix

An administrator provisions the NOLOGIN capability roles outside SQLx
migrations because roles are cluster-global and transactional database restore
does not recreate them. Operators create separate NOINHERIT LOGIN principals
and grant exactly one Company OS capability role to each credential.
The runtime must never be a member of the migration-owner role.

| Capability role | Connection variable | Allowed authority | Explicitly denied |
|---|---|---|---|
| `hsm_company_migration_owner` | `HSM_COMPANY_OS_MIGRATION_DATABASE_URL` | Forward migrations, object ownership, audited restore/repair | Live request handling |
| `hsm_company_runtime` | `HSM_COMPANY_OS_DATABASE_URL` | Ordinary Company OS CRUD, append-only governance/run writes, constrained task transitions/deletion, and constrained correlation/outbox preparation | Raw correlation, outbox, break-glass, or terminal-receipt DML; terminal task fabrication/deletion; governance/run mutation or deletion; trigger disable |
| `hsm_company_executor` | `HSM_COMPANY_OS_EXECUTOR_DATABASE_URL` | Constrained begin/settle procedures over an existing prepared operation | Raw task, governance, outbox, run, correlation, break-glass, or receipt DML |
| `hsm_company_reconciler` | `HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL` | Definitive ambiguous settlement and token-revalidated break-glass procedures | Raw task, governance, evidence, token, or receipt DML |
| `hsm_company_readonly` | `HSM_COMPANY_OS_READ_ONLY_DATABASE_URL` | Company-scoped reads and receipt-chain verification | All DML and DDL |

Startup rejects missing executor, reconciliation, or read-only URLs, shared
runtime credentials, and auto-migration without a separate migration URL in
every environment. There is no single-URL compatibility mode: a runtime
connection cannot execute executor/reconciler-only procedures, so cloning it
would create a broken advertised lane rather than useful development behavior.
Every real connection validates `session_user`, assumes the one expected
capability with `SET ROLE`, rejects LOGIN principals with `INHERIT`, superuser,
create-role, create-database, replication, or bypass-RLS authority, rejects
unexpected recursive memberships, rejects LOGIN-owned public objects, and
rejects duplicate LOGIN principals across lanes. The migration LOGIN has only
the migration capability plus the three explicitly expected VCS roles. Every
membership edge is checked with its PostgreSQL 16 `admin_option`,
`inherit_option`, and `set_option`: live LOGIN edges are non-delegable,
non-inheriting, and set-role-only; the migration-owner role's three VCS edges
are the only intentional admin/inherit/set edges.

Example fresh-cluster bootstrap (run as an existing database administrator
before any repository migration; never store the passwords in this
repository). On an existing cluster, verify these exact attributes and
memberships instead of blindly recreating roles:

```sql
CREATE ROLE hsm_company_migration_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_runtime NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_executor NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_reconciler NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_readonly NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;

CREATE ROLE company_migration_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_runtime_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_executor_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_reconciler_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_readonly_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
GRANT hsm_company_migration_owner TO company_migration_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_runtime TO company_runtime_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_executor TO company_executor_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_reconciler TO company_reconciler_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_readonly TO company_readonly_login WITH INHERIT FALSE, SET TRUE;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;

-- Existing VCS migrations require these cluster-global roles. Provision them
-- before the NOSUPERUSER migration LOGIN runs any repository migration.
CREATE ROLE hsm_admin NOLOGIN BYPASSRLS;
CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD '<separate-secret>';
GRANT hsm_vcs_ledger_owner,hsm_vcs_ledger_client,hsm_vcs_broker
  TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;

CREATE EXTENSION IF NOT EXISTS vector;
```

The migration principal must not be present in the live application
environment after rollout. On a legacy installation where that LOGIN owns
public Company OS tables, sequences, views, or routines, migration pool
startup transfers those non-VCS objects to `hsm_company_migration_owner`
before SQLx runs. Startup then refuses to proceed if the LOGIN still owns a
public object. Dedicated `company_vcs_*` ownership remains with
`hsm_vcs_ledger_owner`.

## Tenant context and constrained APIs

The four live database LOGINs are global service principals, not per-tenant
identities. HTTP principal-token authentication and explicit `company_id`
checks authorize a request. The signed SQL context prevents accidental
cross-tenant mixing after the application has selected a tenant; it is not a
tenant-authorization mechanism and a global service principal can request a
context for any existing tenant.

RLS is enabled for the protected direct and indirect authority-evidence
tables. Ordinary Company OS CRUD tables retain explicit `company_id`
predicates and their existing constraints/triggers. For protected tables, a
missing or invalid tenant context yields no rows, and the supported Rust entry point is
`begin_tenant_transaction(pool, company_id)`, which calls the transaction-local
`company_set_tenant_context(uuid)`. Live callers must not use `PgPool::begin`
for protected-lane operations or issue those queries outside such a transaction.
The context signature binds tenant, authenticated `session_user`, backend PID,
and transaction ID with an owner-only database secret. Directly setting the
custom GUC cannot forge a valid policy context, and the signature expires at
the transaction boundary.
There is no live-lane RLS bypass. A worker that must scan tenants enumerates
authorized company IDs and opens one auditable tenant transaction per company;
it never disables RLS or installs a session-scoped wildcard context.

The write capabilities intentionally exposed to live lanes are:

```sql
company_runtime_transition_task_state(uuid,uuid,text,text) returns boolean
company_runtime_apply_terminal_transition(uuid,uuid,text,text) returns boolean
company_runtime_delete_unsettled_task(uuid,uuid) returns boolean
company_runtime_link_bead_to_task(uuid,text,uuid,text,text) returns table(uuid,boolean)
company_runtime_stamp_bead_completion(uuid,text,uuid,text) returns table(uuid,boolean)
company_runtime_stamp_linked_successes(uuid,uuid,uuid,text) returns integer
company_runtime_prepare_outbox(uuid,text,uuid,uuid,text,text,text,text,timestamptz) returns table(uuid,boolean)
company_executor_begin_outbox(uuid,uuid,text,text,text) returns table(uuid,boolean)
company_executor_settle_outbox(uuid,uuid,text,text,integer,text,text) returns table(text,boolean)
company_reconciler_break_glass(uuid,uuid,text,uuid,text,text,text,text) returns table(uuid,boolean)
```

The executor APIs require an existing runtime-authored operation and immutable
supporting evidence. The reconciler API revalidates the active owner/admin
principal token from the transient SHA-256 hash of the bearer secret after the
task lock is held, resolves the token ID internally, and persists only that ID.
An enumerable token UUID is not sufficient authority. Callers cannot supply
governance evidence or residual JSON, and the bearer hash must not be logged or
stored.

## Terminal receipt chain

Every governed task transition into `done` or `closed` appends one receipt under a
per-company row lock. The receipt binds the task, exact terminal run and
generation, state transition, applied close operation, preceding hash, and
sequence. Every canonical receipt column is hashed, including receipt UUID,
tenant/task/run identity, generation, state, kind, previous hash, and payload.
`created_at` alone is explicitly non-authoritative. PostgreSQL 16's built-in SHA-256 implementation computes the chain;
no extension is required.

Verify a tenant after restore or before promotion:

```sql
SELECT * FROM company_verify_terminal_receipt_chain('<company-uuid>');
```

`valid=true` proves the stored rows and head are internally consistent. Export
`company_terminal_receipt_heads` after each backup or deployment to an
immutable system outside this database. Comparing the external head detects
an offline database owner who rewrites history.

### Honest residual limitation

A database-local hash chain cannot defeat a malicious migration owner,
superuser, storage administrator, or backup operator who can rewrite every
receipt and recompute the head. The chain detects ordinary corruption and
unprivileged ledger rewriting. Strong owner-level tamper evidence exists only
when the latest `(company_id, last_sequence, last_receipt_hash)` is anchored in
an independently controlled append-only store. Until that export is deployed,
this owner-rewrite limitation is explicitly accepted and must remain visible
in security reviews.

## Rollout

1. Take a logical backup with `scripts/company_os_backup.sh` using the existing
   migration credential and record its checksum outside the database.
2. Provision and validate all five Company OS capability roles, the four live
   LOGIN principals, the distinct migration LOGIN, the required VCS roles and
   broker LOGIN, schema grants, and the `vector` extension. Do this before any
   migration is attempted.
3. Apply migrations with `hsm_console --migrate-only` or
   `hsm_company_os_migrate` and the migration URL. On a legacy installation,
   confirm that non-VCS public objects formerly owned by the migration LOGIN
   were transferred to `hsm_company_migration_owner` and that the LOGIN owns
   none afterward.
4. Start the application with `HSM_COMPANY_OS_AUTO_MIGRATE=0` and all four live
   lane URLs.
5. Exercise one non-terminal write, one trusted settlement, one reconciliation,
   and one read-only query. Verify the receipt chain and export its head.
6. Revoke the previous shared login and retain it only in the audited recovery
   vault if rollback policy requires it.

## Rollback and break-glass recovery

Migrations are forward-only. A database dump does not contain cluster-global
roles. Restore into a second freshly initialized PostgreSQL cluster, not a new
database in the source cluster. Before loading any dump, provision the exact
roles, membership options, schema privileges, VCS roles and broker LOGIN, and
required extensions in that fresh cluster.

Application rollback uses the pre-rollout backup with the pinned previous
binary that produced that schema. Stop the new binary, restore the pre-rollout
backup into the fresh cluster, verify that the new constrained procedures are
absent, and boot the previous binary against its former shared database LOGIN.
Do not point either binary at a partially migrated primary, and do not expect a
pre-rollout schema to support the new four-lane procedures.

Post-rollout disaster recovery is a separate proof. Restore a clean
post-migration backup into another fresh cluster, boot the current binary with
four distinct real LOGIN lane credentials, exercise authenticated read-only,
executor settlement/replay, and reconciler break-glass/replay HTTP paths, and
require every receipt chain plus the external head comparison to pass before
promotion. A deliberately tampered copy is a negative test only: detection
must block promotion and the invalid copy must never be the passing restore
artifact.

Break-glass recovery requires all of the following:

- a human-approved incident/change record;
- a separately authenticated migration/admin credential;
- the live runtime, executor, and reconciler stopped or fenced;
- a fresh backup and exported receipt head;
- exact SQL and before/after receipt-chain results attached to the incident;
- credential revocation or rotation after recovery.

Direct trigger disabling and direct receipt mutation are not supported
recovery actions. Restore into isolation, reconcile, verify, and promote.
