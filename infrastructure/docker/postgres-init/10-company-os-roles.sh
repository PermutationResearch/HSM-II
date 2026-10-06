#!/usr/bin/env bash
# Company OS role-lane bootstrap.
#
# Runs as a cluster superuser, before any repository migration. Roles are
# cluster-global and a transactional restore does not recreate them, which is
# why they are provisioned here instead of by a SQLx migration — see
# docs/company-os/DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md, which this script
# implements verbatim.
#
# Two ways to run it, both idempotent:
#   * set COMPANY_OS_SUPERUSER_URL — a one-shot against any reachable cluster,
#     including a managed Postgres you did not start yourself
#   * drop it in /docker-entrypoint-initdb.d — the official Postgres entrypoint
#     runs it at first init over the local socket using POSTGRES_USER/DB
#
# Every lane gets its own NOINHERIT LOGIN holding exactly one capability role
# with INHERIT FALSE / SET TRUE, so a connection has to ask for its authority and
# can never inherit another lane's. Startup validates all of this and refuses to
# run if a lane is missing, shares credentials, or carries unexpected membership.
#
# Passwords arrive as environment variables generated per install. There is no
# default and no fallback: an unset password fails the cluster init loudly rather
# than provisioning a guessable lane.
set -euo pipefail

for var in \
  COMPANY_OS_MIGRATION_PASSWORD \
  COMPANY_OS_RUNTIME_PASSWORD \
  COMPANY_OS_EXECUTOR_PASSWORD \
  COMPANY_OS_RECONCILER_PASSWORD \
  COMPANY_OS_READONLY_PASSWORD \
  COMPANY_OS_HUMAN_EXCHANGE_PASSWORD \
  COMPANY_OS_VCS_BROKER_PASSWORD; do
  if [[ -z "${!var:-}" ]]; then
    echo "company-os-roles: $var is required (install.sh generates one per install)" >&2
    exit 1
  fi
done

if [[ -n "${COMPANY_OS_SUPERUSER_URL:-}" ]]; then
  target=("$COMPANY_OS_SUPERUSER_URL")
elif [[ -n "${POSTGRES_USER:-}" && -n "${POSTGRES_DB:-}" ]]; then
  target=(--username "$POSTGRES_USER" --dbname "$POSTGRES_DB")
else
  echo "company-os-roles: set COMPANY_OS_SUPERUSER_URL, or run under the Postgres entrypoint" >&2
  exit 1
fi

# Wait for the cluster: as a one-shot service this can start before Postgres is
# accepting connections even behind a healthcheck-gated dependency.
for attempt in $(seq 1 60); do
  if psql "${target[@]}" -tAc 'SELECT 1' >/dev/null 2>&1; then
    break
  fi
  if [[ "$attempt" == 60 ]]; then
    echo "company-os-roles: database unreachable after 60 attempts" >&2
    exit 1
  fi
  sleep 1
done

psql -v ON_ERROR_STOP=1 \
  "${target[@]}" \
  -v migration_pw="$COMPANY_OS_MIGRATION_PASSWORD" \
  -v runtime_pw="$COMPANY_OS_RUNTIME_PASSWORD" \
  -v executor_pw="$COMPANY_OS_EXECUTOR_PASSWORD" \
  -v reconciler_pw="$COMPANY_OS_RECONCILER_PASSWORD" \
  -v readonly_pw="$COMPANY_OS_READONLY_PASSWORD" \
  -v human_exchange_pw="$COMPANY_OS_HUMAN_EXCHANGE_PASSWORD" \
  -v vcs_broker_pw="$COMPANY_OS_VCS_BROKER_PASSWORD" <<'SQL'

-- SECURITY DEFINER functions must never resolve attacker-created objects from
-- the ambient public schema. PostgreSQL 15+ creates databases this way by
-- default, but restored/upgraded/managed clusters can retain the older PUBLIC
-- CREATE grant. Make the invariant explicit on every bootstrap run.
REVOKE CREATE ON SCHEMA public FROM PUBLIC;

-- Capability roles. NOLOGIN: authority is assumed with SET ROLE, never connected to.
DO $bootstrap$
DECLARE
  capability_role text;
BEGIN
  FOREACH capability_role IN ARRAY ARRAY[
    'hsm_company_migration_owner',
    'hsm_company_runtime',
    'hsm_company_executor',
    'hsm_company_reconciler',
    'hsm_company_readonly',
    'hsm_company_human_exchange'
  ] LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = capability_role) THEN
      EXECUTE format(
        'CREATE ROLE %I NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS',
        capability_role
      );
    END IF;
  END LOOP;
END
$bootstrap$;

-- Live LOGIN principals. `format(%L)` quotes the generated password; the value
-- never reaches the server as anything but a literal.
SELECT format(
  'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD %L',
  'company_migration_login', :'migration_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'company_migration_login')
\gexec

SELECT format(
  'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD %L',
  'company_runtime_login', :'runtime_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'company_runtime_login')
\gexec

SELECT format(
  'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD %L',
  'company_executor_login', :'executor_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'company_executor_login')
\gexec

SELECT format(
  'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD %L',
  'company_reconciler_login', :'reconciler_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'company_reconciler_login')
\gexec

SELECT format(
  'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD %L',
  'company_readonly_login', :'readonly_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'company_readonly_login')
\gexec

SELECT format(
  'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD %L',
  'company_human_exchange_login', :'human_exchange_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'company_human_exchange_login')
\gexec

-- One capability per LOGIN, non-delegable and non-inheriting.
GRANT hsm_company_migration_owner TO company_migration_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_runtime         TO company_runtime_login    WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_executor        TO company_executor_login   WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_reconciler      TO company_reconciler_login WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_readonly        TO company_readonly_login   WITH INHERIT FALSE, SET TRUE;
GRANT hsm_company_human_exchange TO company_human_exchange_login WITH INHERIT FALSE, SET TRUE;

-- The migration owner is NOSUPERUSER, so it needs schema authority explicitly.
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;

-- Ledger-owner roles that repository migrations reference but, being
-- NOSUPERUSER and NOCREATEROLE, cannot create for themselves. Without these the
-- schema applies for ~200 migrations and then dies on "permission denied to
-- create role" — `hsm_review_ledger_owner` is the one that bites, because a
-- cluster that predates role separation already has it and never notices.
DO $ledger$
DECLARE
  ledger_role text;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
    CREATE ROLE hsm_admin NOLOGIN BYPASSRLS;
  END IF;
  FOREACH ledger_role IN ARRAY ARRAY[
    'hsm_vcs_ledger_owner',
    'hsm_vcs_ledger_client',
    'hsm_vcs_broker',
    'hsm_review_ledger_owner'
  ] LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = ledger_role) THEN
      EXECUTE format(
        'CREATE ROLE %I NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT',
        ledger_role
      );
    END IF;
  END LOOP;
END
$ledger$;

SELECT format(
  'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD %L',
  'hsm_vcs_broker_login', :'vcs_broker_pw')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_vcs_broker_login')
\gexec

-- These four edges plus the LOGIN edge above are the migration owner's entire
-- membership set. Startup compares it exactly (crates/company-os-core/src/
-- database.rs) and refuses to connect on any difference, in either direction.
GRANT hsm_vcs_ledger_owner, hsm_vcs_ledger_client, hsm_vcs_broker, hsm_review_ledger_owner
  TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;

-- pgvector is not a trusted extension, so the NOSUPERUSER migration owner
-- cannot install it. The memory substrate migration declares vector(768)
-- columns and an ivfflat index, so a cluster without this dies mid-migration.
CREATE EXTENSION IF NOT EXISTS vector;
SQL

echo "company-os-roles: six Company OS lanes, VCS ledger roles, and pgvector provisioned"
