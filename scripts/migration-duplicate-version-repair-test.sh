#!/usr/bin/env bash
# Upgrade-path test for scripts/migration-duplicate-version-repair.sql.
#
# Builds the _sqlx_migrations ledger a database would hold under the old tree,
# runs the repair, then checks that the current migrations/ directory matches
# the ledger exactly: nothing pending, nothing orphaned, every checksum equal.
#
# Needs a superuser URL (creates disposable databases and runs the role
# bootstrap) and the migration LOGIN URL that SET ROLEs into the owner, the
# same way the app's migrator connects.
#
#   COMPANY_OS_SUPERUSER_URL=postgres://postgres:...@host:5432/postgres \
#   COMPANY_OS_MIGRATION_LOGIN_URL=postgres://company_migration_login:...@host:5432/postgres \
#     bash scripts/migration-duplicate-version-repair-test.sh
#
# Not part of CI: it needs a live Postgres 16 with pgvector.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPAIR="$ROOT/scripts/migration-duplicate-version-repair.sql"
MIGRATIONS="$ROOT/migrations"
: "${COMPANY_OS_SUPERUSER_URL:?set COMPANY_OS_SUPERUSER_URL}"
: "${COMPANY_OS_MIGRATION_LOGIN_URL:?set COMPANY_OS_MIGRATION_LOGIN_URL}"

BASE_SUPER="${COMPANY_OS_SUPERUSER_URL%/*}"
BASE_MIG="${COMPANY_OS_MIGRATION_LOGIN_URL%/*}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# The two bodies removed from migrations/. Read from git history so this test
# proves the repair against the exact bytes an old database recorded.
RF_OLD_BODY="$WORK/run_fork_120000.sql"
HUMAN_OLD_BODY="$WORK/human_20261003020000.sql"
git -C "$ROOT" show 8824c184^:migrations/20260808120000__run_fork_workspace_promotions.sql > "$RF_OLD_BODY"
git -C "$ROOT" show 8824c184^:migrations/20261003020000__human_authority_runtime_boundary.sql > "$HUMAN_OLD_BODY"

sum384() { sha384sum "$1" | cut -d' ' -f1; }

# Fresh database owned by the migration role, pgvector, and the role bootstrap
# run inside it (schema grants are per database).
make_db() {
  local db="$1"
  psql "$BASE_SUPER/postgres" -qc "DROP DATABASE IF EXISTS $db" -c "CREATE DATABASE $db OWNER hsm_company_migration_owner" 2>&1 | grep -v NOTICE || true
  psql "$BASE_SUPER/$db" -qc "CREATE EXTENSION IF NOT EXISTS vector" 2>&1 | grep -v NOTICE || true
  COMPANY_OS_SUPERUSER_URL="$BASE_SUPER/$db" \
    COMPANY_OS_MIGRATION_PASSWORD=x COMPANY_OS_RUNTIME_PASSWORD=x COMPANY_OS_EXECUTOR_PASSWORD=x \
    COMPANY_OS_RECONCILER_PASSWORD=x COMPANY_OS_READONLY_PASSWORD=x COMPANY_OS_VCS_BROKER_PASSWORD=x \
    bash "$ROOT/infrastructure/docker/postgres-init/10-company-os-roles.sh" >/dev/null 2>&1 \
    || { echo "bootstrap failed for $db" >&2; exit 1; }
}

# Run SQL as the migration LOGIN with SET ROLE, as the app's migrator does.
mig_psql() {
  local db="$1"; shift
  psql "$BASE_MIG/$db" -v ON_ERROR_STOP=1 -q -1 -c "SET ROLE hsm_company_migration_owner" "$@"
}

# Read-only query under the migration owner role (the ledger is not readable
# by the bare LOGIN).
q() {
  local db="$1" sql="$2"
  psql "$BASE_MIG/$db" -tAq -c "SET ROLE hsm_company_migration_owner; $sql"
}

# Create _sqlx_migrations with sqlx's own DDL.
create_ledger() {
  mig_psql "$1" -c "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
    version BIGINT PRIMARY KEY, description TEXT NOT NULL,
    installed_on TIMESTAMPTZ NOT NULL DEFAULT now(), success BOOLEAN NOT NULL,
    checksum BYTEA NOT NULL, execution_time BIGINT NOT NULL)" >/dev/null
}

# Record one applied row. Args: db version description body-file
record_row() {
  local db="$1" version="$2" description="$3" body="$4"
  mig_psql "$db" -c "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
    VALUES ($version, '$description', true, decode('$(sha384sum "$body" | cut -d' ' -f1)', 'hex'), 0)" >/dev/null
}

# Apply every file in a directory as the migration role (bodies, not ledger).
apply_dir() {
  local dir="$1" db="$2" f
  for f in $(ls "$dir"/*.sql | sort); do
    mig_psql "$db" -c "SET ROLE hsm_company_migration_owner" -f "$f" >/dev/null 2>&1 \
      || { echo "body apply failed: $(basename "$f") in $db" >&2; return 1; }
  done
}

# Ledger rows for the current tree, one per file, except the overrides.
# Overrides are given as "<file-basename>=<version>" to record under a
# different version than the file name says (what a legacy database holds).
record_tree() {
  local db="$1" dir="$2" skip_re="$3"; shift 3
  local f base version desc override
  for f in $(ls "$dir"/*.sql | sort); do
    base="$(basename "$f")"
    [[ -n "$skip_re" && "$base" =~ $skip_re ]] && continue
    version="${base%%__*}"; desc="${base#*__}"; desc="${desc%.sql}"
    for override in "$@"; do
      if [[ "$override" == "$base="* ]]; then version="${override#*=}"; fi
    done
    record_row "$db" "$version" "$desc" "$f"
  done
}

# Assert the ledger equals the current tree: same versions, same checksums.
assert_matches_tree() {
  local db="$1" label="$2" f base version want have
  local count_tree count_ledger
  count_tree=$(ls "$MIGRATIONS"/*.sql | wc -l)
  count_ledger=$(q "$db" "SELECT count(*) FROM _sqlx_migrations WHERE success")
  [[ "$count_ledger" == "$count_tree" ]] || { echo "FAIL $label: ledger rows $count_ledger, tree files $count_tree" >&2; return 1; }
  for f in "$MIGRATIONS"/*.sql; do
    base="$(basename "$f")"; version="${base%%__*}"
    want="$(sum384 "$f")"
    have="$(q "$db" "SELECT encode(checksum,'hex') FROM _sqlx_migrations WHERE version=$version")"
    [[ "$have" == "$want" ]] || { echo "FAIL $label: version $version checksum mismatch or missing" >&2; return 1; }
  done
  echo "ok   $label"
}

run_repair() {
  psql "$BASE_MIG/$1" -v ON_ERROR_STOP=1 -q -f "$REPAIR" >/dev/null
}

RF_FILE="20260808130000__run_fork_workspace_promotions.sql"
WF_FILE="20260808120000__workflow_frames.sql"
HUMAN_KEPT="20261001030000__human_authority_runtime_boundary.sql"

# --- Scenario 1: database that applied the stale run-fork copy as 120000
# (August binary). Its ledger has rf at 120000 and no wf and no 130000 row.
db=hsm_upgrade_rf
make_db "$db"
# A database stuck on the August binary: applied through 20260808110000 and the
# run-fork body recorded at 120000. sqlx fails on workflow_frames at 120000
# (checksum mismatch) before it applies anything later, so later versions are
# not in the ledger. The run-fork body is the 130000 file (byte-identical).
tmpdir="$WORK/legacy_rf"; mkdir -p "$tmpdir"
for f in "$MIGRATIONS"/*.sql; do
  base="$(basename "$f")"
  if [[ "$base" < "20260808120000" || "$base" == "$RF_FILE" ]]; then cp "$f" "$tmpdir/"; fi
done
apply_dir "$tmpdir" "$db"
create_ledger "$db"
record_tree "$db" "$tmpdir" "" "$RF_FILE=20260808120000"
run_repair "$db"
rows=$(q "$db" "SELECT version FROM _sqlx_migrations WHERE version IN (20260808120000,20260808130000) ORDER BY version")
[[ "$rows" == "20260808130000" ]] || { echo "FAIL rf repair: rows [$rows]" >&2; exit 1; }
# The new binary's pending set: workflow_frames at 120000 and everything after
# it, except the run-fork version the repair already recorded.
pending=$(comm -23 <(ls "$MIGRATIONS" | sed 's/__.*//' | sort) \
  <(q "$db" "SELECT version FROM _sqlx_migrations" | sort) | tr '\n' ' ')
expected_pending=$(ls "$MIGRATIONS" | sed 's/__.*//' | sort | awk '$1>="20260808120000" && $1!="20260808130000"' | tr '\n' ' ')
[[ "$pending" == "$expected_pending" ]] || { echo "FAIL rf repair: pending [$pending] expected [$expected_pending]" >&2; exit 1; }
# Apply the pending files in order, recording each as the migrator would.
for f in $(ls "$MIGRATIONS"/*.sql | sort); do
  base="$(basename "$f")"; version="${base%%__*}"
  if [[ " $expected_pending " == *" $version "* ]]; then
    mig_psql "$db" -f "$f" >/dev/null 2>&1 || { echo "FAIL: pending $base did not apply" >&2; exit 1; }
    record_row "$db" "$version" "${base#*__}" "$f"
  fi
done
assert_matches_tree "$db" "upgrade from run-fork-at-120000 ledger"

# Idempotent: a second run changes nothing and does not fail.
run_repair "$db" && echo "ok   repair is idempotent"

# --- Scenario 2: database that applied the human copy as 20261003020000.
db=hsm_upgrade_human
make_db "$db"
apply_dir "$MIGRATIONS" "$db"
create_ledger "$db"
record_tree "$db" "$MIGRATIONS" "" "$HUMAN_KEPT=20261003020000"
run_repair "$db"
assert_matches_tree "$db" "upgrade from human-at-20261003020000 ledger"

# --- Scenario 3: database that applied the common path (human at 20261001030000
# only). Repair must be a no-op and the ledger must already match.
db=hsm_upgrade_common
make_db "$db"
apply_dir "$MIGRATIONS" "$db"
create_ledger "$db"
record_tree "$db" "$MIGRATIONS" ""
run_repair "$db"
assert_matches_tree "$db" "common-path ledger untouched by repair"

# --- Scenario 4: both versions recorded for one body is refused, not guessed at.
db=hsm_upgrade_both
make_db "$db"
apply_dir "$MIGRATIONS" "$db"
create_ledger "$db"
record_tree "$db" "$MIGRATIONS" ""
record_row "$db" 20261003020000 "human authority runtime boundary" "$HUMAN_OLD_BODY"
if run_repair "$db"; then echo "FAIL both-recorded case was not refused" >&2; exit 1; fi
echo "ok   both-recorded case refused"

echo "all upgrade-path scenarios passed"
