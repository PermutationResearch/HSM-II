#!/usr/bin/env bash
# Actual host routes + the new migration; only ConsoleState and existing
# principal-credential authentication are fixture seams. Never uses a live DB.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"
pg_bin="${OUTSIDE_AGENTS_PG_BIN:-}"
if [[ -z "$pg_bin" ]] && command -v pg_config >/dev/null 2>&1; then
  pg_bin="$(pg_config --bindir)"
fi
if [[ -z "$pg_bin" ]]; then
  for candidate in /opt/homebrew/opt/postgresql@16/bin /usr/local/opt/postgresql@16/bin; do
    if [[ -x "$candidate/initdb" ]]; then pg_bin="$candidate"; break; fi
  done
fi
if [[ ! -x "$pg_bin/initdb" || ! -x "$pg_bin/pg_ctl" || ! -x "$pg_bin/psql" ]]; then
  echo 'Set OUTSIDE_AGENTS_PG_BIN to a PostgreSQL 16+ bin directory.' >&2
  exit 2
fi
fixture_dir="$(mktemp -d "${TMPDIR:-/tmp}/company-outside-agent-test.XXXXXX")"
cleanup() {
  if [[ -f "$fixture_dir/data/postmaster.pid" ]]; then
    "$pg_bin/pg_ctl" -D "$fixture_dir/data" -m fast stop >/dev/null 2>&1 || true
  fi
  rm -rf "$fixture_dir"
}
trap cleanup EXIT
"$pg_bin/initdb" -D "$fixture_dir/data" --auth-local=trust --auth-host=trust --no-locale -E UTF8 >"$fixture_dir/init.log"
"$pg_bin/pg_ctl" -D "$fixture_dir/data" -l "$fixture_dir/server.log" \
  -o "-k '$fixture_dir' -h '' -p 55487" start
"$pg_bin/psql" -h "$fixture_dir" -p 55487 -d postgres -f tests/outside-agents/schema-contracts.sql
"$pg_bin/psql" -h "$fixture_dir" -p 55487 -d postgres -f tests/outside-agents/seed.sql
export OUTSIDE_AGENTS_TEST_DATABASE_URL="postgresql:///postgres?host=$fixture_dir&port=55487"
export HSM_CARGO_TARGET_DIR="${HSM_CARGO_TARGET_DIR:-$repo_root/target/outside-agents}"
bash scripts/cargo-reliable.sh test --offline --manifest-path tests/outside-agents/Cargo.toml --lib
