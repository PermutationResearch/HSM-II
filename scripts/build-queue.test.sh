#!/usr/bin/env bash
# Contract for scripts/build-queue.sh and its cargo-reliable.sh wiring:
# one build at a time, FIFO turns, dead holders reclaimed, bounded waits.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-build-queue-test.XXXXXX")"
pids=()
cleanup() {
  for pid in ${pids[@]+"${pids[@]}"}; do kill "${pid}" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

export HSM_BUILD_QUEUE_DIR="${TMP_DIR}/queue"
export HSM_BUILD_QUEUE_POLL_SECS=0.1
# Never evict real build caches from a test run.
export HSM_BUILD_QUEUE_MAKE_ROOM=0
unset HSM_BUILD_QUEUE HSM_BUILD_QUEUE_TICKET HSM_BUILD_QUEUE_TIMEOUT_SECS
QUEUE="${ROOT}/scripts/build-queue.sh"
LOG="${TMP_DIR}/events.log"
: >"${LOG}"

fail() {
  printf 'build-queue contract failed: %s\n' "$*" >&2
  printf -- '--- events ---\n' >&2
  cat "${LOG}" >&2
  printf -- '--- status ---\n' >&2
  bash "${QUEUE}" status >&2 || true
  exit 1
}

# Process start-up is slow on a loaded macOS host (security scanning of each
# exec), so positive waits get a generous budget; negative checks use fixed
# sleeps and still fail fast.
WAIT_TICKS=$((${HSM_QUEUE_TEST_WAIT_SECS:-60} * 10))
wait_for() { # wait_for <description> <command...>
  local description="$1" i
  shift
  for i in $(seq 1 "${WAIT_TICKS}"); do
    "$@" && return 0
    sleep 0.1
  done
  fail "timed out waiting for ${description}"
}

waiting_count() {
  bash "${QUEUE}" status | grep -c '^  #' || true
}

waiting_is() {
  [[ "$(waiting_count)" == "$1" ]]
}

# A fake build: log start, wait for its release file, log end.
cat >"${TMP_DIR}/fake-build" <<'EOF'
#!/usr/bin/env bash
printf 'start %s\n' "$1" >>"$2"
while [[ ! -e "$3" ]]; do sleep 0.05; done
printf 'end %s\n' "$1" >>"$2"
EOF
chmod +x "${TMP_DIR}/fake-build"

# 1. While A builds, B and C queue in arrival order and never overlap A.
bash "${QUEUE}" run -- "${TMP_DIR}/fake-build" A "${LOG}" "${TMP_DIR}/release-A" 2>/dev/null &
pids+=($!)
wait_for "A to start" grep -qx 'start A' "${LOG}"
bash "${QUEUE}" run -- "${TMP_DIR}/fake-build" B "${LOG}" "${TMP_DIR}/release-B" 2>"${TMP_DIR}/B.err" &
pids+=($!)
wait_for "B to queue" waiting_is 1
bash "${QUEUE}" run -- "${TMP_DIR}/fake-build" C "${LOG}" "${TMP_DIR}/release-C" 2>/dev/null &
pids+=($!)
wait_for "C to queue" waiting_is 2

status="$(bash "${QUEUE}" status)"
grep -q '^  building .*fake-build A' <<<"${status}" || fail "status must show A building; got: ${status}"
grep -q '^  #1 .*fake-build B' <<<"${status}" || fail "status must show B first in line; got: ${status}"
grep -q '^  #2 .*fake-build C' <<<"${status}" || fail "status must show C second in line; got: ${status}"
grep -q 'machine busy, waiting #1 in line; building: .*fake-build A' "${TMP_DIR}/B.err" ||
  fail "B must say it is waiting behind A; got: $(cat "${TMP_DIR}/B.err")"
sleep 0.5
[[ "$(cat "${LOG}")" == 'start A' ]] || fail "B or C started while A held the machine"

touch "${TMP_DIR}/release-A"
wait_for "B to start" grep -qx 'start B' "${LOG}"
sleep 0.5
grep -qx 'start C' "${LOG}" && fail "C started while B held the machine"
touch "${TMP_DIR}/release-B" "${TMP_DIR}/release-C"
wait "${pids[@]}"
pids=()
expected=$'start A\nend A\nstart B\nend B\nstart C\nend C'
[[ "$(cat "${LOG}")" == "${expected}" ]] || fail "builds must run one at a time in arrival order"

# 2. A holder that died without cleanup does not block the next build.
sh -c 'exit 0' &
dead_pid=$!
wait "${dead_pid}"
dead_ticket="$(printf '%012d-%010d' "$(date +%s)" "${dead_pid}")"
printf '%s\n' "${dead_pid}" "" "$(date +%s)" /nowhere "cargo build" >"${HSM_BUILD_QUEUE_DIR}/tickets/${dead_ticket}"
ln -sfn "${dead_ticket}" "${HSM_BUILD_QUEUE_DIR}/slot"
HSM_BUILD_QUEUE_TIMEOUT_SECS=5 bash "${QUEUE}" run -- true ||
  fail "a dead holder's slot must be reclaimed"

# 3. A bounded wait gives up with EX_TEMPFAIL instead of hanging an agent.
: >"${LOG}"
rm -f "${TMP_DIR}/release-A"
bash "${QUEUE}" run -- "${TMP_DIR}/fake-build" A "${LOG}" "${TMP_DIR}/release-A" 2>/dev/null &
pids+=($!)
wait_for "A to start" grep -qx 'start A' "${LOG}"
set +e
HSM_BUILD_QUEUE_TIMEOUT_SECS=1 bash "${QUEUE}" run -- true 2>/dev/null
timeout_status=$?
set -e
[[ "${timeout_status}" == 75 ]] || fail "timed-out wait must exit 75; got ${timeout_status}"
[[ "$(waiting_count)" == 0 ]] || fail "a timed-out waiter must leave the line"

touch "${TMP_DIR}/release-A"
wait "${pids[@]}"
pids=()

# 4. A build started by the holder (nested cargo-reliable) does not deadlock.
nested="$(HSM_BUILD_QUEUE_TIMEOUT_SECS=2 bash "${QUEUE}" run -- \
  bash "${QUEUE}" run -- echo nested-ok 2>&1)" || fail "nested build deadlocked: ${nested}"
[[ "${nested}" == nested-ok ]] || fail "nested build must run inside the holder's slot; got: ${nested}"

# 5. cargo-reliable.sh queues compiles, skips cheap commands, and frees the
#    slot after `cargo run` has built but before the program runs.
mkdir -p "${TMP_DIR}/bin"
cat >"${TMP_DIR}/bin/cargo" <<EOF
#!/usr/bin/env bash
if [[ "\$1" == run ]]; then
  bash "${QUEUE}" status >>"${LOG}"
fi
printf 'cargo %s\n' "\$*" >>"${LOG}"
EOF
chmod +x "${TMP_DIR}/bin/cargo"
: >"${LOG}"
rm -f "${TMP_DIR}/release-A"
bash "${QUEUE}" run -- "${TMP_DIR}/fake-build" A "${LOG}" "${TMP_DIR}/release-A" 2>/dev/null &
pids+=($!)
wait_for "A to start" grep -qx 'start A' "${LOG}"
PATH="${TMP_DIR}/bin:${PATH}" bash "${ROOT}/scripts/cargo-reliable.sh" --version
grep -qx 'cargo --version' "${LOG}" || fail "cargo --version must not wait for the build slot"
PATH="${TMP_DIR}/bin:${PATH}" bash "${ROOT}/scripts/cargo-reliable.sh" check --lib 2>/dev/null &
pids+=($!)
wait_for "cargo check to queue" waiting_is 1
grep -qx 'cargo check --lib' "${LOG}" && fail "cargo check ran while A held the machine"
touch "${TMP_DIR}/release-A"
wait_for "cargo check to run" grep -qx 'cargo check --lib' "${LOG}"
wait "${pids[@]}"
pids=()

: >"${LOG}"
PATH="${TMP_DIR}/bin:${PATH}" bash "${ROOT}/scripts/cargo-reliable.sh" run --bin hsm-eval -- --flag
expected="cargo build --bin hsm-eval
build queue: ${HSM_BUILD_QUEUE_DIR}
  idle
cargo run --bin hsm-eval -- --flag"
[[ "$(cat "${LOG}")" == "${expected}" ]] || fail "cargo run must build under the slot and run after releasing it"

# 6. HSM_BUILD_QUEUE=0 opts out entirely.
: >"${LOG}"
rm -f "${TMP_DIR}/release-A"
bash "${QUEUE}" run -- "${TMP_DIR}/fake-build" A "${LOG}" "${TMP_DIR}/release-A" 2>/dev/null &
pids+=($!)
wait_for "A to start" grep -qx 'start A' "${LOG}"
HSM_BUILD_QUEUE=0 PATH="${TMP_DIR}/bin:${PATH}" bash "${ROOT}/scripts/cargo-reliable.sh" check --lib
grep -qx 'cargo check --lib' "${LOG}" || fail "HSM_BUILD_QUEUE=0 must build without waiting"
touch "${TMP_DIR}/release-A"
wait "${pids[@]}"
pids=()

# Include the sandbox process-probe regression in this public test entry point.
bash "${ROOT}/scripts/build-queue-permission.test.sh"

printf 'build-queue contract passed\n'
