#!/usr/bin/env bash
# Parity and contract proof for the typed Company OS database commands.
#
# Backs up a small scratch database rather than the live ledger: the artifact
# invariants under test (canonical role DDL, owner-only modes, refuse-overwrite,
# receipt generation) do not depend on dump size, and a full ledger dump is
# multiple gigabytes.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

PSQL_BIN="${HSM_PSQL_BIN:-psql}"
command -v "$PSQL_BIN" >/dev/null || {
  echo "psql is required for the database command contract" >&2
  exit 1
}

ADMIN_URL="${HSM_COMPANY_OS_TEST_ADMIN_URL:-postgres://hsm:hsm@127.0.0.1:5432/postgres}"
SCRATCH_DB="hsm_db_cli_contract_$$"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/hsm-db-cli-contract.XXXXXX")"
RECEIPT_DIR="$WORK/receipts"
mkdir -p "$RECEIPT_DIR"
export HSM_COMMAND_RECEIPT_DIR="$RECEIPT_DIR"

cleanup() {
  "$PSQL_BIN" "$ADMIN_URL" -qAt -c "DROP DATABASE IF EXISTS $SCRATCH_DB" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

"$PSQL_BIN" "$ADMIN_URL" -qAt -v ON_ERROR_STOP=1 -c "CREATE DATABASE $SCRATCH_DB" >/dev/null
SCRATCH_URL="${ADMIN_URL%/*}/$SCRATCH_DB"
# One table with an explicit GRANT so the dump carries the ACL graph the
# backup guard requires.
"$PSQL_BIN" "$SCRATCH_URL" -qAt -v ON_ERROR_STOP=1 \
  -c "CREATE TABLE contract_probe(id int primary key);" \
  -c "GRANT SELECT ON contract_probe TO hsm_company_readonly;" >/dev/null

export HSM_COMPANY_OS_DATABASE_URL="$SCRATCH_URL"
OUT="$WORK/contract.sql"
ROLES="$WORK/contract.roles.sql"

bash "$ROOT/scripts/company_os_backup.sh" --output "$OUT" >/dev/null

[[ -f "$OUT" && -f "$ROLES" ]] || { echo "backup did not publish both artifacts" >&2; exit 1; }

# The role artifact is the portable half of a backup: it must match the
# canonical graph byte for byte, carry exactly one locked login, and never
# contain a usable credential.
EXPECTED_ROLES="$WORK/expected.roles.sql"
cat >"$EXPECTED_ROLES" <<'ROLESQL'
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
ROLESQL
diff -u "$EXPECTED_ROLES" "$ROLES" || {
  echo "role artifact drifted from the canonical graph" >&2
  exit 1
}

# Both artifacts hold company data or authority shape and must be owner-only.
for artifact in "$OUT" "$ROLES"; do
  mode="$(stat -f '%Lp' "$artifact" 2>/dev/null || stat -c '%a' "$artifact")"
  [[ "$mode" == "600" ]] || {
    echo "artifact $artifact is mode $mode; backups must be owner-only" >&2
    exit 1
  }
done
grep -q '^GRANT ' "$OUT" || { echo "data dump lost its ACL graph" >&2; exit 1; }

# The run is receipted through the shared command ledger.
grep -l '"command_id": "company_os.database.backup"' "$RECEIPT_DIR"/*.json >/dev/null || {
  echo "backup produced no command receipt" >&2
  exit 1
}

# Refuse-overwrite: a second backup to the same path must not clobber it.
if bash "$ROOT/scripts/company_os_backup.sh" --output "$OUT" >/dev/null 2>&1; then
  echo "second backup to an existing path unexpectedly succeeded" >&2
  exit 1
fi

# Restore is approval-gated and keyed: from a compatibility path with no
# authenticated approval and no idempotency key it must refuse by policy,
# before touching the target, and the refusal must itself be receipted.
if bash "$ROOT/scripts/company_os_restore.sh" --input "$OUT" --target "$SCRATCH_URL" >/dev/null 2>&1; then
  echo "restore ran without an approval or idempotency key" >&2
  exit 1
fi
grep -l '"command_id": "company_os.database.restore"' "$RECEIPT_DIR"/*.json | \
  xargs grep -l '"status": "refused"' >/dev/null || {
    echo "restore refusal was not receipted" >&2
    exit 1
  }

echo "company-os database contract: ok"
