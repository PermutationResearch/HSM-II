#!/usr/bin/env bash
# Real HTTP/PG acceptance in a disposable local database, never the live company DB.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Override only the root package; retain the dependency profile and resource guards.
CARGO_ARGS=(test)
if [[ -n "${HSM_APPLICATION_ROOT_CODEGEN_UNITS:-}" ]]; then
  if [[ ! "$HSM_APPLICATION_ROOT_CODEGEN_UNITS" =~ ^[1-9][0-9]{0,2}$ ]] || (( HSM_APPLICATION_ROOT_CODEGEN_UNITS > 256 )); then
    echo 'HSM_APPLICATION_ROOT_CODEGEN_UNITS must be an integer from 1 to 256' >&2
    exit 2
  fi
  CARGO_ARGS+=(--config "profile.test.package.hyper-stigmergy.codegen-units=$HSM_APPLICATION_ROOT_CODEGEN_UNITS")
fi
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $PG_BIN/$binary" >&2; exit 2; }
done
WORK="$(mktemp -d /private/tmp/company-application-pg.XXXXXX)"
mkdir -p "$WORK/sockets"
PORT="${HSM_APPLICATION_TEST_PG_PORT:-$((55000 + RANDOM % 5000))}"
cleanup() {
  local status=$?
  trap - EXIT INT TERM
  "$PG_BIN/pg_ctl" -D "$WORK/data" -m immediate stop >/dev/null 2>&1 || true
  rm -rf "$WORK"
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
"$PG_BIN/initdb" -D "$WORK/data" --no-locale --encoding=UTF8 --auth=trust \
  -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix >/dev/null
if ! "$PG_BIN/pg_ctl" -D "$WORK/data" -l "$WORK/postgres.log" \
  -o "-p $PORT -k $WORK/sockets -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix -c fsync=off" \
  -w start >/dev/null; then
  cat "$WORK/postgres.log" >&2
  exit 1
fi
export DATABASE_URL="postgres://127.0.0.1:$PORT/postgres"
export RUSTC_WRAPPER=""
export CARGO_BUILD_RUSTC_WRAPPER=""
# Keep this production-library acceptance build within constrained local memory.
# Callers may override these without weakening cargo-reliable's resource guard.
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
export CARGO_PROFILE_TEST_CODEGEN_UNITS="${CARGO_PROFILE_TEST_CODEGEN_UNITS:-256}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
cd "$ROOT"
bash scripts/cargo-reliable.sh "${CARGO_ARGS[@]}" --locked --offline --test application_kernel_http --no-default-features -- --test-threads=1
