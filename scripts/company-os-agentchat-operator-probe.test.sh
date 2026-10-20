#!/usr/bin/env bash
# The desktop launcher must pass readiness when the Console's operator routes fail
# closed. company-os-up.sh generates OPERATOR_SECRET into a mode-0600 file and the
# Console answers 401 to /api/agent-chat-runtime without it; an unauthenticated
# probe never sees the workspace as ready and the launcher stops the stack.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/company-os-operator-probe-test.XXXXXX")"
secret="operator-probe-test-$$-$RANDOM"

cleanup() {
  local pid_file="$fixture/home/company-os-41022.stack.pid" pid
  if [[ -f "$pid_file" ]]; then
    IFS= read -r pid <"$pid_file" || true
    [[ -z "$pid" ]] || kill -TERM -- "-$pid" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
  fi
  rm -rf -- "$fixture"
}
trap cleanup EXIT

mkdir -p "$fixture/bin" "$fixture/home"

# Fake curl: the API health answers; the web runtime answers only to the operator
# bearer, read from a header file (-H @-). A secret on argv fails the test.
cat >"$fixture/bin/curl" <<'SH'
#!/usr/bin/env bash
set -uo pipefail
url="" headers=""
for arg in "$@"; do
  if [[ "$arg" == *"${HSM_TEST_OPERATOR_SECRET:?}"* ]]; then
    : >"${HSM_TEST_ARGV_LEAK:?}"
    exit 99
  fi
  [[ "$arg" == http://* ]] && url="$arg"
done
for ((i = 1; i <= $#; i++)); do
  if [[ "${!i}" == "-H" ]]; then
    next=$((i + 1))
    if [[ "${!next}" == "@-" ]]; then
      headers="$(cat)"
    fi
  fi
done
case "$url" in
  */api/company/health) exit 0 ;;
  */api/agent-chat-runtime)
    [[ -f "${HSM_TEST_STACK_MARKER:?}" ]] || exit 7
    [[ "$headers" == "Authorization: Bearer ${HSM_TEST_OPERATOR_SECRET}" ]] && exit 0
    exit 22 ;;
  *) exit 7 ;;
esac
SH
chmod +x "$fixture/bin/curl"

# Fake stack: writes the operator secret the way company-os-operator-auth.sh does.
cat >"$fixture/fake-stack.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
(umask 077; printf '%s\n' "${HSM_TEST_OPERATOR_SECRET:?}" >"${HSMII_HOME:?}/company-os-operator.secret")
: >"${HSM_TEST_STACK_MARKER:?}"
trap 'exit 0' INT TERM
while :; do
  sleep 0.1
done
SH
chmod +x "$fixture/fake-stack.sh"

env -u OPERATOR_SECRET -u HSM_OPERATOR_SECRET -u HSM_OPERATOR_SECRET_FILE -u HSM_COMPANY_OS_AUTH_HOME \
  PATH="$fixture/bin:$PATH" \
  HSMII_HOME="$fixture/home" \
  HSM_AGENTCHAT_START_POSTGRES=0 \
  HSM_AGENTCHAT_WAIT_SECS=5 \
  HSM_AGENTCHAT_PROBE_TIMEOUT_SECS=1 \
  HSM_AGENTCHAT_STACK_COMMAND="$fixture/fake-stack.sh" \
  HSM_AGENTCHAT_STACK_LOG="$fixture/stack.log" \
  HSM_CONSOLE_PORT=41022 \
  HSM_COMPANY_CONSOLE_PORT=41023 \
  HSM_TEST_OPERATOR_SECRET="$secret" \
  HSM_TEST_STACK_MARKER="$fixture/stack-started" \
  HSM_TEST_ARGV_LEAK="$fixture/argv-leak" \
  bash "$ROOT/scripts/company-os-agentchat.sh" --no-open >"$fixture/output.log" 2>&1 &
launcher_pid=$!

# The launcher stays resident after reporting ready; without operator credentials it
# instead gives up after HSM_AGENTCHAT_WAIT_SECS and exits.
ready=0
for _ in $(seq 1 150); do
  if grep -q '^company-os: http://127.0.0.1:41023/' "$fixture/output.log" 2>/dev/null; then
    ready=1
    break
  fi
  kill -0 "$launcher_pid" 2>/dev/null || break
  sleep 0.1
done
kill "$launcher_pid" 2>/dev/null || true
wait "$launcher_pid" 2>/dev/null || true

if [[ -f "$fixture/argv-leak" ]]; then
  echo "FAIL: the operator secret was passed to curl on argv" >&2
  exit 1
fi
if [[ "$ready" != "1" ]]; then
  echo "FAIL: launcher did not report ready behind fail-closed operator auth" >&2
  sed 's/^/  /' "$fixture/output.log" >&2
  exit 1
fi
echo "company-os-agentchat operator-probe test passed"
