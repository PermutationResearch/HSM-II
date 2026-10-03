#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
available_kib="$(df -Pk "$ROOT" | awk 'NR == 2 { print $4 }')"
if (( available_kib < 4194304 )); then
  echo "dialogue receipts: refusing package test build below 4 GiB free (${available_kib} KiB available)" >&2
  exit 78
fi

PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready createdb psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done

WORK="$(mktemp -d /private/tmp/hsm-dialogue-receipts-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
LOG="$WORK/postgres.log"
PORT="${HSM_GATEWAY_TEST_PG_PORT:-$((55000 + RANDOM % 5000))}"
mkdir -p "$SOCKETS"
cleanup() {
  "$PG_BIN/pg_ctl" -D "$DATA" -m immediate stop >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

"$PG_BIN/initdb" -D "$DATA" --no-locale --encoding=UTF8 --auth=trust \
  -c shared_memory_type=mmap \
  -c dynamic_shared_memory_type=posix >/dev/null
if ! "$PG_BIN/pg_ctl" -D "$DATA" -l "$LOG" \
  -o "-p $PORT -k $SOCKETS -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix -c fsync=off -c synchronous_commit=off -c full_page_writes=off" \
  -w start >/dev/null; then
  cat "$LOG" >&2
  exit 1
fi
"$PG_BIN/pg_isready" -h 127.0.0.1 -p "$PORT" -d postgres >/dev/null
"$PG_BIN/createdb" -h 127.0.0.1 -p "$PORT" hsm_dialogue_receipts_e2e

export PATH="$PG_BIN:$PATH"
export COMPANY_OS_SUPERUSER_URL="postgres://127.0.0.1:$PORT/hsm_dialogue_receipts_e2e"
export COMPANY_OS_MIGRATION_PASSWORD="migration-fixture-password"
export COMPANY_OS_RUNTIME_PASSWORD="runtime-fixture-password"
export COMPANY_OS_EXECUTOR_PASSWORD="executor-fixture-password"
export COMPANY_OS_RECONCILER_PASSWORD="reconciler-fixture-password"
export COMPANY_OS_READONLY_PASSWORD="readonly-fixture-password"
export COMPANY_OS_VCS_BROKER_PASSWORD="vcs-fixture-password"
bash "$ROOT/infrastructure/docker/postgres-init/10-company-os-roles.sh" >/dev/null

# The migration lane owns the Company OS database in production. Keep the
# disposable schema proof aligned with that contract so migrations that install
# trusted extensions can run through the same role-separated path.
"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -X -q -v ON_ERROR_STOP=1 \
  -c "ALTER DATABASE hsm_dialogue_receipts_e2e OWNER TO hsm_company_migration_owner"
"$PG_BIN/psql" "$COMPANY_OS_SUPERUSER_URL" -X -q -v ON_ERROR_STOP=1 <<'SQL'
GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;
GRANT USAGE, CREATE ON SCHEMA public TO hsm_review_ledger_owner;
SQL

MIGRATION_URL="postgres://company_migration_login:${COMPANY_OS_MIGRATION_PASSWORD}@127.0.0.1:$PORT/hsm_dialogue_receipts_e2e"
for migration in "$ROOT"/migrations/*.sql; do
  "$PG_BIN/psql" "$MIGRATION_URL" -v ON_ERROR_STOP=1 -X -q \
    -c "SET ROLE hsm_company_migration_owner" -f "$migration" >/dev/null
done


export HSM_DIALOGUE_TEST_DATABASE_URL="$COMPANY_OS_SUPERUSER_URL"
export HSM_DIALOGUE_TEST_RUNTIME_URL="postgres://company_runtime_login:${COMPANY_OS_RUNTIME_PASSWORD}@127.0.0.1:$PORT/hsm_dialogue_receipts_e2e"
cd "$ROOT"
# Package-only test binary: never links the monolithic root harness.
RUSTC_WRAPPER="" CARGO_BUILD_RUSTC_WRAPPER="" CARGO_INCREMENTAL=0 \
  CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=1 CARGO_TARGET_DIR="$ROOT/target" \
  cargo test --offline -p company-os-core dialogue_receipts::tests -- --ignored

# The root-crate HTTP regression shares this isolated cluster, but its test
# binary links the monolithic root harness. Keep it opt-in and let operators
# choose a task-specific free-space floor through cargo-reliable's existing
# guard; its normal 24 GiB floor remains the default.
if [[ "${HSM_DIALOGUE_TEST_ROOT_HTTP_INGEST:-0}" == "1" ]]; then
  root_test_min_free_kib="${HSM_DIALOGUE_TEST_ROOT_MIN_FREE_KIB:-25165824}"
  export DATABASE_URL="$COMPANY_OS_SUPERUSER_URL"
  HSM_CARGO_MIN_FREE_KIB="$root_test_min_free_kib" \
    CARGO_BUILD_JOBS=1 RUSTC_WRAPPER="" CARGO_BUILD_RUSTC_WRAPPER="" \
    CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 \
    CARGO_TARGET_DIR="$ROOT/target" \
    bash "$ROOT/scripts/cargo-reliable.sh" test --offline --lib \
      dialogue_api::tests
fi
