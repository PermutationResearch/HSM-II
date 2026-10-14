#!/usr/bin/env bash
# Friendly Company OS + AgentChat launcher.
#
# Default:
#   bash scripts/company-os-agentchat.sh
#
# Aliases:
#   bash scripts/company-os
#   bash scripts/agentchat
#
# Useful flags:
#   --no-open          Start/reuse the stack without opening a browser.
#   --force-restart   Stop repo-owned listeners before starting.
#   --smoke           Run the new-operator AgentChat smoke after the stack is ready.
#   --status          Print health and exit.
#   --stop            Stop repo-owned Company OS listeners and exit.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

for path_prefix in \
  "$HOME/.cargo/bin" \
  "$HOME/.local/bin" \
  "/opt/homebrew/opt/postgresql@16/bin" \
  "/opt/homebrew/bin" \
  "/usr/local/opt/postgresql@16/bin" \
  "/usr/local/bin"; do
  if [[ -d "$path_prefix" ]]; then
    PATH="$path_prefix:$PATH"
  fi
done
export PATH

HSM_CONSOLE_PORT="${HSM_CONSOLE_PORT:-3847}"
HSM_COMPANY_CONSOLE_PORT="${HSM_COMPANY_CONSOLE_PORT:-3050}"
API_BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:${HSM_CONSOLE_PORT}}"
WEB_BASE="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:${HSM_COMPANY_CONSOLE_PORT}}"
API_BASE="${API_BASE%/}"
WEB_BASE="${WEB_BASE%/}"
API_HEALTH_URL="${API_BASE}/api/company/health"
WEB_HEALTH_URL="${WEB_BASE}/api/agent-chat-runtime"
OPEN_PATH="${HSM_AGENTCHAT_OPEN_PATH:-/workspace/start}"
OPEN_URL="${WEB_BASE}${OPEN_PATH}"
STACK_LOG="${HSM_AGENTCHAT_STACK_LOG:-/tmp/hsm-company-os-agentchat.log}"
PROBE_TIMEOUT_SECS="${HSM_AGENTCHAT_PROBE_TIMEOUT_SECS:-30}"
STACK_COMMAND="${HSM_AGENTCHAT_STACK_COMMAND:-$ROOT/scripts/company-os-up.sh}"
STAY_RESIDENT="${HSM_AGENTCHAT_STAY_RESIDENT:-}"
RESIDENT_POLL_SECS="${HSM_AGENTCHAT_RESIDENT_POLL_SECS:-2}"
RESIDENT_FAILURE_THRESHOLD="${HSM_AGENTCHAT_RESIDENT_FAILURE_THRESHOLD:-3}"

# Finder-launched desktop builds must never compile the monolithic workspace or
# advance shared migrations as part of opening the window.  New desktop builds
# set this contract explicitly; the log-path fallback keeps already-installed
# desktop binaries safe until the next app update replaces them.
if [[ "${HSM_COMPANY_OS_DESKTOP_MANAGED_RUNTIME:-0}" == "1" \
  || "$STACK_LOG" == "$HOME/.company-os-desktop/logs/"* ]]; then
  export HSM_COMPANY_OS_DESKTOP_MANAGED_RUNTIME=1
  managed_runtime_target="${HSM_COMPANY_OS_RUNTIME_TARGET_DIR:-$HOME/.company-os-desktop/runtime-target}"
  if [[ -x "$managed_runtime_target/debug/hsm_console" ]]; then
    export HSM_COMPANY_OS_SKIP_BUILD="${HSM_COMPANY_OS_SKIP_BUILD:-1}"
    export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$managed_runtime_target}"
    export HSM_COMPANY_OS_AUTO_MIGRATE="${HSM_COMPANY_OS_AUTO_MIGRATE:-0}"
    if [[ "$HSM_COMPANY_OS_AUTO_MIGRATE" == "0" ]]; then
      # A managed desktop runs existing schema using runtime credentials. Keep
      # an explicit empty value so the console's dotenv loader cannot acquire
      # the source checkout's migration-owner connection during ordinary open.
      export HSM_COMPANY_OS_MIGRATION_DATABASE_URL=""
    fi
    echo "Using desktop-managed Company OS runtime: $managed_runtime_target/debug/hsm_console"
  else
    echo "warning: desktop-managed Company OS runtime is missing: $managed_runtime_target/debug/hsm_console" >&2
  fi
  unset managed_runtime_target
fi

# Source startup builds hsm_console before either health endpoint can answer.
# A cold Cargo build can take several minutes, while a managed binary normally
# starts within the shorter listener deadline.
if [[ "$STACK_COMMAND" == "$ROOT/scripts/company-os-up.sh" \
  && "${HSM_COMPANY_OS_SKIP_BUILD:-0}" != "1" ]]; then
  DEFAULT_WAIT_SECS=600
else
  DEFAULT_WAIT_SECS=30
fi
WAIT_SECS="${HSM_AGENTCHAT_WAIT_SECS:-$DEFAULT_WAIT_SECS}"

OPEN_BROWSER=1
FORCE_RESTART="${HSM_AGENTCHAT_FORCE_RESTART:-0}"
RUN_SMOKE=0
MODE="launch"

usage() {
  cat <<EOF
Friendly Company OS + AgentChat launcher.

Default:
  company-os up

Aliases:
  scripts/company-os-agentchat.sh
  scripts/agentchat

Useful flags:
  --no-open          Start/reuse the stack without opening a browser.
  --force-restart   Stop repo-owned listeners before starting.
  --smoke           Run the new-operator AgentChat smoke after the stack is ready.
  --status          Print health and exit.
  --stop            Stop repo-owned Company OS listeners and exit.

Environment:
  HSM_AGENTCHAT_OPEN_PATH=/workspace/start
  HSM_COMPANY_CONSOLE_PORT=3050
  HSM_CONSOLE_PORT=3847
  HSM_AGENTCHAT_PROBE_TIMEOUT_SECS=30
  HSM_AGENTCHAT_FORCE_RESTART=1
EOF
}

fail() {
  printf 'company-os failed: %s\nlog: %s\n' "$1" "$STACK_LOG" >&2
  exit 1
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-open)
      OPEN_BROWSER=0
      ;;
    --force-restart)
      FORCE_RESTART=1
      ;;
    --smoke)
      RUN_SMOKE=1
      ;;
    --status)
      MODE="status"
      ;;
    --stop)
      MODE="stop"
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      fail "unknown option $1"
      ;;
  esac
  shift
done

if [[ -z "$STAY_RESIDENT" ]]; then
  if [[ "$OPEN_BROWSER" == "0" ]]; then
    STAY_RESIDENT=1
  else
    STAY_RESIDENT=0
  fi
fi
case "$STAY_RESIDENT" in
  0|1) ;;
  *)
    fail 'HSM_AGENTCHAT_STAY_RESIDENT must be 0 or 1'
    ;;
esac
if [[ ! "$RESIDENT_FAILURE_THRESHOLD" =~ ^[1-9][0-9]*$ ]]; then
  fail 'HSM_AGENTCHAT_RESIDENT_FAILURE_THRESHOLD must be a positive integer'
fi

export HSM_OPERATOR_CHAT_WORKER_FIRST="${HSM_OPERATOR_CHAT_WORKER_FIRST:-1}"

http_ok() {
  curl -sfS -m "$PROBE_TIMEOUT_SECS" "$1" >/dev/null 2>&1
}

stack_healthy() {
  http_ok "$API_HEALTH_URL" && http_ok "$WEB_HEALTH_URL"
}

listener_pids() {
  local port="$1"
  lsof -nP -iTCP:"$port" -sTCP:LISTEN -t 2>/dev/null || true
}

pid_cwd() {
  local pid="$1"
  lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p' | head -1
}

pid_command() {
  local pid="$1"
  ps -p "$pid" -o command= 2>/dev/null || true
}

is_repo_pid() {
  local pid="$1"
  local cwd cmd
  cwd="$(pid_cwd "$pid" || true)"
  case "$cwd" in
    "$ROOT"|"$ROOT"/*)
      return 0
      ;;
  esac
  cmd="$(pid_command "$pid")"
  case "$cmd" in
    *"$ROOT"*)
      return 0
      ;;
  esac
  return 1
}

stop_pid() {
  local pid="$1"
  local label="$2"
  echo "Stopping stale Company OS ${label} process pid=${pid}"
  kill "$pid" 2>/dev/null || true
  for _ in $(seq 1 20); do
    if ! kill -0 "$pid" 2>/dev/null; then
      return 0
    fi
    sleep 0.25
  done
  echo "Force stopping pid=${pid}"
  kill -9 "$pid" 2>/dev/null || true
}

stop_repo_listeners() {
  local port label pid pids
  for port in "$HSM_COMPANY_CONSOLE_PORT" "$HSM_CONSOLE_PORT" "${HSM_CLAUDE_HARNESS_PORT:-3848}" "${HSM_EXECUTOR_PORT:-3849}" "${HSM_AGENT_CHAT_HARNESS_PORT:-3850}"; do
    pids="$(listener_pids "$port")"
    [[ -n "$pids" ]] || continue
    label="on port ${port}"
    for pid in $pids; do
      if is_repo_pid "$pid"; then
        stop_pid "$pid" "$label"
      else
        echo "error: port ${port} is held by non-repo pid=${pid}; refusing to stop it." >&2
        echo "Set HSM_COMPANY_CONSOLE_PORT / HSM_CONSOLE_PORT to another port, or stop that process yourself." >&2
        return 1
      fi
    done
  done
}

maybe_start_homebrew_postgres() {
  local db_url
  [[ "${HSM_AGENTCHAT_START_POSTGRES:-1}" == "1" ]] || return 0
  command -v brew >/dev/null 2>&1 || return 0
  db_url="${HSM_COMPANY_OS_DATABASE_URL:-}"
  if [[ -n "$db_url" ]]; then
    case "$db_url" in
      *"@127.0.0.1:"*|*"@localhost:"*|*"@/hsm_company_os"*|*"host=127.0.0.1"*|*"host=localhost"*)
        ;;
      *)
        return 0
        ;;
    esac
  fi
  if [[ -d "/opt/homebrew/opt/postgresql@16" || -d "/usr/local/opt/postgresql@16" ]]; then
    echo "Ensuring local Homebrew postgresql@16 is started..."
    brew services start postgresql@16 >/dev/null 2>&1 || true
    sleep 1
  fi
}

open_workspace() {
  [[ "$OPEN_BROWSER" == "1" ]] || return 0
  if command -v open >/dev/null 2>&1; then
    open "$OPEN_URL" >/dev/null 2>&1 || true
  elif command -v xdg-open >/dev/null 2>&1; then
    xdg-open "$OPEN_URL" >/dev/null 2>&1 || true
  fi
}

print_ready() {
  printf 'company-os: %s\n' "$OPEN_URL"
}

run_smoke_if_requested() {
  [[ "$RUN_SMOKE" == "1" ]] || return 0
  echo "Running live AgentChat smoke..."
  HSM_NEW_OPERATOR_AUTO_UP=0 \
    HSM_NEW_OPERATOR_REQUIRE_GRADE="${HSM_NEW_OPERATOR_REQUIRE_GRADE:-1}" \
    HSM_NEW_OPERATOR_INITIAL_WAIT_SECS="${HSM_NEW_OPERATOR_INITIAL_WAIT_SECS:-20}" \
    HSM_NEW_OPERATOR_WAIT_SECS="${HSM_NEW_OPERATOR_WAIT_SECS:-240}" \
    bash "$ROOT/scripts/company-os-new-operator-smoke.sh"
}

if [[ "$MODE" == "status" ]]; then
  if stack_healthy; then
    printf 'company-os: %s\n' "$OPEN_URL"
    exit 0
  fi
  fail 'the workspace is not ready'
fi

if [[ "$MODE" == "stop" ]]; then
  stop_repo_listeners >>"$STACK_LOG" 2>&1 || fail 'local services could not be stopped safely'
  printf 'company-os: stopped\n'
  exit 0
fi

if [[ "$FORCE_RESTART" == "1" ]]; then
  stop_repo_listeners >>"$STACK_LOG" 2>&1 || fail 'local services could not be restarted safely'
fi

if stack_healthy; then
  print_ready
  open_workspace
  run_smoke_if_requested
  if [[ "$STAY_RESIDENT" != "1" ]]; then
    exit 0
  fi
  echo "Monitoring the reused Company OS stack so this launcher can take over if its owner exits."
  resident_failures=0
  while (( resident_failures < RESIDENT_FAILURE_THRESHOLD )); do
    sleep "$RESIDENT_POLL_SECS"
    if stack_healthy; then
      resident_failures=0
    else
      resident_failures=$((resident_failures + 1))
    fi
  done
  echo "Reused Company OS stack became unhealthy; taking ownership with the managed runtime."
fi

if [[ -n "$(listener_pids "$HSM_COMPANY_CONSOLE_PORT")$(listener_pids "$HSM_CONSOLE_PORT")" ]]; then
  stop_repo_listeners >>"$STACK_LOG" 2>&1 || fail 'a stale local service could not be recovered'
fi

maybe_start_homebrew_postgres >>"$STACK_LOG" 2>&1 || fail 'the local database could not be started'

bash "$STACK_COMMAND" >"$STACK_LOG" 2>&1 &
STACK_PID=$!

cleanup() {
  if [[ -n "${STACK_PID:-}" ]] && kill -0 "$STACK_PID" 2>/dev/null; then
    kill "$STACK_PID" 2>/dev/null || true
    wait "$STACK_PID" 2>/dev/null || true
  fi
}
trap cleanup INT TERM

for _ in $(seq 1 "$WAIT_SECS"); do
  if stack_healthy; then
    print_ready
    open_workspace
    run_smoke_if_requested
    if [[ "$STAY_RESIDENT" == "1" ]]; then
      wait "$STACK_PID"
      exit $?
    fi
    exit 0
  fi
  if ! kill -0 "$STACK_PID" 2>/dev/null; then
    wait "$STACK_PID" 2>/dev/null || true
    fail 'local services exited before the workspace became ready'
  fi
  sleep 1
done

fail "the workspace did not become ready within ${WAIT_SECS}s"
