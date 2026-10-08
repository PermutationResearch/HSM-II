#!/usr/bin/env bash
# Live drill requiring two explicitly disposable, distinct PostgreSQL 16 clusters.
set -euo pipefail
[[ "${HSM_BACKUP_TEST_DISPOSABLE_CLUSTERS:-0}" == "1" ]] || { echo "set HSM_BACKUP_TEST_DISPOSABLE_CLUSTERS=1 after provisioning two disposable clusters" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# Approval authority must live in a separately provisioned, migrated ledger,
# not in either disposable source/target database. The callback requests a real
# exact-input approval from that authority and prints only its UUID. It receives
# company, acting principal, operation ID, and the exact compatibility argv;
# it must wait for a distinct authorized approver, never synthesize a grant.
: "${HSM_COMMAND_LEDGER_DATABASE_URL:?set a migrated approval/receipt ledger URL}"
: "${HSM_COMPANY_ID:?set the company owning the drill approval and receipts}"
: "${HSM_COMMAND_ACTOR:?set the acting principal; the approver must differ}"
: "${HSM_BACKUP_TEST_APPROVAL_COMMAND:?set an executable that requests an exact-input ledger approval}"
[[ "$HSM_COMPANY_ID" =~ ^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$ ]] || { echo "HSM_COMPANY_ID must be a UUID" >&2; exit 2; }
[[ -x "$HSM_BACKUP_TEST_APPROVAL_COMMAND" ]] || { echo "approval command must be executable" >&2; exit 2; }
export HSM_COMMAND_SURFACE="backup-restore-drill"

SOURCE_ADMIN="${HSM_BACKUP_TEST_SOURCE_ADMIN_URL:-postgres://hsm:hsm@127.0.0.1:55432/postgres}"
TARGET_ADMIN="${HSM_BACKUP_TEST_TARGET_ADMIN_URL:-postgres://hsm:hsm@127.0.0.1:55433/postgres}"
STAMP="$(date +%s)_${RANDOM}"; DB="hsm_backup_proof_${STAMP}"; TMP_DIR="$(mktemp -d)"; DUMP="$TMP_DIR/company_os.sql"
ROLES=(hsm_admin hsm_company_migration_owner hsm_company_runtime hsm_company_executor hsm_company_reconciler hsm_company_readonly hsm_vcs_ledger_owner hsm_vcs_ledger_client hsm_vcs_broker hsm_vcs_broker_login hsm_review_ledger_owner)
for tool in psql createdb dropdb pg_isready pg_dump; do command -v "$tool" >/dev/null || { echo "$tool is required" >&2; exit 1; }; done
pg_isready -d "$SOURCE_ADMIN" >/dev/null; pg_isready -d "$TARGET_ADMIN" >/dev/null
source_system=$(psql "$SOURCE_ADMIN" -Atc "SELECT system_identifier FROM pg_control_system()")
target_system=$(psql "$TARGET_ADMIN" -Atc "SELECT system_identifier FROM pg_control_system()")
[[ -n "$source_system" && "$source_system" != "$target_system" ]] || { echo "source and target must be distinct disposable clusters" >&2; exit 2; }
role_list=$(printf "'%s'," "${ROLES[@]}"); role_list=${role_list%,}
for admin in "$SOURCE_ADMIN" "$TARGET_ADMIN"; do
  count=$(psql "$admin" -Atc "SELECT count(*) FROM pg_roles WHERE rolname IN ($role_list)")
  [[ "$count" == "0" ]] || { echo "disposable cluster already contains Company OS roles" >&2; exit 2; }
done
db_url() { printf '%s/%s' "${1%/*}" "$DB"; }
cleanup() {
  local prior_status="$1" cleanup_status=0 admin role
  trap - EXIT
  dropdb --if-exists --force --maintenance-db="$SOURCE_ADMIN" "$DB" >/dev/null 2>&1 || cleanup_status=1
  dropdb --if-exists --force --maintenance-db="$TARGET_ADMIN" "$DB" >/dev/null 2>&1 || cleanup_status=1
  for admin in "$SOURCE_ADMIN" "$TARGET_ADMIN"; do
    for role in "${ROLES[@]}"; do
      psql "$admin" -v ON_ERROR_STOP=1 -c "DROP ROLE IF EXISTS $role" >/dev/null 2>&1 || cleanup_status=1
    done
  done
  rm -rf "$TMP_DIR"
  if (( cleanup_status != 0 )); then echo "cleanup failed: disposable database or canonical role remains" >&2; fi
  if (( prior_status != 0 )); then exit "$prior_status"; fi
  exit "$cleanup_status"
}
trap 'cleanup $?' EXIT
createdb --maintenance-db="$SOURCE_ADMIN" "$DB"; createdb --maintenance-db="$TARGET_ADMIN" "$DB"
SOURCE_URL=$(db_url "$SOURCE_ADMIN"); TARGET_URL=$(db_url "$TARGET_ADMIN")
psql "$SOURCE_ADMIN" -v ON_ERROR_STOP=1 <<'SQL' >/dev/null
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
psql "$SOURCE_URL" -v ON_ERROR_STOP=1 <<'SQL' >/dev/null
CREATE TABLE backup_restore_proof(id bigint PRIMARY KEY, payload text NOT NULL);
CREATE TABLE backup_restore_receipts(id bigint PRIMARY KEY, proof_id bigint NOT NULL REFERENCES backup_restore_proof(id), payload jsonb NOT NULL);
INSERT INTO backup_restore_proof VALUES (1, 'durable-company-os-proof');
INSERT INTO backup_restore_receipts VALUES (1, 1, '{"kind":"terminal_settled"}');
ALTER TABLE backup_restore_proof OWNER TO hsm_company_migration_owner;
ALTER TABLE backup_restore_receipts OWNER TO hsm_company_migration_owner;
CREATE FUNCTION backup_restore_vcs_probe() RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT ''vcs-ledger-proof''::text';
ALTER FUNCTION backup_restore_vcs_probe() OWNER TO hsm_vcs_ledger_owner;
CREATE VIEW backup_restore_review_probe AS SELECT id,payload FROM backup_restore_receipts;
ALTER VIEW backup_restore_review_probe OWNER TO hsm_review_ledger_owner;
GRANT ALL ON backup_restore_proof,backup_restore_receipts TO hsm_company_migration_owner,hsm_admin;
GRANT SELECT,INSERT,UPDATE ON backup_restore_proof TO hsm_company_runtime;
GRANT SELECT ON backup_restore_proof,backup_restore_receipts TO hsm_company_readonly,hsm_vcs_ledger_client,hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION backup_restore_vcs_probe() TO hsm_vcs_broker;
GRANT SELECT ON backup_restore_review_probe TO hsm_company_runtime,hsm_company_readonly;
SQL
unset HSM_COMMAND_APPROVAL_ID HSM_COMMAND_IDEMPOTENCY_KEY
HSM_COMPANY_OS_DATABASE_URL="$SOURCE_URL" bash "$ROOT/scripts/company_os_backup.sh" --output "$DUMP"
[[ $(psql "$TARGET_ADMIN" -Atc "SELECT count(*) FROM pg_roles WHERE rolname IN ($role_list)") == 0 ]] || { echo "target roles existed before restore" >&2; exit 1; }
approval_id=$("$HSM_BACKUP_TEST_APPROVAL_COMMAND" "$HSM_COMPANY_ID" "$HSM_COMMAND_ACTOR" \
  company_os.database.restore --input "$DUMP" --target "$TARGET_URL")
[[ "$approval_id" =~ ^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$ ]] || { echo "approval command must return exactly one approval UUID" >&2; exit 2; }
export HSM_COMMAND_APPROVAL_ID="$approval_id"
export HSM_COMMAND_IDEMPOTENCY_KEY="backup-restore-drill-$STAMP"
bash "$ROOT/scripts/company_os_restore.sh" --input "$DUMP" --target "$TARGET_URL"
# Repeating the exact admitted input must replay the durable result instead of
# running restore against the now non-empty target or consuming another grant.
bash "$ROOT/scripts/company_os_restore.sh" --input "$DUMP" --target "$TARGET_URL"
approval_status=$(psql "$HSM_COMMAND_LEDGER_DATABASE_URL" -X -At -v ON_ERROR_STOP=1 \
  -c "SELECT status FROM company_approval_requests WHERE company_id='$HSM_COMPANY_ID'::uuid AND id='$approval_id'::uuid")
[[ "$approval_status" == consumed ]] || { echo "restore approval was not consumed by the canonical ledger" >&2; exit 1; }
key_digest="sha256:$(printf '%s' "$HSM_COMMAND_IDEMPOTENCY_KEY" | shasum -a 256 | cut -d ' ' -f 1)"
restore_receipts=$(psql "$HSM_COMMAND_LEDGER_DATABASE_URL" -X -At -v ON_ERROR_STOP=1 \
  -c "SELECT count(*) FROM company_command_execution_receipts WHERE company_id='$HSM_COMPANY_ID'::uuid AND receipt->>'command_id'='company_os.database.restore' AND receipt->>'idempotency_key_digest'='$key_digest' AND ((receipt->>'status'='succeeded' AND receipt->>'approval_id'='$approval_id') OR receipt->>'status'='replayed')")
[[ "$restore_receipts" -ge 2 ]] || { echo "restore completion and replay lack durable ledger receipts" >&2; exit 1; }
[[ $(psql "$TARGET_URL" -Atc "SELECT payload FROM backup_restore_proof WHERE id=1") == durable-company-os-proof ]] || { echo "restored data mismatch" >&2; exit 1; }
[[ $(psql "$TARGET_URL" -Atc "SELECT payload->>'kind' FROM backup_restore_receipts WHERE id=1") == terminal_settled ]] || { echo "restored receipt mismatch" >&2; exit 1; }
[[ $(psql "$TARGET_URL" -Atc "SELECT backup_restore_vcs_probe()") == vcs-ledger-proof ]] || { echo "restored VCS routine mismatch" >&2; exit 1; }
[[ $(psql "$TARGET_URL" -Atc "SELECT rolcanlogin AND NOT rolinherit AND rolconnlimit=4 FROM pg_roles WHERE rolname='hsm_vcs_broker_login'") == t ]] || { echo "broker login attributes drifted" >&2; exit 1; }
[[ $(psql "$TARGET_URL" -Atc "SELECT NOT admin_option AND NOT inherit_option AND set_option FROM pg_auth_members am JOIN pg_roles g ON g.oid=am.roleid JOIN pg_roles m ON m.oid=am.member WHERE g.rolname='hsm_vcs_broker' AND m.rolname='hsm_vcs_broker_login'") == t ]] || { echo "broker login membership options drifted" >&2; exit 1; }
for role in hsm_company_readonly hsm_company_executor hsm_company_reconciler; do
  [[ $(psql "$TARGET_URL" -Atc "SELECT has_table_privilege('$role','backup_restore_proof','INSERT')") == f ]] || { echo "$role restored with forbidden INSERT" >&2; exit 1; }
done
echo "PASS: separate-cluster canonical roles, membership options, representative objects, ACLs, and sentinel data verified"
