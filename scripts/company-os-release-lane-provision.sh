#!/usr/bin/env bash
# Provision the six-role isolated Company OS release lane on an EXISTING
# PostgreSQL cluster, from the same operator inputs that
# config/company-os-isolated-release-lane.env consumes.
#
# Why this exists: the 2026-08-30 proof-lane rebuild lost its role bootstrap
# with a wiped scratchpad (hsm-6j5k), and the lane recipe (hsm-fzy0) declares
# URLs for six LOGIN principals it does not create. This script is the durable,
# idempotent bootstrap for those principals and the lane database, applying the
# contract in docs/company-os/DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md.
#
# Usage:
#   HSM_RELEASE_LANE_ADMIN_URL=postgresql://<admin>:<password>@127.0.0.1:5432/postgres \
#   HSM_RELEASE_LANE_HOST=127.0.0.1 \
#   HSM_RELEASE_LANE_PORT=5432 \
#   HSM_RELEASE_LANE_DATABASE=hsm_company_os_release_lane \
#   HSM_RELEASE_LANE_RUNTIME_PASSWORD_URLENCODED=... \
#   HSM_RELEASE_LANE_MIGRATION_PASSWORD_URLENCODED=... \
#   HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED=... \
#   HSM_RELEASE_LANE_RECONCILIATION_PASSWORD_URLENCODED=... \
#   HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED=... \
#   HSM_RELEASE_LANE_HUMAN_EXCHANGE_PASSWORD_URLENCODED=... \
#   bash scripts/company-os-release-lane-provision.sh [--dry-run]
#
# The administrator connection needs CREATEROLE and CREATEDB (or superuser);
# it is used only here and never exported into the lane. It must target the
# same host and port as the lane URLs will, so the principals are created on
# the cluster the lane actually connects to.
#
# What it does, idempotently:
#   - refuses the operating database hsm_company_os
#   - refuses an admin URL whose host:port differs from the lane host:port
#   - requires the cluster-global capability roles to exist already and be safe;
#     it never creates or alters them (an administrator provisions those once)
#   - creates the six NOINHERIT LOGIN principals the recipe names, or resets
#     their passwords, each with NOSUPERUSER NOCREATEDB NOCREATEROLE
#     NOREPLICATION NOBYPASSRLS
#   - grants exactly one capability role to each LOGIN WITH INHERIT FALSE, SET TRUE
#   - creates the lane database owned by hsm_company_migration_owner
#   - creates the pgcrypto and vector extensions as the administrator, because
#     the NOSUPERUSER migration lane cannot ("permission denied to create
#     extension pgcrypto" is the wall a fresh lane hits otherwise)
#   - grants USAGE, CREATE on schema public to the migration and ledger owners
#   - verifies every LOGIN against the startup principal contract
#
# --dry-run prints the statement plan with secrets masked and connects nowhere.
# Nothing here prints a password. Runs under macOS /bin/bash 3.2.
set -euo pipefail

DRY_RUN=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) DRY_RUN=1 ;;
    -h|--help)
      sed -n '2,46p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "company-os release-lane provision: unknown argument ${arg}" >&2
      exit 2
      ;;
  esac
done

fail() {
  echo "company-os release-lane provision: $1" >&2
  exit 1
}

# ── Inputs, validated with the recipe's own patterns ─────────────────────────
HSM_RELEASE_LANE_HOST="${HSM_RELEASE_LANE_HOST:-127.0.0.1}"
HSM_RELEASE_LANE_PORT="${HSM_RELEASE_LANE_PORT:-55432}"
HSM_RELEASE_LANE_DATABASE="${HSM_RELEASE_LANE_DATABASE:-hsm_company_os_release_lane}"

target_host_pattern='^[A-Za-z0-9.-]+$'
target_database_pattern='^[A-Za-z_][A-Za-z0-9_]*$'
encoded_password_pattern='^([A-Za-z0-9._~+-]|%[0-9A-Fa-f]{2})+$'

[[ "$HSM_RELEASE_LANE_HOST" =~ $target_host_pattern ]] \
  || fail "HSM_RELEASE_LANE_HOST must be an explicit hostname or IPv4 address"
if [[ ! "$HSM_RELEASE_LANE_PORT" =~ ^[1-9][0-9]{0,4}$ ]] || (( 10#${HSM_RELEASE_LANE_PORT} > 65535 )); then
  fail "HSM_RELEASE_LANE_PORT must be an explicit port in 1-65535"
fi
[[ "$HSM_RELEASE_LANE_DATABASE" =~ $target_database_pattern ]] \
  || fail "HSM_RELEASE_LANE_DATABASE must be an explicit PostgreSQL database identifier"
[[ "$HSM_RELEASE_LANE_DATABASE" != "hsm_company_os" ]] \
  || fail "refusing the operating database hsm_company_os"

ADMIN_URL="${HSM_RELEASE_LANE_ADMIN_URL:-}"
[[ -n "$ADMIN_URL" ]] || fail "HSM_RELEASE_LANE_ADMIN_URL is required (an administrator postgresql:// URL with an explicit host, port, and database)"
admin_url_pattern='^postgres(ql)?://([^@/?#]*@)?([^:/?#]+):([1-9][0-9]{0,4})/([A-Za-z_][A-Za-z0-9_]*)(\?.*)?$'
[[ "$ADMIN_URL" =~ $admin_url_pattern ]] \
  || fail "HSM_RELEASE_LANE_ADMIN_URL must be a well-formed postgresql://login:password@host:port/database URL with an explicit port"
admin_host="${BASH_REMATCH[3]}"
admin_port="${BASH_REMATCH[4]}"
admin_query="${BASH_REMATCH[6]}"
if [[ "$admin_host" != "$HSM_RELEASE_LANE_HOST" || "$admin_port" != "$HSM_RELEASE_LANE_PORT" ]]; then
  fail "HSM_RELEASE_LANE_ADMIN_URL targets ${admin_host}:${admin_port} but the lane is ${HSM_RELEASE_LANE_HOST}:${HSM_RELEASE_LANE_PORT}; principals must be created on the cluster the lane connects to"
fi
admin_base="${ADMIN_URL%%\?*}"
admin_base="${admin_base%/*}"
lane_admin_url="${admin_base}/${HSM_RELEASE_LANE_DATABASE}${admin_query}"

urldecode() {
  local encoded="$1"
  printf '%b' "${encoded//%/\\x}"
}

# Lane -> capability role, LOGIN principal (names fixed by the recipe), and
# password input. Case tables rather than associative arrays: macOS /bin/bash
# is 3.2 and the contract test runs the script under it.
LANES="runtime migration executor reconciliation read_only human_exchange"
capability_for() {
  case "$1" in
    runtime) echo hsm_company_runtime ;;
    migration) echo hsm_company_migration_owner ;;
    executor) echo hsm_company_executor ;;
    reconciliation) echo hsm_company_reconciler ;;
    read_only) echo hsm_company_readonly ;;
    human_exchange) echo hsm_company_human_exchange ;;
  esac
}
login_for() {
  case "$1" in
    runtime) echo company_release_runtime_login ;;
    migration) echo company_release_migration_login ;;
    executor) echo company_release_executor_login ;;
    reconciliation) echo company_release_reconciliation_login ;;
    read_only) echo company_release_readonly_login ;;
    human_exchange) echo company_release_human_exchange_login ;;
  esac
}
password_var_for() {
  case "$1" in
    runtime) echo HSM_RELEASE_LANE_RUNTIME_PASSWORD_URLENCODED ;;
    migration) echo HSM_RELEASE_LANE_MIGRATION_PASSWORD_URLENCODED ;;
    executor) echo HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED ;;
    reconciliation) echo HSM_RELEASE_LANE_RECONCILIATION_PASSWORD_URLENCODED ;;
    read_only) echo HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED ;;
    human_exchange) echo HSM_RELEASE_LANE_HUMAN_EXCHANGE_PASSWORD_URLENCODED ;;
  esac
}
encoded_password_for() {
  local var
  var="$(password_var_for "$1")"
  printf '%s' "${!var:-}"
}

for lane in $LANES; do
  var="$(password_var_for "$lane")"
  value="$(encoded_password_for "$lane")"
  [[ -n "$value" ]] || fail "all six URL-encoded password inputs are required; missing ${var}"
  [[ "$value" =~ $encoded_password_pattern ]] \
    || fail "${var} must be URL-encoded and contain no raw URL delimiters"
done

NOAUTH="NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS"

# ── Plan ─────────────────────────────────────────────────────────────────────
echo "release lane target: ${HSM_RELEASE_LANE_HOST}:${HSM_RELEASE_LANE_PORT}/${HSM_RELEASE_LANE_DATABASE}"
echo "plan:"
echo "  require capability roles: hsm_company_migration_owner hsm_company_runtime hsm_company_executor hsm_company_reconciler hsm_company_readonly hsm_company_human_exchange (safe, NOLOGIN)"
for lane in $LANES; do
  echo "  CREATE/ALTER ROLE $(login_for "$lane") LOGIN NOINHERIT ${NOAUTH} PASSWORD <redacted>"
  echo "  GRANT $(capability_for "$lane") TO $(login_for "$lane") WITH INHERIT FALSE, SET TRUE"
done
echo "  CREATE DATABASE ${HSM_RELEASE_LANE_DATABASE} OWNER hsm_company_migration_owner (if absent)"
echo "  CREATE EXTENSION IF NOT EXISTS pgcrypto, vector (as administrator)"
echo "  GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner, hsm_vcs_ledger_owner, hsm_review_ledger_owner"
echo "  verify each LOGIN: session_user = current_user, NOINHERIT, no elevated attributes, exactly one capability membership"

if (( DRY_RUN )); then
  echo "dry run: no connection made"
  exit 0
fi

# ── Live path ────────────────────────────────────────────────────────────────
PSQL="${HSM_RELEASE_LANE_PSQL:-psql}"
command -v "$PSQL" >/dev/null 2>&1 \
  || fail "psql not found; set HSM_RELEASE_LANE_PSQL to the psql binary (for example /opt/homebrew/opt/postgresql@16/bin/psql)"

# SQL is fed on stdin, never through -c: psql applies :'literal' and
# :"identifier" variable interpolation only to input it reads itself, and -c
# strings go to the server verbatim.
adm() { "$PSQL" "$ADMIN_URL" -X -q -v ON_ERROR_STOP=1 "$@"; }
admdb() { "$PSQL" "$lane_admin_url" -X -q -v ON_ERROR_STOP=1 "$@"; }

# The capability roles are cluster-global and administrator-owned. Refuse to
# proceed, rather than create them here, if any is missing or unsafe: the
# startup validator hardcodes their attributes and the migration owner's four
# ledger edges (company-os-core database.rs), and a lane built on a divergent
# graph refuses to start ~200 migrations in.
missing="$(adm -At <<'SQL'
SELECT string_agg(expected.rolname, ' ')
  FROM unnest(ARRAY['hsm_company_migration_owner','hsm_company_runtime','hsm_company_executor',
                    'hsm_company_reconciler','hsm_company_readonly','hsm_company_human_exchange',
                    'hsm_vcs_ledger_owner','hsm_vcs_ledger_client','hsm_vcs_broker','hsm_review_ledger_owner']) AS expected(rolname)
  LEFT JOIN pg_roles r ON r.rolname = expected.rolname
 WHERE r.oid IS NULL
    OR r.rolcanlogin OR r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls;
SQL
)"
[[ -z "$missing" ]] || fail "capability roles missing or unsafe on this cluster: ${missing}; provision them per docs/company-os/DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md first"

for lane in $LANES; do
  login="$(login_for "$lane")"
  capability="$(capability_for "$lane")"
  password="$(urldecode "$(encoded_password_for "$lane")")"
  role_exists="$(adm -At -v login="$login" <<<"SELECT 1 FROM pg_roles WHERE rolname = :'login';")"
  if [[ "$role_exists" != "1" ]]; then
    adm -v login="$login" <<<"CREATE ROLE :\"login\" LOGIN NOINHERIT ${NOAUTH};"
  fi
  adm -v login="$login" -v password="$password" \
    <<<"ALTER ROLE :\"login\" LOGIN NOINHERIT ${NOAUTH} PASSWORD :'password';"
  adm -v login="$login" <<<"GRANT ${capability} TO :\"login\" WITH INHERIT FALSE, SET TRUE;"
  echo "role ready: ${login} -> ${capability}"
done

db_exists="$(adm -At -v dbname="$HSM_RELEASE_LANE_DATABASE" <<<"SELECT 1 FROM pg_database WHERE datname = :'dbname';")"
if [[ "$db_exists" != "1" ]]; then
  adm -v dbname="$HSM_RELEASE_LANE_DATABASE" <<<"CREATE DATABASE :\"dbname\" OWNER hsm_company_migration_owner;"
  echo "database created: ${HSM_RELEASE_LANE_DATABASE} (owner hsm_company_migration_owner)"
else
  owner="$(adm -At -v dbname="$HSM_RELEASE_LANE_DATABASE" <<<"SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = :'dbname';")"
  [[ "$owner" == "hsm_company_migration_owner" ]] \
    || fail "database ${HSM_RELEASE_LANE_DATABASE} exists but is owned by ${owner}, not hsm_company_migration_owner; refusing to adopt it"
  echo "database present: ${HSM_RELEASE_LANE_DATABASE} (owner hsm_company_migration_owner)"
fi

admdb <<'SQL'
CREATE EXTENSION IF NOT EXISTS pgcrypto;
CREATE EXTENSION IF NOT EXISTS vector;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;
SQL
echo "extensions and schema grants applied"

# ── Verification through each lane's own credentials ─────────────────────────
for lane in $LANES; do
  login="$(login_for "$lane")"
  capability="$(capability_for "$lane")"
  lane_url="postgresql://${login}:$(encoded_password_for "$lane")@${HSM_RELEASE_LANE_HOST}:${HSM_RELEASE_LANE_PORT}/${HSM_RELEASE_LANE_DATABASE}"
  verdict="$("$PSQL" "$lane_url" -X -q -At -v ON_ERROR_STOP=1 -v capability="$capability" <<'SQL' | paste -sd ' ' -
SELECT CASE
         WHEN session_user <> current_user THEN 'current_user differs from session_user'
         WHEN NOT r.rolcanlogin OR r.rolinherit OR r.rolsuper OR r.rolcreaterole
              OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls THEN 'unsafe LOGIN attributes'
         WHEN (SELECT string_agg(g.rolname, ',' ORDER BY g.rolname)
                 FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid
                WHERE m.member = r.oid) IS DISTINCT FROM :'capability'
           THEN 'unexpected memberships: ' || coalesce((SELECT string_agg(g.rolname, ',' ORDER BY g.rolname)
                 FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid WHERE m.member = r.oid), '<none>')
         ELSE 'ok'
       END
  FROM pg_roles r WHERE r.rolname = session_user;
SET ROLE :"capability";
SELECT 'set_role=' || current_user;
SQL
)"
  [[ "$verdict" == "ok set_role=${capability}" ]] \
    || fail "lane ${lane} (${login}) failed verification: ${verdict}"
  echo "lane verified: ${lane} as ${login} -> SET ROLE ${capability}"
done

cat <<EOF
release lane provisioned on ${HSM_RELEASE_LANE_HOST}:${HSM_RELEASE_LANE_PORT}/${HSM_RELEASE_LANE_DATABASE}
next: export HSM_RELEASE_LANE_HOST, HSM_RELEASE_LANE_PORT, HSM_RELEASE_LANE_DATABASE and the six
      *_PASSWORD_URLENCODED inputs, then 'source config/company-os-isolated-release-lane.env'
      to obtain the six HSM_COMPANY_OS_*DATABASE_URL lane variables.
EOF
