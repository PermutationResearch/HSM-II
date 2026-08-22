#!/usr/bin/env bash
# Scoped Company OS PostgreSQL backup: canonical cluster role graph plus data.
set -euo pipefail
umask 077
ROOT="$(cd "$(dirname "$0")/.." && pwd)"; cd "$ROOT"

OUTPUT=""
if [[ "${1:-}" == "--output" ]]; then OUTPUT="${2:-}"; [[ -n "$OUTPUT" ]] || { echo "--output requires a path" >&2; exit 2; }
elif [[ -n "${1:-}" ]]; then OUTPUT="$1"; fi
DB_URL="${HSM_COMPANY_OS_DATABASE_URL:-postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os}"
BACKUP_FILE="${OUTPUT:-$ROOT/backups/hsm_company_os_$(date +%Y%m%d_%H%M%S).sql}"
ROLES_FILE="${BACKUP_FILE%.sql}.roles.sql"
BACKUP_DIR="$(dirname "$BACKUP_FILE")"
mkdir -p "$BACKUP_DIR"
[[ ! -L "$BACKUP_DIR" ]] || { echo "backup directory must not be a symlink: $BACKUP_DIR" >&2; exit 1; }
for target in "$BACKUP_FILE" "$ROLES_FILE"; do
  [[ ! -e "$target" && ! -L "$target" ]] || {
    echo "refusing to overwrite existing or symlink backup target: $target" >&2
    exit 1
  }
done
BACKUP_TMP="$(mktemp "$BACKUP_DIR/.company-os-data.XXXXXX")"
ROLES_TMP="$(mktemp "$BACKUP_DIR/.company-os-roles.XXXXXX")"
chmod 600 "$BACKUP_TMP" "$ROLES_TMP"
backup_complete=0
cleanup_backup() {
  local status=$?
  rm -f "$BACKUP_TMP" "$ROLES_TMP"
  if [[ "$backup_complete" != "1" ]]; then
    rm -f "$BACKUP_FILE" "$ROLES_FILE"
  fi
  exit "$status"
}
trap cleanup_backup EXIT

# These are every cluster role referenced by the canonical dump ACL/ownership
# graph. hsm_admin is intentionally NOLOGIN+BYPASSRLS; the broker login is
# intentionally locked (PASSWORD NULL) in the portable artifact.
REQUIRED_ROLES=(
  hsm_admin hsm_company_migration_owner hsm_company_runtime
  hsm_company_executor hsm_company_reconciler hsm_company_readonly
  hsm_vcs_ledger_owner hsm_vcs_ledger_client hsm_vcs_broker
  hsm_vcs_broker_login hsm_review_ledger_owner
)
for tool in psql pg_dump; do command -v "$tool" >/dev/null || { echo "$tool is required (install PostgreSQL 16 client tools)" >&2; exit 1; }; done

role_attrs() {
  local role="$1"
  psql "$DB_URL" -At -F '|' -v ON_ERROR_STOP=1 -c \
    "SELECT rolcanlogin,rolinherit,rolsuper,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,rolconnlimit FROM pg_roles WHERE rolname='$role'"
}
expect_role() {
  local role="$1" expected="$2" actual
  actual="$(role_attrs "$role")"
  [[ "$actual" == "$expected" ]] || {
    echo "canonical role missing or has unsafe attribute drift: $role (got ${actual:-missing})" >&2
    exit 1
  }
}

expect_role hsm_admin 'f|t|f|f|f|f|t|-1'
for role in hsm_company_migration_owner hsm_company_runtime hsm_company_executor hsm_company_reconciler hsm_company_readonly; do
  expect_role "$role" 'f|t|f|f|f|f|f|-1'
done
for role in hsm_vcs_ledger_owner hsm_vcs_ledger_client hsm_vcs_broker hsm_review_ledger_owner; do
  expect_role "$role" 'f|f|f|f|f|f|f|-1'
done
expect_role hsm_vcs_broker_login 't|f|f|f|f|f|f|4'

role_list=$(printf "'%s'," "${REQUIRED_ROLES[@]}"); role_list=${role_list%,}
memberships=$(psql "$DB_URL" -At -F '|' -v ON_ERROR_STOP=1 -c \
  "SELECT granted.rolname,member.rolname,
          bool_or(am.admin_option),bool_or(am.inherit_option),bool_or(am.set_option)
     FROM pg_auth_members am
     JOIN pg_roles granted ON granted.oid=am.roleid
     JOIN pg_roles member ON member.oid=am.member
    WHERE granted.rolname IN ($role_list) AND member.rolname IN ($role_list)
    GROUP BY granted.rolname,member.rolname
    ORDER BY 1,2")
expected_memberships='hsm_review_ledger_owner|hsm_company_migration_owner|t|t|t
hsm_vcs_broker|hsm_company_migration_owner|t|t|t
hsm_vcs_broker|hsm_vcs_broker_login|f|f|t
hsm_vcs_ledger_client|hsm_company_migration_owner|t|t|t
hsm_vcs_ledger_owner|hsm_company_migration_owner|t|t|t'
[[ "$memberships" == "$expected_memberships" ]] || {
  echo "canonical role membership graph/options have drifted; refusing to capture it" >&2
  printf '%s\n' "$memberships" >&2
  exit 1
}

echo "Backing up Company OS database (source URL redacted)"
cat >"$ROLES_TMP" <<'SQL'
-- Canonical Company OS cluster role graph. Contains no passwords or unrelated roles.
CREATE ROLE hsm_admin NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION BYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_company_migration_owner NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_company_runtime NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_company_executor NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_company_reconciler NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_company_readonly NOLOGIN INHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_vcs_broker NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
CREATE ROLE hsm_vcs_broker_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 4 PASSWORD NULL;
CREATE ROLE hsm_review_ledger_owner NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS CONNECTION LIMIT -1;
GRANT hsm_review_ledger_owner TO hsm_company_migration_owner WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;
GRANT hsm_vcs_broker TO hsm_company_migration_owner WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;
GRANT hsm_vcs_broker TO hsm_vcs_broker_login WITH ADMIN FALSE, INHERIT FALSE, SET TRUE;
GRANT hsm_vcs_ledger_client TO hsm_company_migration_owner WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;
GRANT hsm_vcs_ledger_owner TO hsm_company_migration_owner WITH ADMIN TRUE, INHERIT TRUE, SET TRUE;
SQL

pg_dump --dbname "$DB_URL" --file "$BACKUP_TMP"
grep -q '^GRANT ' "$BACKUP_TMP" || { echo "data dump contains no GRANT statements" >&2; exit 1; }
mv "$BACKUP_TMP" "$BACKUP_FILE"
mv "$ROLES_TMP" "$ROLES_FILE"
backup_complete=1
echo "Backup complete: $ROLES_FILE and $BACKUP_FILE"
