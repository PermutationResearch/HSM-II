#!/usr/bin/env bash
# Lifecycle contract for the public `company-os` launcher: a first-run build
# longer than the readiness budget still ends at one URL, a second invocation
# waits for the stack already starting, `company-os down` stops the supervisor
# (so nothing it supervises restarts), and a failed or interrupted start leaves
# no orphaned process behind.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/company-os-lifecycle-test.XXXXXX")"

kill_recorded() {
  local file pid
  for file in "$fixture/starts" "$fixture/services"; do
    [[ -f "$file" ]] || continue
    while IFS= read -r pid; do
      kill -KILL "$pid" 2>/dev/null || true
    done <"$file"
  done
}

cleanup() {
  kill_recorded
  rm -rf -- "$fixture"
}
trap cleanup EXIT

fail_test() {
  printf 'company-os lifecycle: FAIL: %s\n' "$1" >&2
  if [[ -f "$fixture/stack.log" ]]; then
    printf -- '--- stack log ---\n' >&2
    cat "$fixture/stack.log" >&2
  fi
  exit 1
}

mkdir -p "$fixture/bin" "$fixture/home"

cat >"$fixture/bin/curl" <<'SH'
#!/usr/bin/env bash
[[ -f "${HSM_TEST_HEALTHY_MARKER:?}" ]]
SH

cat >"$fixture/bin/open" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${HSM_TEST_OPEN_ARGS:?}"
SH

# Stands in for company-os-up.sh: reports the launch phases, "builds" for
# HSM_TEST_BUILD_SECS, then supervises one service and restarts it when it dies.
cat >"$fixture/fake-stack.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf 'fake stack started pid=%s\n' "$$"
printf '%s\n' "$$" >>"${HSM_TEST_STACK_STARTS:?}"
phase() {
  if [[ -n "${HSM_COMPANY_OS_LAUNCH_PHASE_FILE:-}" ]]; then
    printf '%s\n' "$1" >"$HSM_COMPANY_OS_LAUNCH_PHASE_FILE"
  fi
}
phase preparing
sleep "${HSM_TEST_BUILD_SECS:?}"
phase services
if [[ "${HSM_TEST_NEVER_HEALTHY:-0}" != "1" ]]; then
  : >"${HSM_TEST_HEALTHY_MARKER:?}"
fi
start_service() {
  sleep 1000 &
  service_pid=$!
  printf '%s\n' "$service_pid" >>"${HSM_TEST_SERVICE_PIDS:?}"
}
start_service
while :; do
  kill -0 "$service_pid" 2>/dev/null || start_service
  sleep 0.1
done
SH
chmod +x "$fixture/bin/curl" "$fixture/bin/open" "$fixture/fake-stack.sh"

export PATH="$fixture/bin:$PATH"
export HSMII_HOME="$fixture/home"
export HSM_AGENTCHAT_START_POSTGRES=0
export HSM_AGENTCHAT_STAY_RESIDENT=0
export HSM_AGENTCHAT_PROBE_TIMEOUT_SECS=1
export HSM_AGENTCHAT_STACK_COMMAND="$fixture/fake-stack.sh"
export HSM_AGENTCHAT_STACK_LOG="$fixture/stack.log"
export HSM_CONSOLE_PORT=46101
export HSM_COMPANY_CONSOLE_PORT=46102
export HSM_CLAUDE_HARNESS_PORT=46103
export HSM_EXECUTOR_PORT=46104
export HSM_AGENT_CHAT_HARNESS_PORT=46105
export HSM_TEST_STACK_STARTS="$fixture/starts"
export HSM_TEST_SERVICE_PIDS="$fixture/services"
export HSM_TEST_HEALTHY_MARKER="$fixture/healthy"
export HSM_TEST_OPEN_ARGS="$fixture/open.args"

url="http://127.0.0.1:46102/workspace/start"
stack_pid_file="$fixture/home/company-os-46101.stack.pid"

line_count() {
  if [[ -f "$1" ]]; then
    wc -l <"$1" | tr -d '[:space:]'
  else
    printf '0\n'
  fi
}

last_line() {
  tail -n 1 "$1"
}

wait_for_file() {
  local file="$1"
  for _ in $(seq 1 100); do
    [[ -s "$file" ]] && return 0
    sleep 0.05
  done
  return 1
}

# A: the build outlasts the readiness budget, and a second invocation arrives
# while it is still running.
HSM_AGENTCHAT_WAIT_SECS=2 HSM_TEST_BUILD_SECS=4 \
  "$ROOT/company-os" up >"$fixture/first.out" 2>"$fixture/first.err" &
first=$!
wait_for_file "$fixture/starts" || fail_test 'the first launcher never started its stack'
sleep 0.2
HSM_AGENTCHAT_WAIT_SECS=2 HSM_TEST_BUILD_SECS=4 \
  "$ROOT/company-os" up >"$fixture/second.out" 2>"$fixture/second.err" &
second=$!
wait "$first" || fail_test "a first-run build longer than the budget failed: $(cat "$fixture/first.err")"
wait "$second" || fail_test "a second invocation during the build failed: $(cat "$fixture/second.err")"
[[ "$(cat "$fixture/first.out")" == "company-os: $url" ]] \
  || fail_test "first invocation must print exactly one URL, got: $(cat "$fixture/first.out")"
[[ "$(cat "$fixture/second.out")" == "company-os: $url" ]] \
  || fail_test "second invocation must print exactly one URL, got: $(cat "$fixture/second.out")"
[[ "$(line_count "$fixture/starts")" == "1" ]] \
  || fail_test "exactly one stack must start, got $(line_count "$fixture/starts")"
grep -q 'fake stack started' "$fixture/stack.log" \
  || fail_test 'the second invocation truncated the log of the stack it waited for'
supervisor="$(last_line "$fixture/starts")"
kill -0 "$supervisor" 2>/dev/null \
  || fail_test 'the ready stack must keep running after the launcher returns'

# B: `down` stops the supervisor, so the service it supervises is not restarted.
service="$(last_line "$fixture/services")"
services_before="$(line_count "$fixture/services")"
down_output="$("$ROOT/company-os" down)" || fail_test 'company-os down failed'
[[ "$down_output" == "company-os: stopped" ]] || fail_test "unexpected down output: $down_output"
sleep 0.5
! kill -0 "$supervisor" 2>/dev/null || fail_test 'company-os down left the supervisor running'
! kill -0 "$service" 2>/dev/null || fail_test 'company-os down left the supervised service running'
[[ "$(line_count "$fixture/services")" == "$services_before" ]] \
  || fail_test 'the supervisor restarted a service after company-os down'
[[ ! -e "$stack_pid_file" ]] || fail_test 'company-os down left a stale stack record'

# C: services that never answer fail within the budget and are stopped.
rm -f "$fixture/healthy"
set +e
HSM_AGENTCHAT_WAIT_SECS=2 HSM_TEST_BUILD_SECS=0 HSM_TEST_NEVER_HEALTHY=1 \
  "$ROOT/company-os" up >"$fixture/timeout.out" 2>"$fixture/timeout.err"
timeout_status=$?
set -e
[[ "$timeout_status" == "1" ]] || fail_test "a start that never answers must exit 1, got $timeout_status"
grep -q 'did not answer within 2s' "$fixture/timeout.err" \
  || fail_test "timeout message missing: $(cat "$fixture/timeout.err")"
timed_out="$(last_line "$fixture/starts")"
timed_out_service="$(last_line "$fixture/services")"
! kill -0 "$timed_out" 2>/dev/null || fail_test 'a timed-out start left its supervisor running'
! kill -0 "$timed_out_service" 2>/dev/null || fail_test 'a timed-out start left its service running'

# D: an interrupt while the stack is still preparing stops the whole stack.
# Job control puts the launcher in its own process group so SIGINT reaches it
# the way a terminal Ctrl-C does.
starts_before="$(line_count "$fixture/starts")"
set -m
HSM_AGENTCHAT_WAIT_SECS=2 HSM_TEST_BUILD_SECS=30 \
  bash "$ROOT/scripts/company-os-agentchat.sh" >"$fixture/interrupt.out" 2>"$fixture/interrupt.err" &
interrupted=$!
set +m
for _ in $(seq 1 100); do
  [[ "$(line_count "$fixture/starts")" -gt "$starts_before" ]] && break
  sleep 0.05
done
[[ "$(line_count "$fixture/starts")" -gt "$starts_before" ]] || fail_test 'the interrupted launcher never started its stack'
building="$(last_line "$fixture/starts")"
kill -INT -- "-$interrupted"
wait "$interrupted" 2>/dev/null || true
sleep 0.3
! kill -0 "$building" 2>/dev/null || fail_test 'an interrupted launcher left its stack building'
for pid in $(pgrep -f "sleep 30" 2>/dev/null || true); do
  if [[ "$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d '[:space:]')" == "$building" ]]; then
    fail_test 'an interrupted launcher left its build step running'
  fi
done

# E: a supervisor this launcher did not record (started by company-os-up.sh
# directly, or by a launcher from before the stack record existed) is found
# through the singleton lock it owns, and `down` stops it and what it supervises.
mkdir -p "$fixture/direct" "$fixture/direct-lock"
cat >"$fixture/direct/company-os-up.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$$" >"${HSM_TEST_DIRECT_LOCK:?}/owner.pid"
start_service() {
  sleep 1000 &
  service_pid=$!
  printf '%s\n' "$service_pid" >>"${HSM_TEST_SERVICE_PIDS:?}"
}
start_service
while :; do
  kill -0 "$service_pid" 2>/dev/null || start_service
  sleep 0.1
done
SH
chmod +x "$fixture/direct/company-os-up.sh"
services_before="$(line_count "$fixture/services")"
set -m
HSM_TEST_DIRECT_LOCK="$fixture/direct-lock" "$fixture/direct/company-os-up.sh" >/dev/null 2>&1 &
direct=$!
set +m
printf '%s\n' "$direct" >>"$fixture/starts"
wait_for_file "$fixture/direct-lock/owner.pid" || fail_test 'the direct supervisor never recorded its lock'
for _ in $(seq 1 100); do
  [[ "$(line_count "$fixture/services")" -gt "$services_before" ]] && break
  sleep 0.05
done
direct_service="$(last_line "$fixture/services")"
services_before="$(line_count "$fixture/services")"
[[ ! -e "$stack_pid_file" ]] || fail_test 'scenario E needs a stack this launcher did not record'
down_output="$(HSM_COMPANY_OS_LAUNCHER_LOCK_DIR_OVERRIDE="$fixture/direct-lock" "$ROOT/company-os" down)" \
  || fail_test 'company-os down failed for a lock-owning supervisor'
[[ "$down_output" == "company-os: stopped" ]] || fail_test "unexpected down output: $down_output"
sleep 0.5
! kill -0 "$direct" 2>/dev/null || fail_test 'company-os down left the lock-owning supervisor running'
! kill -0 "$direct_service" 2>/dev/null || fail_test 'company-os down left the lock owner service running'
[[ "$(line_count "$fixture/services")" == "$services_before" ]] \
  || fail_test 'the lock-owning supervisor restarted a service after company-os down'

echo 'Company OS launcher lifecycle: PASS'
