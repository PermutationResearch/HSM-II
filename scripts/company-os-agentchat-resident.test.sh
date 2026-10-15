#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/company-os-resident-test.XXXXXX")"
launcher_pid=""

cleanup() {
  if [[ -n "$launcher_pid" ]] && kill -0 "$launcher_pid" 2>/dev/null; then
    kill "$launcher_pid" 2>/dev/null || true
    wait "$launcher_pid" 2>/dev/null || true
  fi
  rm -rf -- "$fixture"
}
trap cleanup EXIT

mkdir -p "$fixture/bin"
cat >"$fixture/bin/curl" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [[ -f "${HSM_TEST_STACK_MARKER:?}" ]]; then
  exit 0
fi
count=0
if [[ -f "${HSM_TEST_CURL_STATE:?}" ]]; then
  IFS= read -r count <"$HSM_TEST_CURL_STATE"
fi
count=$((count + 1))
printf '%s\n' "$count" >"$HSM_TEST_CURL_STATE"
(( count <= 4 ))
SH
chmod +x "$fixture/bin/curl"

cat >"$fixture/fake-stack.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
: >"${HSM_TEST_STACK_MARKER:?}"
trap 'exit 0' INT TERM
while :; do
  sleep 0.1
done
SH
chmod +x "$fixture/fake-stack.sh"

PATH="$fixture/bin:$PATH" \
HSMII_HOME="$fixture/home" \
HSM_AGENTCHAT_START_POSTGRES=0 \
HSM_AGENTCHAT_STAY_RESIDENT=1 \
HSM_AGENTCHAT_RESIDENT_FAILURE_THRESHOLD=1 \
HSM_AGENTCHAT_RESIDENT_POLL_SECS=0.05 \
HSM_AGENTCHAT_PROBE_TIMEOUT_SECS=1 \
HSM_AGENTCHAT_STACK_COMMAND="$fixture/fake-stack.sh" \
HSM_CONSOLE_PORT=41001 \
HSM_COMPANY_CONSOLE_PORT=41002 \
HSM_TEST_CURL_STATE="$fixture/curl-count" \
HSM_TEST_STACK_MARKER="$fixture/stack-started" \
bash "$ROOT/scripts/company-os-agentchat.sh" --no-open >"$fixture/output.log" 2>&1 &
launcher_pid=$!

for _ in $(seq 1 80); do
  [[ -f "$fixture/stack-started" ]] && break
  kill -0 "$launcher_pid" 2>/dev/null || break
  sleep 0.05
done

[[ -f "$fixture/stack-started" ]] || {
  cat "$fixture/output.log" >&2
  echo "resident launcher did not take over after the reused stack disappeared" >&2
  exit 1
}

grep -q "Reused Company OS stack became unhealthy" "$fixture/output.log"
echo "Company OS resident launcher recovery: PASS"
