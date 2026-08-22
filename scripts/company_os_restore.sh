#!/usr/bin/env bash
# Restore a canonical Company OS role graph and plain SQL dump into an empty DB.
set -euo pipefail
INPUT=""; TARGET=""
while [[ $# -gt 0 ]]; do case "$1" in
  --input) INPUT="${2:-}"; shift 2;; --target) TARGET="${2:-}"; shift 2;;
  --yes) shift;; *) echo "unknown argument: $1" >&2; exit 2;; esac; done
[[ -n "$INPUT" && -f "$INPUT" ]] || { echo "--input must name an existing dump" >&2; exit 2; }
[[ -n "$TARGET" ]] || { echo "--target is required" >&2; exit 2; }
case "$INPUT" in
  *.sql) ROLES_FILE="${INPUT%.sql}.roles.sql"; COMPRESSED=0;;
  *.sql.gz) ROLES_FILE="${INPUT%.sql.gz}.roles.sql"; COMPRESSED=1;;
  *) echo "--input must end in .sql or .sql.gz" >&2; exit 2;;
esac
[[ -f "$ROLES_FILE" ]] || { echo "role dump missing: $ROLES_FILE" >&2; exit 1; }

REQUIRED_ROLES=(
  hsm_admin hsm_company_migration_owner hsm_company_runtime
  hsm_company_executor hsm_company_reconciler hsm_company_readonly
  hsm_vcs_ledger_owner hsm_vcs_ledger_client hsm_vcs_broker
  hsm_vcs_broker_login hsm_review_ledger_owner
)
command -v psql >/dev/null || { echo "psql is required" >&2; exit 1; }
if [[ "$COMPRESSED" == "1" ]]; then
  command -v gzip >/dev/null || { echo "gzip is required for .sql.gz input" >&2; exit 1; }
  gzip -t "$INPUT" || { echo "compressed database dump failed integrity validation" >&2; exit 1; }
fi

# An empty public schema is allowed. Any user relation/routine/type/schema or
# non-default extension means this is not a genuinely fresh restore target.
existing=$(psql "$TARGET" -At -v ON_ERROR_STOP=1 -c \
  "SELECT (SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
            WHERE n.nspname NOT IN ('pg_catalog','information_schema')
              AND n.nspname !~ '^pg_(toast|temp)')
        + (SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace
            WHERE n.nspname NOT IN ('pg_catalog','information_schema')
              AND n.nspname !~ '^pg_(toast|temp)')
        + (SELECT count(*) FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace
            WHERE n.nspname NOT IN ('pg_catalog','information_schema')
              AND n.nspname !~ '^pg_(toast|temp)' AND t.typtype IN ('d','e','r'))
        + (SELECT count(*) FROM pg_namespace
            WHERE nspname NOT IN ('public','pg_catalog','information_schema')
              AND nspname !~ '^pg_(toast|temp)')
        + (SELECT count(*) FROM pg_extension WHERE extname <> 'plpgsql')")
[[ "$existing" == "0" ]] || { echo "refusing nonempty target ($existing user objects/extensions); restore into a fresh database" >&2; exit 1; }

role_list=$(printf "'%s'," "${REQUIRED_ROLES[@]}"); role_list=${role_list%,}
role_conflicts=$(psql "$TARGET" -At -v ON_ERROR_STOP=1 -c "SELECT count(*) FROM pg_roles WHERE rolname IN ($role_list)")
[[ "$role_conflicts" == "0" ]] || {
  echo "refusing conflicting preexisting roles ($role_conflicts canonical names already exist)" >&2
  exit 1
}

echo "Restoring Company OS backup (target URL redacted)"
psql "$TARGET" -v ON_ERROR_STOP=1 -f "$ROLES_FILE" >/dev/null

role_attrs() {
  local role="$1"
  psql "$TARGET" -At -F '|' -v ON_ERROR_STOP=1 -c \
    "SELECT rolcanlogin,rolinherit,rolsuper,rolcreatedb,rolcreaterole,rolreplication,rolbypassrls,rolconnlimit FROM pg_roles WHERE rolname='$role'"
}
expect_role() {
  local role="$1" expected="$2" actual
  actual="$(role_attrs "$role")"
  [[ "$actual" == "$expected" ]] || { echo "unsafe or missing restored role: $role" >&2; exit 1; }
}
expect_role hsm_admin 'f|t|f|f|f|f|t|-1'
for role in hsm_company_migration_owner hsm_company_runtime hsm_company_executor hsm_company_reconciler hsm_company_readonly; do expect_role "$role" 'f|t|f|f|f|f|f|-1'; done
for role in hsm_vcs_ledger_owner hsm_vcs_ledger_client hsm_vcs_broker hsm_review_ledger_owner; do expect_role "$role" 'f|f|f|f|f|f|f|-1'; done
expect_role hsm_vcs_broker_login 't|f|f|f|f|f|f|4'

memberships=$(psql "$TARGET" -At -F '|' -v ON_ERROR_STOP=1 -c \
  "SELECT granted.rolname,member.rolname,
          bool_or(am.admin_option),bool_or(am.inherit_option),bool_or(am.set_option)
     FROM pg_auth_members am JOIN pg_roles granted ON granted.oid=am.roleid
     JOIN pg_roles member ON member.oid=am.member
    WHERE granted.rolname IN ($role_list) AND member.rolname IN ($role_list)
    GROUP BY granted.rolname,member.rolname
    ORDER BY 1,2")
expected_memberships='hsm_review_ledger_owner|hsm_company_migration_owner|t|t|t
hsm_vcs_broker|hsm_company_migration_owner|t|t|t
hsm_vcs_broker|hsm_vcs_broker_login|f|f|t
hsm_vcs_ledger_client|hsm_company_migration_owner|t|t|t
hsm_vcs_ledger_owner|hsm_company_migration_owner|t|t|t'
[[ "$memberships" == "$expected_memberships" ]] || { echo "restored role membership options do not match the canonical graph" >&2; exit 1; }

if [[ "$COMPRESSED" == "1" ]]; then
  gzip -dc "$INPUT" | psql "$TARGET" -v ON_ERROR_STOP=1 >/dev/null
else
  psql "$TARGET" -v ON_ERROR_STOP=1 -f "$INPUT" >/dev/null
fi
tables=$(psql "$TARGET" -At -v ON_ERROR_STOP=1 -c "SELECT count(*) FROM information_schema.tables WHERE table_schema='public'")
(( tables > 0 )) || { echo "restore produced no public tables" >&2; exit 1; }
echo "Restore complete: $tables tables; canonical roles and membership options verified"
