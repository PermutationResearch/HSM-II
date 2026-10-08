#!/usr/bin/env bash
# Explicit real-provider acceptance. Uses a disposable DB, never the live company DB.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Override only the root package; retain the dependency profile and resource guards.
ROOT_PROFILE_ARGS=()
if [[ -n "${HSM_APPLICATION_ROOT_CODEGEN_UNITS:-}" ]]; then
  if [[ ! "$HSM_APPLICATION_ROOT_CODEGEN_UNITS" =~ ^[1-9][0-9]{0,2}$ ]] || (( HSM_APPLICATION_ROOT_CODEGEN_UNITS > 256 )); then
    echo 'HSM_APPLICATION_ROOT_CODEGEN_UNITS must be an integer from 1 to 256' >&2
    exit 2
  fi
  ROOT_PROFILE_ARGS=(--config "profile.test.package.hyper-stigmergy.codegen-units=$HSM_APPLICATION_ROOT_CODEGEN_UNITS")
fi
if [[ "${HSM_APPLICATION_CHAT_ENV_LOADED:-0}" != 1 ]]; then
  exec python3 - "$ROOT" "$0" "$@" <<'PY'
import os, pathlib, sys
root, runner, *args = sys.argv[1:]
environment = dict(os.environ)
selected = {"OPENROUTER_API_KEY", "OPENROUTER_BASE_URL", "HSM_AGENT_CHAT_MODEL",
            "HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD", "HSM_LLM_PRICE_PER_1K_INPUT_TOKENS_USD"}
path = pathlib.Path(root) / ".env"
if path.exists():
    for line in path.read_text().splitlines():
        key, sep, value = line.strip().removeprefix("export ").partition("=")
        if sep and key in selected and not environment.get(key):
            value = value.strip()
            if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
                value = value[1:-1]
            environment[key] = value
environment["HSM_APPLICATION_CHAT_ENV_LOADED"] = "1"
os.execve("/bin/bash", ["bash", runner, *args], environment)
PY
fi
[[ -n "${OPENROUTER_API_KEY:-}" ]] || { echo 'Real provider key unavailable' >&2; exit 2; }
[[ -n "${HSM_AGENT_CHAT_MODEL:-}" ]] || { echo 'Real model configuration unavailable' >&2; exit 2; }
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "missing PostgreSQL test binary: $binary" >&2; exit 2; }
done
WORK="$(mktemp -d /private/tmp/company-application-chat-pg.XXXXXX)"
mkdir -p "$WORK/sockets"
PORT="${HSM_APPLICATION_CHAT_TEST_PG_PORT:-$((55000 + RANDOM % 5000))}"
cleanup() { "$PG_BIN/pg_ctl" -D "$WORK/data" -m immediate stop >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT INT TERM
"$PG_BIN/initdb" -D "$WORK/data" --no-locale --encoding=UTF8 --auth=trust -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix >/dev/null
if ! "$PG_BIN/pg_ctl" -D "$WORK/data" -l "$WORK/postgres.log" -o "-p $PORT -k $WORK/sockets -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap -c dynamic_shared_memory_type=posix -c fsync=off" -w start >/dev/null; then
  cat "$WORK/postgres.log" >&2; exit 1
fi
export DATABASE_URL="postgres://127.0.0.1:$PORT/postgres"
export HSM_APPLICATION_CHAT_PROVIDER_TEST=1
export RUSTC_WRAPPER="" CARGO_BUILD_RUSTC_WRAPPER=""
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
export CARGO_PROFILE_TEST_CODEGEN_UNITS="${CARGO_PROFILE_TEST_CODEGEN_UNITS:-256}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
cd "$ROOT"
bash scripts/cargo-reliable.sh test "${ROOT_PROFILE_ARGS[@]}" --test application_kernel_chat_http --no-default-features natural_language_customer_tracker_survives_restart_and_extension -- --ignored --test-threads=1 --nocapture
