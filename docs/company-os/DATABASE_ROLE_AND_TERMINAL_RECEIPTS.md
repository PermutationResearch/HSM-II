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
| `hsm_company_human_exchange` | `HSM_COMPANY_OS_HUMAN_EXCHANGE_DATABASE_URL` | Device-signed principal exchange and CLI authorization: verify the device and membership, record a short-lived code intent, issue credentials only on locked one-time redemption, and append receipts | General human-access mutations, runtime CRUD, executor/reconciler operations, migration and DDL authority |
| `hsm_company_executor` | `HSM_COMPANY_OS_EXECUTOR_DATABASE_URL` | Constrained begin/settle procedures over an existing prepared operation | Raw task, governance, outbox, run, correlation, break-glass, or receipt DML |
| `hsm_company_reconciler` | `HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL` | Definitive ambiguous settlement and token-revalidated break-glass procedures | Raw task, governance, evidence, token, or receipt DML |
| `hsm_company_readonly` | `HSM_COMPANY_OS_READ_ONLY_DATABASE_URL` | Company-scoped reads and receipt-chain verification | All DML and DDL |

Startup rejects missing human-exchange, executor, reconciliation, or read-only URLs, shared
runtime credentials, and auto-migration without a separate migration URL in
every environment. There is no single-URL compatibility mode: a runtime
connection cannot execute executor/reconciler-only procedures, so cloning it
would create a broken advertised lane rather than useful development behavior.
Every real connection validates `session_user`, assumes the one expected
capability with `SET ROLE`, rejects LOGIN principals with `INHERIT`, superuser,
create-role, create-database, replication, or bypass-RLS authority, rejects
unexpected recursive memberships, rejects LOGIN-owned public objects, and
rejects duplicate LOGIN principals across lanes. The migration LOGIN has only
the migration capability plus the four explicitly expected ledger-owner roles
(three VCS, one review). Every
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
CREATE ROLE hsm_company_human_exchange NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_executor NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_reconciler NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE hsm_company_readonly NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;

CREATE ROLE company_migration_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_runtime_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_human_exchange_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_executor_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_reconciler_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
CREATE ROLE company_readonly_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '<secret>';
GRANT hsm_company_migration_owner TO company_migration_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_runtime TO company_runtime_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_human_exchange TO company_human_exchange_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_executor TO company_executor_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_reconciler TO company_reconciler_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_readonly TO company_readonly_login WITH INHERIT FALSE, SET TRUE;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;

-- Existing VCS and review-ledger migrations require these cluster-global roles.
-- Provision them before the NOSUPERUSER migration LOGIN runs any repository
-- migration: `20260803200000__review_delivery_batches.sql` creates
-- `hsm_review_ledger_owner` itself, which a NOCREATEROLE migration owner cannot
-- do. A cluster that predates role separation already has the role and never
-- surfaces this; a fresh one fails ~200 migrations in with "permission denied
-- to create role".
CREATE ROLE hsm_admin NOLOGIN BYPASSRLS;
CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_review_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD '<separate-secret>';
GRANT hsm_vcs_ledger_owner,hsm_vcs_ledger_client,hsm_vcs_broker,hsm_review_ledger_owner
  TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;

CREATE EXTENSION IF NOT EXISTS vector;
```

For an isolated proof or release lane on a cluster that already has the
capability roles, `scripts/company-os-release-lane-provision.sh` applies this
contract idempotently from the same inputs that
`config/company-os-isolated-release-lane.env` consumes: it creates the six
`company_release_*_login` principals with exactly one capability each, creates
the lane database owned by `hsm_company_migration_owner`, creates `pgcrypto`
and `vector` as the administrator (the NOSUPERUSER migration lane cannot), and
verifies every LOGIN against the startup principal check before it reports
success. It refuses `hsm_company_os` and an administrator URL that targets a
different host or port than the lane. `--dry-run` prints the plan without
connecting; `scripts/company-os-release-lane-provision.test.mjs` is its
no-database contract.

The migration principal must not be present in the live application
environment after rollout. On a legacy installation where that LOGIN owns
public Company OS tables, sequences, views, or routines, migration pool
startup transfers those non-VCS objects to `hsm_company_migration_owner`
before SQLx runs. Startup then refuses to proceed if the LOGIN still owns a
public object. Dedicated `company_vcs_*` ownership remains with
`hsm_vcs_ledger_owner`.

## Tenant context and constrained APIs

The five live database LOGINs are global service principals, not per-tenant
identities. HTTP principal-token authentication and explicit `company_id`
checks authorize a request. The signed SQL context prevents accidental
cross-tenant mixing after the application has selected a tenant; it is not a
tenant-authorization mechanism and a global service principal can request a
context for any existing tenant.

CLI authorization uses `company_cli_authorization_intents` as its durable code
state. The device-signed owner/admin approval records an intent and receipt;
the code holder redeems it once under a row lock. Redemption rechecks the live
device authorization inside `company_human_cli_session_issue`, creates the
isolated worker and hashed tokens, writes the grant receipt, and consumes the
intent in one transaction. The runtime role has no EXECUTE grant on that
issuer, and the read-only role has no SELECT grant on code hashes. Raw access
and refresh tokens exist only in the redemption response.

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

## Immutable event streams and replay caches

Business history is append-only. The task state/metadata, goal/project, agent/org, memory entry/
edge, company configuration, run lifecycle, task-run snapshot, wait-condition, workflow-frame,
run-fork, run-fork-branch, run-fork-branch-execution-intent, active-model, connector-session,
routine, routine-run, and learned-HITL-preference ledgers append a complete baseline or transition snapshot in the same
transaction as the hot projection write.
Aggregate IDs and
tenant ownership are immutable. A current read is a replay of the ordered ledger; the
corresponding projection is only a cache and may be rebuilt by the admin-only repair procedure
after drift evidence is recorded.

Replay checkpoints are append-only and are usable only when their source event is still the
aggregate head. Schema evolution is explicit in `company_event_schema_registry`: a new version
declares its predecessor family, compatibility mode, decoder, and migration/upcaster evidence.
Registering metadata does not loosen an event-table `CHECK` constraint or install decoder code.

Workflow frames use `company_replay_workflow_frame`,
`company_workflow_frame_projection_drift`, `company_record_workflow_frame_replay_checkpoint`, and
`company_rebuild_workflow_frame`. A frame-targeted rewind can be recorded only through
`company_workflow_frame_bind_successor`, which binds a terminal checkpointed source frame to an
exact distinct successor run/frame and stores a digest plus governance receipt. This is lineage
evidence, not workspace restoration or scheduling; those remain responsibilities of the VCS broker
and canonical worker runtime.

Run-fork projections use `company_replay_run_fork` and
`company_replay_run_fork_branch`; `company_run_fork_projection_drift` reports cache drift and
`company_rebuild_run_fork` / `company_rebuild_run_fork_branch` repair only from the immutable
head. Dispatch intents use `company_replay_run_fork_branch_execution_intent`,
`company_run_fork_execution_intent_projection_drift`, and
`company_rebuild_run_fork_branch_execution_intent`. The shared checkpoint routine
`company_record_run_fork_replay_checkpoint` accepts all three fork aggregate kinds. The
`company_os_run_fork_branch_execution_intents` row remains a recoverable state-machine cache;
its complete transitions live in `company_run_fork_branch_execution_intent_events`.
The active model uses `company_replay_active_model`, `company_active_model_projection_drift`, and
`company_rebuild_active_model`; each adoption is a complete snapshot in
`company_active_model_events`, while `company_active_model` remains only the current cache.
Routine definitions and routine runs use `company_replay_routine`/
`company_replay_routine_run`, drift and checkpoint helpers, and the shared repair/export routers.
Routine `secrets` never enter the ledger: snapshots retain only a deterministic SHA-256 digest,
and routine repair preserves the live secret projection or fails closed when it is missing. Run
environment and receipt JSON is recursively redacted with idempotent digest markers before replay.

This contract does not silently classify every operational table as an aggregate. The current
immutable boundary includes the DRI/squad organization graph and the provider/tool, scheduler,
trigger-subscription, review-annotation, connector-session, routine, routine-run, principal-token,
and delegation streams; tool-cycle sequence heads
remain backed by the private encrypted journal plus structural replay/repair rather than a second
public ciphertext ledger. Authority history stores token fingerprints/presence rather than bearer
hashes and recursively redacts delegation metadata. Active lifecycle transitions append a new
snapshot; revoked/expired rows are terminal and cannot be rewritten outside admin replay repair.
Display names remain refreshable from their immutable registry IDs so a legitimate registry rename
does not strand a credential. The token `rotated_from` foreign-key cascade may clear the live
pointer when a physically deleted parent is removed, but the preceding event's `from_snapshot`
retains the lineage evidence and drift reports this as `in_sync_lineage_parent_deleted`.
Connector-account/OAuth rows now have credential-safe immutable lifecycle streams: secret bytes
remain in encrypted escrow, while history stores only safe fields and digest/presence evidence.
Shared-thread session
participants/state, channel membership, context-
policy rows, task queue/SLA/human-gate/context-note state, and the remaining non-secret task
relationship/lineage/provenance/step-policy context now have complete replayable history, while
their existing authorization/admission/resolution paths remain the decision authority.
Connector sessions are included because they contain routing/context state but
not credential-bearing account or OAuth fields. `run_execution_events` remains an append-only trace,
not a substitute for the run lifecycle stream. Independent retention and production VCS/worker
scheduling remain outside PostgreSQL.

For independent tamper evidence, export the deterministic v1 stream-head payload:

```sql
SELECT company_export_event_stream_head('<company-uuid>', 'run', '<run-uuid>');
```

An admin can record an externally retained attestation with
`company_record_event_stream_anchor`, and readers can compare it with
`company_verify_event_stream_anchor`. The external namespace, reference, receipt, and proof are
stored explicitly and anchor rows are append-only. PostgreSQL cannot provide the independent
retention boundary itself: the export must be copied to a separately controlled append-only
service or offline store. Tenant erasure cascades local history and local anchor metadata, so an
external retention policy must define whether and how erased-tenant attestations remain available.

The previously verified focused PostgreSQL regression bundle executed 112 scenarios across 31
immutable-lane binaries, including task metadata/operational state, goals/projects, agents/org,
memory, company configuration, run lifecycle, snapshots, wait conditions, workflow frames,
forks/intents, active models, tool-cycle heads, tool executions, scheduler liveness, review
annotations, connector sessions, routines/routine-runs, and projection repair/checkpoints. The
task-context target adds 2 passed scenarios; selected earlier lanes were rerun after its shared
router extension. The repository library check passes; the broader mutable operational domains
above are intentionally not represented as complete event sourcing, and this is not a full
repository test-suite claim.

## Rollout

1. Take a logical backup with `scripts/company_os_backup.sh` using the existing
   migration credential and record its checksum outside the database.
2. Provision and validate all six Company OS capability roles, the five live
   LOGIN principals, the distinct migration LOGIN, the required VCS roles and
   broker LOGIN, schema grants, and the `vector` extension. Do this before any
   migration is attempted.
3. Apply migrations with `hsm_console --migrate-only` or
   `hsm_company_os_migrate` and the migration URL. On a legacy installation,
   confirm that non-VCS public objects formerly owned by the migration LOGIN
   were transferred to `hsm_company_migration_owner` and that the LOGIN owns
   none afterward.
4. Start the application with `HSM_COMPANY_OS_AUTO_MIGRATE=0` and all five live
   lane URLs.
5. Exercise one non-terminal write, one device-signed principal exchange, one
   trusted settlement, one reconciliation, and one read-only query. Verify the
   receipt chain and export its head.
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
pre-rollout schema to support the new role-separated procedures.

Post-rollout disaster recovery is a separate proof. Restore a clean
post-migration backup into another fresh cluster, boot the current binary with
five distinct real LOGIN lane credentials, exercise authenticated human exchange, read-only,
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
