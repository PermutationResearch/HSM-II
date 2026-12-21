#!/usr/bin/env bash
# This CI job owns a fresh pgvector service. All three tests apply the
# handbook migrations themselves. Keep the rollback test on a separate copy
# so its open transaction cannot block race tests from cloning.
set -euo pipefail
export LC_ALL=C
: "${GITHUB_ENV:?requires a job environment file}"
export PGHOST=127.0.0.1 PGPORT="${PGPORT:-5432}" PGUSER=hsm PGPASSWORD=hsm
psql_job() { psql -Xq -v ON_ERROR_STOP=1 -d "$1"; }

psql_job hsm_ci <<'SQL'
CREATE ROLE hsm_admin NOLOGIN BYPASSRLS;
CREATE ROLE hsm_company_migration_owner NOLOGIN;
CREATE ROLE hsm_company_runtime NOLOGIN;
CREATE ROLE hsm_company_executor NOLOGIN;
CREATE ROLE hsm_company_reconciler NOLOGIN;
CREATE ROLE hsm_company_readonly NOLOGIN;
CREATE ROLE hsm_review_ledger_owner NOLOGIN NOINHERIT;
CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOINHERIT;
CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOINHERIT;
CREATE ROLE hsm_vcs_broker NOLOGIN NOINHERIT;
CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT CONNECTION LIMIT 4 PASSWORD NULL;
GRANT hsm_review_ledger_owner, hsm_vcs_ledger_owner, hsm_vcs_ledger_client, hsm_vcs_broker
    TO hsm_company_migration_owner WITH ADMIN OPTION;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH INHERIT FALSE, SET TRUE;
CREATE DATABASE handbook_race_test OWNER hsm_company_migration_owner;
SQL

{
  echo 'CREATE EXTENSION vector; CREATE EXTENSION pgcrypto;'
  echo 'GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner, hsm_review_ledger_owner;'
  echo 'SET ROLE hsm_company_migration_owner;'
  for migration in migrations/*.sql; do
    [[ "$migration" < migrations/20260909010000 ]] || break
    printf 'BEGIN;\n'
    cat "$migration"
    printf '\nCOMMIT;\n'
  done
} | psql_job handbook_race_test
echo 'CREATE DATABASE handbook_proposals_test TEMPLATE handbook_race_test;' | psql_job hsm_ci

{
  echo "HSM_HANDBOOK_RACE_DATABASE_URL=postgresql://hsm:hsm@127.0.0.1:$PGPORT/handbook_race_test"
  echo "HSM_HANDBOOK_TEST_DATABASE_URL=postgresql://hsm:hsm@127.0.0.1:$PGPORT/handbook_proposals_test"
} >> "$GITHUB_ENV"
