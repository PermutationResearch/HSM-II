#!/usr/bin/env bash
# `company-os open` must open the workspace already signed in when the Console's
# operator routes fail closed: it trades the operator secret for a one-time ticket
# and opens the login page on that ticket. The secret must never reach argv or the
# URL, nothing may be started, and a Console that issues no ticket still opens.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/company-os-open-signed-in-test.XXXXXX")"
secret="operator-open-test-$$-$RANDOM"
ticket="T1cket_0123456789-abcdefghijklmnopqrstuvwxyz"
finished=0
# A shell error must not end the test quietly with status 0.
trap 'rm -rf -- "$fixture"; [[ "$finished" == "1" ]] || exit 1' EXIT

mkdir -p "$fixture/bin" "$fixture/home"
(umask 077; printf '%s\n' "$secret" >"$fixture/home/company-os-operator.secret")

# Fake curl: both health checks answer the operator bearer read from stdin
# (-H @-); the session route issues a ticket for it. A secret on argv fails.
cat >"$fixture/bin/curl" <<'SH'
#!/usr/bin/env bash
set -uo pipefail
url="" headers="" body=""
for arg in "$@"; do
  if [[ "$arg" == *"${HSM_TEST_OPERATOR_SECRET:?}"* ]]; then
    : >"${HSM_TEST_ARGV_LEAK:?}"
    exit 99
  fi
  [[ "$arg" == http://* ]] && url="$arg"
done
for ((i = 1; i <= $#; i++)); do
  next=$((i + 1))
  if [[ "${!i}" == "-H" && "${!next}" == "@-" ]]; then headers="$(cat)"; fi
  if [[ "${!i}" == "-d" ]]; then body="${!next}"; fi
done
authorized=0
[[ "$headers" == "Authorization: Bearer ${HSM_TEST_OPERATOR_SECRET}" ]] && authorized=1
case "$url" in
  */api/company/health) [[ "${HSM_TEST_STACK:-up}" == "up" ]] && exit 0; exit 7 ;;
  */api/agent-chat-runtime) [[ "${HSM_TEST_STACK:-up}" == "up" && "$authorized" == "1" ]] && exit 0; exit 22 ;;
  */api/operator-session)
    [[ "${HSM_TEST_TICKETS:-on}" == "on" && "$authorized" == "1" && "$body" == '{"mode":"ticket"}' ]] || exit 22
    printf '{"ok":true,"ticket":"%s","expires_in":60}' "${HSM_TEST_TICKET:?}"
    exit 0 ;;
  *) exit 7 ;;
esac
SH

# Fake browser opener: records what it was asked to open.
cat >"$fixture/bin/open" <<'SH'
#!/usr/bin/env bash
if [[ "$*" == *"${HSM_TEST_OPERATOR_SECRET:?}"* ]]; then : >"${HSM_TEST_ARGV_LEAK:?}"; fi
printf '%s\n' "$*" >>"${HSM_TEST_OPENED:?}"
SH
chmod +x "$fixture/bin/curl" "$fixture/bin/open"

open_flags=()
launch() {
  env -u OPERATOR_SECRET -u HSM_OPERATOR_SECRET -u HSM_OPERATOR_SECRET_FILE -u HSM_COMPANY_OS_AUTH_HOME \
    PATH="$fixture/bin:$PATH" \
    HSMII_HOME="$fixture/home" \
    HSM_AGENTCHAT_PROBE_TIMEOUT_SECS=1 \
    HSM_AGENTCHAT_STACK_COMMAND="$fixture/must-not-start.sh" \
    HSM_AGENTCHAT_STACK_LOG="$fixture/stack.log" \
    HSM_CONSOLE_PORT=41032 \
    HSM_COMPANY_CONSOLE_PORT=41033 \
    HSM_TEST_OPERATOR_SECRET="$secret" \
    HSM_TEST_TICKET="$ticket" \
    HSM_TEST_ARGV_LEAK="$fixture/argv-leak" \
    HSM_TEST_OPENED="$fixture/opened" \
    "$@" bash "$ROOT/scripts/company-os" open ${open_flags[@]+"${open_flags[@]}"}
}

check() {
  local name="$1" want_status="$2" want_opened="$3" status=0 opened=""
  shift 3
  rm -f "$fixture/opened"
  launch "$@" >"$fixture/output.log" 2>&1 || status=$?
  [[ -f "$fixture/opened" ]] && opened="$(cat "$fixture/opened")"
  if [[ "$status" != "$want_status" || "$opened" != "$want_opened" ]]; then
    echo "FAIL: $name: exit $status, opened '${opened}'; wanted exit $want_status, opened '${want_opened}'" >&2
    sed 's/^/  /' "$fixture/output.log" >&2
    exit 1
  fi
}

check "signs the browser in with a one-time ticket" 0 \
  "http://127.0.0.1:41033/operator-login?ticket=${ticket}&next=/workspace/start" env
if ! grep -qx 'company-os: http://127.0.0.1:41033/workspace/start' "$fixture/output.log"; then
  echo "FAIL: the ready line must stay the plain workspace URL (no ticket in output)" >&2
  exit 1
fi
rm -f "$fixture/opened"
open_flags=(--print-url)
printed="$(launch env 2>&1)"
open_flags=()
if [[ "$printed" != "http://127.0.0.1:41033/operator-login?ticket=${ticket}&next=/workspace/start" || -f "$fixture/opened" ]]; then
  echo "FAIL: --print-url must print only the signed-in link and open nothing; got '${printed}'" >&2
  exit 1
fi
check "a Console that issues no ticket still opens" 0 \
  "http://127.0.0.1:41033/workspace/start" env HSM_TEST_TICKETS=off
check "a path the login page would not return to opens unsigned" 0 \
  "http://127.0.0.1:41033/console" env HSM_AGENTCHAT_OPEN_PATH=/console
check "a stopped workspace is reported and nothing opens or starts" 1 "" env HSM_TEST_STACK=down

if [[ -f "$fixture/argv-leak" ]]; then
  echo "FAIL: the operator secret was passed on argv" >&2
  exit 1
fi
if [[ -e "$fixture/stack.log" ]] && grep -q . "$fixture/stack.log"; then
  echo "FAIL: 'open' started or stopped services" >&2
  exit 1
fi
finished=1
echo "company-os open signed-in test passed"
