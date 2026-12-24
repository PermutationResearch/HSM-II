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
#   --open            Open the running workspace, signed in; start nothing.
#   --print-url       With --open: print the one-time signed-in link instead of opening it.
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
# The launcher owns the stack it starts: the supervisor runs in its own process
# group (pid == pgid), recorded here so a later `company-os down` or a second
# `company-os` finds it. The stack writes its startup phase to the phase file.
LAUNCH_STATE_DIR="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
STACK_PID_FILE="${LAUNCH_STATE_DIR}/company-os-${HSM_CONSOLE_PORT}.stack.pid"
LAUNCH_PHASE_FILE="${LAUNCH_STATE_DIR}/company-os-${HSM_CONSOLE_PORT}.launch-phase"
LAUNCHER_LOCK_OWNER_FILE="${HSM_COMPANY_OS_LAUNCHER_LOCK_DIR_OVERRIDE:-${LAUNCH_STATE_DIR}/company-os-${HSM_CONSOLE_PORT}.launcher.lock}/owner.pid"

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

# Budget for services to answer once the stack reports it has started them.
# company-os-up.sh reports `preparing` through the cargo build and npm installs,
# which are bounded by the stack itself (it exits on failure), not by this
# clock. A managed binary normally starts within the shorter deadline; stacks
# that report no phase are timed from launch.
if [[ "$STACK_COMMAND" == "$ROOT/scripts/company-os-up.sh" \
  && "${HSM_COMPANY_OS_SKIP_BUILD:-0}" != "1" ]]; then
  DEFAULT_WAIT_SECS=120
else
  DEFAULT_WAIT_SECS=30
fi
WAIT_SECS="${HSM_AGENTCHAT_WAIT_SECS:-$DEFAULT_WAIT_SECS}"

OPEN_BROWSER=1
PRINT_OPEN_URL=0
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
  --open            Open the running workspace, signed in; start nothing.
  --print-url       With --open: print the one-time signed-in link instead of opening it.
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
    --open)
      MODE="open"
      ;;
    --print-url)
      PRINT_OPEN_URL=1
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

# The Console's operator routes fail closed (scripts/company-os-operator-auth.sh):
# the stack exports OPERATOR_SECRET to its own children only, after generating it
# into a mode-0600 file under the auth home. Read the secret the same way so the
# readiness probe is authorized like any operator request. It never goes on argv.
operator_probe_secret() {
  local secret="${OPERATOR_SECRET:-${HSM_OPERATOR_SECRET:-}}" file
  secret="$(printf '%s' "$secret" | tr -d '[:space:]')"
  if [[ -z "$secret" ]]; then
    file="${HSM_OPERATOR_SECRET_FILE:-${LAUNCH_STATE_DIR}/company-os-operator.secret}"
    if [[ -f "$file" && ! -L "$file" ]]; then
      secret="$(tr -d '[:space:]' <"$file")"
    fi
  fi
  printf '%s' "$secret"
}

web_ok() {
  local secret
  secret="$(operator_probe_secret)"
  if [[ -z "$secret" ]]; then
    # Open mode (HSM_OPERATOR_AUTH_OPEN=1) or a secret only the Console's .env holds.
    http_ok "$1"
    return
  fi
  printf 'Authorization: Bearer %s\n' "$secret" \
    | curl -sfS -m "$PROBE_TIMEOUT_SECS" -H @- "$1" >/dev/null 2>&1
}

stack_healthy() {
  http_ok "$API_HEALTH_URL" && web_ok "$WEB_HEALTH_URL"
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
  for port in "$HSM_COMPANY_CONSOLE_PORT" "$HSM_CONSOLE_PORT" "${HSM_EXECUTOR_PORT:-3849}"; do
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

# Print the pid recorded in $1 when that process is alive and still running a
# command containing $2 (a reused pid must not be mistaken for the stack).
live_recorded_pid() {
  local file="$1"
  local marker="$2"
  local pid
  [[ -f "$file" && ! -L "$file" ]] || return 1
  IFS= read -r pid <"$file" || return 1
  [[ "$pid" =~ ^[1-9][0-9]*$ ]] || return 1
  kill -0 "$pid" 2>/dev/null || return 1
  [[ "$(pid_command "$pid")" == *"$marker"* ]] || return 1
  printf '%s\n' "$pid"
}

owned_stack_pid() {
  live_recorded_pid "$STACK_PID_FILE" "$(basename "$STACK_COMMAND")"
}

# The supervisor tree to stop: the stack a launcher started, otherwise a
# company-os-up.sh started directly (its singleton lock names the owner).
supervisor_pid() {
  owned_stack_pid || live_recorded_pid "$LAUNCHER_LOCK_OWNER_FILE" "company-os-up.sh"
}

launch_phase() {
  local phase=""
  if [[ -f "$LAUNCH_PHASE_FILE" ]]; then
    IFS= read -r phase <"$LAUNCH_PHASE_FILE" || true
  fi
  printf '%s\n' "$phase"
}

# Stop the supervisor and its whole process group. Stopping only the port
# listeners is not enough: the supervisor's restart loop brings them back.
stop_supervisor() {
  local pid pgid own_pgid
  pid="$(supervisor_pid || true)"
  [[ -n "$pid" ]] || return 0
  pgid="$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d '[:space:]')"
  own_pgid="$(ps -o pgid= -p "$$" 2>/dev/null | tr -d '[:space:]')"
  if [[ ! "$pgid" =~ ^[1-9][0-9]*$ || "$pgid" == "$own_pgid" ]]; then
    pgid=""
  fi
  echo "Stopping Company OS supervisor pid=${pid}${pgid:+ and its process group}"
  if [[ -n "$pgid" ]]; then
    kill -TERM -- "-$pgid" 2>/dev/null || true
  else
    kill -TERM "$pid" 2>/dev/null || true
  fi
  for _ in $(seq 1 60); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.25
  done
  if kill -0 "$pid" 2>/dev/null; then
    echo "Force stopping Company OS supervisor pid=${pid}"
    if [[ -n "$pgid" ]]; then
      kill -KILL -- "-$pgid" 2>/dev/null || true
    else
      kill -KILL "$pid" 2>/dev/null || true
    fi
  fi
  rm -f "$STACK_PID_FILE" "$LAUNCH_PHASE_FILE"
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

# Opening the workspace signs the browser in. This launcher can read the operator
# secret; the browser cannot. So it trades the secret for a one-time ticket
# (web/company-console/app/lib/operator-session-ticket.ts) and opens the login
# page on it. The secret stays off argv and out of the URL. With no secret (open
# mode), or a Console that issues no ticket, the plain workspace URL opens.
workspace_open_url() {
  local secret ticket=""
  secret="$(operator_probe_secret)"
  if [[ -n "$secret" && "$OPEN_PATH" =~ ^/workspace/[A-Za-z0-9/_-]*$ ]]; then
    ticket="$(printf 'Authorization: Bearer %s\n' "$secret" \
      | curl -sfS -m "$PROBE_TIMEOUT_SECS" -H @- -H 'Content-Type: application/json' \
        -d '{"mode":"ticket"}' "${WEB_BASE}/api/operator-session" 2>/dev/null \
      | sed -n 's/.*"ticket":"\([A-Za-z0-9_-]\{32,\}\)".*/\1/p')" || ticket=""
  fi
  if [[ -n "$ticket" ]]; then
    printf '%s/operator-login?ticket=%s&next=%s' "$WEB_BASE" "$ticket" "$OPEN_PATH"
  else
    printf '%s' "$OPEN_URL"
  fi
}

open_workspace() {
  [[ "$OPEN_BROWSER" == "1" ]] || return 0
  local url
  url="$(workspace_open_url)"
  if command -v open >/dev/null 2>&1; then
    open "$url" >/dev/null 2>&1 || true
  elif command -v xdg-open >/dev/null 2>&1; then
    xdg-open "$url" >/dev/null 2>&1 || true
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

if [[ "$MODE" == "open" ]]; then
  stack_healthy || fail 'the workspace is not ready'
  if [[ "$PRINT_OPEN_URL" == "1" ]]; then
    # For a caller that opens the link in its own browser (the Tern cockpit).
    printf '%s\n' "$(workspace_open_url)"
    exit 0
  fi
  print_ready
  open_workspace
  exit 0
fi

if [[ "$MODE" == "stop" ]]; then
  { stop_supervisor && stop_repo_listeners; } >>"$STACK_LOG" 2>&1 \
    || fail 'local services could not be stopped safely'
  printf 'company-os: stopped\n'
  exit 0
fi

if [[ ! "$WAIT_SECS" =~ ^[1-9][0-9]*$ ]]; then
  fail 'HSM_AGENTCHAT_WAIT_SECS must be a positive integer'
fi

if [[ "$FORCE_RESTART" == "1" ]]; then
  { stop_supervisor && stop_repo_listeners; } >>"$STACK_LOG" 2>&1 \
    || fail 'local services could not be restarted safely'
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

OWN_STACK=0
STACK_DETACHED=0
STACK_PID="$(owned_stack_pid || true)"

# Until the workspace is ready, a stack this launcher started is its to stop:
# an interrupt, a hangup, a timeout, or a failure must not orphan it.
cleanup() {
  if [[ "$OWN_STACK" == "1" && "$STACK_DETACHED" != "1" ]] && kill -0 "$STACK_PID" 2>/dev/null; then
    # The shell reports the killed job on stderr; keep that in the log.
    exec 2>>"$STACK_LOG"
    kill -TERM -- "-$STACK_PID" 2>/dev/null || kill -TERM "$STACK_PID" 2>/dev/null || true
    wait "$STACK_PID" 2>/dev/null || true
    rm -f "$STACK_PID_FILE" "$LAUNCH_PHASE_FILE"
  fi
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ -n "$STACK_PID" ]]; then
  # Another `company-os` is still starting this stack (for example a first-run
  # build). Wait for it rather than racing its singleton lock or truncating
  # the log it is writing.
  echo "company-os: waiting for the local workspace that is already starting (log: ${STACK_LOG})" >&2
else
  if [[ -n "$(listener_pids "$HSM_COMPANY_CONSOLE_PORT")$(listener_pids "$HSM_CONSOLE_PORT")" ]]; then
    stop_repo_listeners >>"$STACK_LOG" 2>&1 || fail 'a stale local service could not be recovered'
  fi

  maybe_start_homebrew_postgres >>"$STACK_LOG" 2>&1 || fail 'the local database could not be started'

  (umask 077; mkdir -p "$LAUNCH_STATE_DIR") || fail "could not create ${LAUNCH_STATE_DIR}"
  rm -f "$LAUNCH_PHASE_FILE"
  # Job control gives the supervisor its own process group (pid == pgid), so
  # stopping it reaches cargo, hsm_console, Next and every sidecar it started.
  set -m
  HSM_COMPANY_OS_LAUNCH_PHASE_FILE="$LAUNCH_PHASE_FILE" \
    bash "$STACK_COMMAND" </dev/null >"$STACK_LOG" 2>&1 &
  STACK_PID=$!
  set +m
  OWN_STACK=1
  (umask 077; printf '%s\n' "$STACK_PID" >"$STACK_PID_FILE") \
    || fail "could not record the local services in ${STACK_PID_FILE}"
fi

services_since=""
building_notice=0
while :; do
  if stack_healthy; then
    print_ready
    open_workspace
    run_smoke_if_requested
    if [[ "$STAY_RESIDENT" != "1" ]]; then
      # Daemonized: the stack outlives this command; `company-os down` stops it.
      STACK_DETACHED=1
      exit 0
    fi
    if [[ "$OWN_STACK" == "1" ]]; then
      wait "$STACK_PID"
      exit $?
    fi
    while kill -0 "$STACK_PID" 2>/dev/null; do
      sleep "$RESIDENT_POLL_SECS"
    done
    exit 0
  fi
  if ! kill -0 "$STACK_PID" 2>/dev/null; then
    if [[ "$OWN_STACK" == "1" ]]; then
      wait "$STACK_PID" 2>/dev/null || true
    fi
    fail 'local services exited before the workspace became ready'
  fi
  if [[ "$(launch_phase)" == "preparing" ]]; then
    if [[ "$building_notice" == "0" ]]; then
      echo "company-os: preparing local services; the first run builds the runtime and can take several minutes (log: ${STACK_LOG})" >&2
      building_notice=1
    fi
  else
    # Stacks that report no phase are timed from launch.
    [[ -n "$services_since" ]] || services_since=$SECONDS
    if (( SECONDS - services_since >= WAIT_SECS )); then
      fail "the workspace did not answer within ${WAIT_SECS}s of starting its services"
    fi
  fi
  sleep 1
done
