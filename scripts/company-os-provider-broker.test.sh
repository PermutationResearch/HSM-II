#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BROKER="$ROOT/scripts/company-os-provider-broker"
TEST_TMP="$(mktemp -d)"
trap 'rm -rf "$TEST_TMP"' EXIT

mkdir -p "$TEST_TMP/bin" "$TEST_TMP/home" "$TEST_TMP/codex" "$TEST_TMP/claude"
mkdir -p "$TEST_TMP/home/.pi/agent"
printf '%s\n' '{"test_provider_login":"must-remain-private"}' >"$TEST_TMP/home/.pi/agent/auth.json"
chmod 600 "$TEST_TMP/home/.pi/agent/auth.json"
cat >"$TEST_TMP/codex/auth.json" <<'EOF'
{"auth_mode":"chat","tokens":{"access_token":"e30.eyJleHAiOjQwMDAwMDAwMDB9.sig","refresh_token":"refresh-test","account_id":"00000000-0000-4000-8000-000000000003"}}
EOF
cat >"$TEST_TMP/claude/.credentials.json" <<'EOF'
{"claudeAiOauth":{"accessToken":"sk-ant-oat-anthropic-token-test","refreshToken":"refresh-must-not-copy","expiresAt":4000000000000}}
EOF
cat >"$TEST_TMP/provider.env" <<'EOF'
OPENAI_API_KEY=provider-secret
OPENROUTER_API_KEY=openrouter-provider-secret
HSM_COMPANY_API_BEARER_TOKEN=company-secret-must-not-cross
COMPANY_OS_BROKER_MCP_TOOLS=company_os_health,company_os_dashboard
touch "$TEST_TMP/should-not-run"
EOF
apply_fake_adapter() {
  local path="$1"
  cat >"$path" <<'EOF'
#!/bin/bash
set -euo pipefail
if [[ "${1:-}" == "auth-broker" && "${2:-}" == "import" ]]; then
  auth_file="${3:-}"
  [[ -f "$auth_file" ]] || exit 1
  /usr/bin/python3 - "$auth_file" <<'PY'
import json
import stat
import sys
document = json.load(open(sys.argv[1], encoding="utf-8"))
assert document["type"] == "codex"
assert document["account_id"] == "00000000-0000-4000-8000-000000000003"
assert document["access_token"] and document["refresh_token"]
assert stat.S_IMODE(__import__("os").stat(sys.argv[1]).st_mode) == 0o600
PY
  touch "$(dirname "$0")/import-seen"
  exit 0
fi
if [[ "$*" == "usage --json --provider openai-codex --redact" ]]; then
  if [[ -e "$(dirname "$0")/usage-exhausted" ]]; then
    printf '%s\n' '{"reports":[{"provider":"openai-codex","limits":[{"status":"exhausted","window":{"resetsAt":1787456934000}}],"metadata":{"allowed":false,"limitReached":true}}]}'
  else
    printf '%s\n' '{"reports":[{"provider":"openai-codex","limits":[{"status":"ok"}],"metadata":{"allowed":true,"limitReached":false}}]}'
  fi
  exit 0
fi
if [[ "$*" == "usage --json --provider anthropic --redact" ]]; then
  printf '%s\n' '{"reports":[{"provider":"anthropic","limits":[{"status":"ok"}],"metadata":{"allowed":true,"limitReached":false}}]}'
  exit 0
fi
if [[ "$*" == *"fault/provider-error"* ]]; then
  echo 'synthetic provider transport failure' >&2
  exit 42
fi
printf 'adapter provider=%s model=%s company=%s principal=%s scopes=%s run=%s args=%s\n' \
  "${COMPANY_OS_BROKER_PROVIDER:-absent}" \
  "${COMPANY_OS_BROKER_MODEL:-absent}" \
  "${COMPANY_OS_BROKER_COMPANY_ID:-absent}" \
  "${COMPANY_OS_BROKER_PRINCIPAL:-absent}" \
  "${COMPANY_OS_BROKER_SCOPES:-absent}" \
  "${COMPANY_OS_BROKER_RUN_ID:-absent}" \
  "$*"
printf 'provider_key=%s company_token=%s\n' \
  "${OPENAI_API_KEY:+present}" "${HSM_COMPANY_API_BEARER_TOKEN:+present}"
printf 'openrouter_key=%s gemini_key=%s xai_key=%s\n' \
  "${OPENROUTER_API_KEY:+present}" "${GEMINI_API_KEY:+present}" "${XAI_API_KEY:+present}"
printf 'anthropic_oauth=%s anthropic_api=%s\n' \
  "${ANTHROPIC_OAUTH_TOKEN:+present}" "${ANTHROPIC_API_KEY:+present}"
printf 'omp_agent=%s codex_home=%s\n' \
  "${PI_CODING_AGENT_DIR:-absent}" "${CODEX_HOME:-absent}"
printf 'provider_home=%s company_auth_home=%s\n' \
  "${HOME:-absent}" "${HSM_COMPANY_OS_AUTH_HOME:-absent}"
EOF
  chmod +x "$path"
}
apply_fake_adapter "$TEST_TMP/bin/omp"
cat >"$TEST_TMP/bin/security" <<'EOF'
#!/bin/bash
exit 44
EOF
chmod +x "$TEST_TMP/bin/security"
mkdir -p "$TEST_TMP/pi-mcp-adapter"
printf '%s\n' 'export default function companyOsPiMcp() {}' >"$TEST_TMP/pi-mcp-adapter/index.ts"
cat >"$TEST_TMP/bin/pi" <<'EOF'
#!/bin/bash
set -euo pipefail
[[ "$*" == --no-extensions\ --extension* ]]
config="${PI_CODING_AGENT_DIR:-}/mcp.json"
session=""
model=""
previous=""
for argument in "$@"; do
  case "$previous" in
    --session) session="$argument" ;;
    --model) model="$argument" ;;
  esac
  previous="$argument"
done
[[ "$*" != *"--mcp-config"* ]]
[[ -f "$config" && -f "$session" ]]
[[ "$model" == "${COMPANY_OS_TEST_EXPECTED_MODEL:-openrouter/stealth/ox-alpha}" ]]
[[ -f "${PI_CODING_AGENT_DIR:-}/auth.json" ]]
[[ -f "${PI_CODING_AGENT_DIR:-}/mcp.json" ]] || {
  echo 'governed Pi MCP config is missing from the isolated agent directory' >&2
  exit 1
}
[[ "$PWD" != "${COMPANY_OS_TEST_EXPECTED_WORKSPACE:-}" ]]
[[ ! -e "$PWD/.mcp.json" && ! -e "$PWD/.pi/mcp.json" ]]
/usr/bin/python3 - "$config" "$session" "${COMPANY_OS_TEST_EXPECTED_WORKSPACE:-}" "${PI_CODING_AGENT_DIR:-}/mcp.json" "${COMPANY_OS_TEST_EXPECTED_AUTH_HOME:-}" "${PI_CODING_AGENT_DIR:-}/auth.json" "${COMPANY_OS_TEST_EXPECTED_AUTH_PROVIDER:-none}" <<'PY'
import json
import pathlib
import sys
config = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
session = json.loads(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8"))
agent_config = json.loads(pathlib.Path(sys.argv[4]).read_text(encoding="utf-8"))
auth = json.loads(pathlib.Path(sys.argv[6]).read_text(encoding="utf-8"))
expected_auth_provider = sys.argv[7]
assert agent_config == config
server = config["mcpServers"]["company-os"]
assert config["settings"]["toolPrefix"] == "none"
assert server["directTools"] == ["company_os_health", "company_os_dashboard"]
assert server["exposeResources"] is False
assert server["env"]["HSM_COMPANY_OS_AUTH_HOME"] == sys.argv[5]
assert session["cwd"] == sys.argv[3]
assert session["version"] == 3
if expected_auth_provider == "none":
    assert auth == {}
else:
    assert list(auth) == [expected_auth_provider]
    assert auth[expected_auth_provider]["type"] == "api_key"
    assert "refresh" not in auth[expected_auth_provider]
PY
printf 'pi_args=%s\npi_agent=%s\npi_home=%s\npi_pwd=%s\n' \
  "$*" "${PI_CODING_AGENT_DIR:-absent}" "${HOME:-absent}" "$PWD"
EOF
chmod +x "$TEST_TMP/bin/pi"
cat >"$TEST_TMP/bin/pi-acp" <<'EOF'
#!/bin/bash
set -euo pipefail
[[ -x "${PI_ACP_PI_COMMAND:-}" ]]
"$PI_ACP_PI_COMMAND" --mode rpc
EOF
chmod +x "$TEST_TMP/bin/pi-acp"

company_id=00000000-0000-4000-8000-000000000001
run_id=00000000-0000-4000-8000-000000000002
common_binding_env=(
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=omp'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-test-attestation'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny'
)

assert_readiness() {
  local label="$1" harness="$2" selected_model="$3" expected_status="$4"
  local codex_dir="${5:-$TEST_TMP/codex}" claude_dir="${6:-$TEST_TMP/claude}"
  local readiness_output="$TEST_TMP/readiness-$label.json"
  env -i \
    "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
    "HOME=$TEST_TMP/home" \
    "CODEX_HOME=$codex_dir" \
    "CLAUDE_CONFIG_DIR=$claude_dir" \
    "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
    "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
    "$BROKER" --readiness "$harness" --model "$selected_model" >"$readiness_output"
  /usr/bin/python3 - "$readiness_output" "$harness" "$selected_model" "$expected_status" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
assert document["schema"] == "hsm.company_os.provider_readiness.v1"
assert document["harness"] == sys.argv[2]
assert document["model"] == sys.argv[3]
assert document["status"] == sys.argv[4]
assert isinstance(document["message"], str) and document["message"]
assert set(document) == {"schema", "harness", "model", "status", "message", "retryAt"}
PY
}

# Readiness is independent of Company OS admission: no grant metadata is
# present, yet every response is typed and contains no credential material.
assert_readiness openrouter pi openrouter/stealth/ox-alpha ready
assert_readiness codex-ready omp openai-codex/gpt-5.5 ready
assert_readiness claude-omp omp anthropic/claude-opus-4-7 ready
assert_readiness claude-pi-missing pi anthropic/claude-opus-4-7 login_required \
  "$TEST_TMP/codex" "$TEST_TMP/missing-claude"
touch "$TEST_TMP/bin/usage-exhausted"
assert_readiness codex-exhausted omp openai-codex/gpt-5.5 quota_exhausted
grep -q '"retryAt":"2026-08-23T03:48:54+00:00"' "$TEST_TMP/readiness-codex-exhausted.json"
rm -f "$TEST_TMP/bin/usage-exhausted"

env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai-codex/gpt-5.5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai-codex/gpt-5.5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai-codex/gpt-5.5' \
  "COMPANY_OS_BROKER_VALIDATE_ONLY=1" \
  "$BROKER" --provider omp --protocol acp

output="$TEST_TMP/output"
env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai/gpt-5.5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai/gpt-5.5' \
  "$BROKER" --provider omp --protocol acp >"$output"
grep -q 'adapter provider=absent model=absent company=absent principal=absent scopes=absent run=absent args=--model openai/gpt-5.5 acp' "$output"
grep -q 'provider_key=present company_token=' "$output"
grep -q 'omp_agent=absent codex_home=absent' "$output"
[[ ! -e "$TEST_TMP/should-not-run" ]]

openrouter_output="$TEST_TMP/openrouter-output"
env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openrouter/stealth/ox-alpha" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openrouter/stealth/ox-alpha' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openrouter/stealth/ox-alpha' \
  "$BROKER" --provider omp --protocol acp >"$openrouter_output"
grep -q 'args=--model openrouter/stealth/ox-alpha acp' "$openrouter_output"
grep -q '^openrouter_key=present gemini_key= xai_key=$' "$openrouter_output"
grep -q '^provider_key= company_token=$' "$openrouter_output"
grep -q '^anthropic_oauth= anthropic_api=$' "$openrouter_output"

rm -f "$TEST_TMP/bin/import-seen"
if env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "CODEX_HOME=$TEST_TMP/missing-codex" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai-codex/gpt-5.5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai-codex/gpt-5.5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai-codex/gpt-5.5' \
  "$BROKER" --provider omp --protocol acp >"$TEST_TMP/missing-codex-output" 2>"$TEST_TMP/missing-codex-error"; then
  echo 'expected a missing Codex subscription login to fail closed' >&2
  exit 1
fi
grep -q 'Codex subscription login' "$TEST_TMP/missing-codex-error"
[[ ! -s "$TEST_TMP/missing-codex-output" ]]
[[ ! -e "$TEST_TMP/bin/import-seen" ]]

mkdir -p "$TEST_TMP/malformed-codex"
printf '%s\n' '{"tokens":{"access_token":"not-a-jwt"}}' >"$TEST_TMP/malformed-codex/auth.json"
if env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "CODEX_HOME=$TEST_TMP/malformed-codex" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai-codex/gpt-5.5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai-codex/gpt-5.5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai-codex/gpt-5.5' \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider omp --protocol acp >"$TEST_TMP/malformed-codex-output" 2>"$TEST_TMP/malformed-codex-error"; then
  echo 'expected malformed Codex subscription auth to fail closed' >&2
  exit 1
fi
grep -q 'malformed or has no usable subscription token' "$TEST_TMP/malformed-codex-error"
[[ ! -s "$TEST_TMP/malformed-codex-output" ]]
[[ ! -e "$TEST_TMP/bin/import-seen" ]]
[[ -z "$(find "$TEST_TMP" -maxdepth 1 -type d -name 'company-os-omp-codex.*' -print -quit)" ]]

touch "$TEST_TMP/bin/usage-exhausted"
if env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "CODEX_HOME=$TEST_TMP/codex" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai-codex/gpt-5.5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai-codex/gpt-5.5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai-codex/gpt-5.5' \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider omp --protocol acp >"$TEST_TMP/exhausted-output" 2>"$TEST_TMP/exhausted-error"; then
  echo 'expected exhausted OMP Codex usage to fail before ACP startup' >&2
  exit 1
fi
grep -q 'Codex subscription usage is exhausted' "$TEST_TMP/exhausted-error"
[[ ! -s "$TEST_TMP/exhausted-output" ]]
[[ ! -e "$TEST_TMP/bin/import-seen" ]]
rm -f "$TEST_TMP/bin/usage-exhausted"

bridge_output="$TEST_TMP/bridge-output"
env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "CODEX_HOME=$TEST_TMP/codex" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai-codex/gpt-5.5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai-codex/gpt-5.5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai-codex/gpt-5.5' \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider omp --protocol acp >"$bridge_output"
[[ -e "$TEST_TMP/bin/import-seen" ]]
bridge_agent="$(sed -n 's/^omp_agent=\([^ ]*\) .*/\1/p' "$bridge_output")"
[[ -n "$bridge_agent" && "$bridge_agent" != absent && ! -e "$bridge_agent" ]]
grep -q 'codex_home=absent' "$bridge_output"
grep -q "company_auth_home=$TEST_TMP/home/.hsmii" "$bridge_output"
grep -q 'provider_key= company_token=' "$bridge_output"
[[ ! -e "$TEST_TMP/should-not-run" ]]
rm -f "$TEST_TMP/bin/import-seen"

late_model_output="$TEST_TMP/late-model-output"
late_model_error="$TEST_TMP/late-model-error"
if env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "CODEX_HOME=$TEST_TMP/codex" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider omp --protocol acp >"$late_model_output" 2>"$late_model_error"; then
  echo 'expected a missing selected model binding to fail closed' >&2
  exit 1
fi
grep -q 'server grant has no selected model binding' "$late_model_error"
[[ ! -s "$late_model_output" ]]
[[ ! -e "$TEST_TMP/bin/import-seen" ]]

claude_output="$TEST_TMP/claude-output"
env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "CLAUDE_CONFIG_DIR=$TEST_TMP/claude" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=anthropic/claude-opus-5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=anthropic/claude-opus-5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=anthropic/claude-opus-5' \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider omp --protocol acp >"$claude_output"
grep -q 'anthropic_oauth=present anthropic_api=' "$claude_output"
grep -q 'args=--model anthropic/claude-opus-5 acp' "$claude_output"

set +e
env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=fault/provider-error" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=fault/provider-error' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=fault/provider-error' \
  "$BROKER" --provider omp --protocol acp >"$TEST_TMP/provider-failure-output" 2>"$TEST_TMP/provider-failure-error"
provider_failure_status=$?
set -e
[[ "$provider_failure_status" -eq 42 ]]
grep -q 'synthetic provider transport failure' "$TEST_TMP/provider-failure-error"

if env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=codex" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai/gpt-5.5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai/gpt-5.5' \
  "COMPANY_OS_BROKER_VALIDATE_ONLY=1" \
  "$BROKER" --provider omp --protocol acp >"$TEST_TMP/mismatch" 2>&1; then
  echo 'expected provider mismatch to fail closed' >&2
  exit 1
fi
grep -q 'does not match' "$TEST_TMP/mismatch"

if env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:read" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai/gpt-5.5' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai/gpt-5.5' \
  "COMPANY_OS_BROKER_VALIDATE_ONLY=1" \
  "$BROKER" --provider omp --protocol acp >"$TEST_TMP/scope" 2>&1; then
  echo 'expected missing task scope to fail closed' >&2
  exit 1
fi
grep -q 'required company_os:tasks scope' "$TEST_TMP/scope"

run_pi_case() {
  local label="$1" selected_model="$2" expected_auth_provider="$3"
  local pi_output pi_agent pi_home
  pi_output="$TEST_TMP/pi-output-$label"
  env -i \
    "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
    "HOME=$TEST_TMP/home" \
    "CODEX_HOME=$TEST_TMP/codex" \
    "CLAUDE_CONFIG_DIR=$TEST_TMP/claude" \
    "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
    "COMPANY_OS_BROKER_PI_ACP_EXECUTABLE=$TEST_TMP/bin/pi-acp" \
    "COMPANY_OS_BROKER_PI_EXECUTABLE=$TEST_TMP/bin/pi" \
    "COMPANY_OS_BROKER_PI_MCP_EXTENSION=$TEST_TMP/pi-mcp-adapter/index.ts" \
    'COMPANY_OS_BROKER_MCP_TOOLS=company_os_health,company_os_dashboard' \
    'COMPANY_OS_BROKER_PROVIDER=pi' \
    "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
    'COMPANY_OS_BROKER_PRINCIPAL=test-owner' \
    'COMPANY_OS_BROKER_SCOPES=company_os:tasks' \
    "COMPANY_OS_BROKER_RUN_ID=$run_id" \
    "COMPANY_OS_BROKER_MODEL=$selected_model" \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=pi' \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=$selected_model" \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-pi-mcp-test' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny' \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=$selected_model" \
    "COMPANY_OS_TEST_EXPECTED_WORKSPACE=$ROOT" \
    "COMPANY_OS_TEST_EXPECTED_AUTH_HOME=$TEST_TMP/home/.hsmii" \
    "COMPANY_OS_TEST_EXPECTED_MODEL=$selected_model" \
    "COMPANY_OS_TEST_EXPECTED_AUTH_PROVIDER=$expected_auth_provider" \
    "TMPDIR=$TEST_TMP" \
    "$BROKER" --provider pi --protocol acp >"$pi_output"
  grep -q "^pi_args=--no-extensions --extension $TEST_TMP/pi-mcp-adapter/index.ts --session .* --model $selected_model --mode rpc$" "$pi_output"
  pi_agent="$(sed -n 's/^pi_agent=//p' "$pi_output")"
  [[ -n "$pi_agent" && "$pi_agent" != absent && ! -e "${pi_agent%/agent}" ]]
  pi_home="$(sed -n 's/^pi_home=//p' "$pi_output")"
  [[ -n "$pi_home" && "$pi_home" != "$TEST_TMP/home" && ! -e "${pi_home%/home}" ]]
  grep -q '^pi_pwd=.*/launch$' "$pi_output"
}

run_pi_case openrouter openrouter/stealth/ox-alpha none
run_pi_case codex openai-codex/gpt-5.5 openai-codex
run_pi_case claude anthropic/claude-opus-4-7 anthropic

for missing_case in codex claude; do
  case "$missing_case" in
    codex)
      missing_model='openai-codex/gpt-5.5'
      missing_codex="$TEST_TMP/missing-codex"
      missing_claude="$TEST_TMP/claude"
      ;;
    claude)
      missing_model='anthropic/claude-opus-4-7'
      missing_codex="$TEST_TMP/codex"
      missing_claude="$TEST_TMP/missing-claude"
      ;;
  esac
  if env -i \
    "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
    "HOME=$TEST_TMP/home" \
    "CODEX_HOME=$missing_codex" \
    "CLAUDE_CONFIG_DIR=$missing_claude" \
    "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
    "COMPANY_OS_BROKER_PI_ACP_EXECUTABLE=$TEST_TMP/bin/pi-acp" \
    "COMPANY_OS_BROKER_PI_EXECUTABLE=$TEST_TMP/bin/pi" \
    "COMPANY_OS_BROKER_PI_MCP_EXTENSION=$TEST_TMP/pi-mcp-adapter/index.ts" \
    'COMPANY_OS_BROKER_PROVIDER=pi' \
    "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
    'COMPANY_OS_BROKER_PRINCIPAL=test-owner' \
    'COMPANY_OS_BROKER_SCOPES=company_os:tasks' \
    "COMPANY_OS_BROKER_RUN_ID=$run_id" \
    "COMPANY_OS_BROKER_MODEL=$missing_model" \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=pi' \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=$missing_model" \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-pi-missing-login-test' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny' \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=$missing_model" \
    "TMPDIR=$TEST_TMP" \
    "$BROKER" --provider pi --protocol acp \
      >"$TEST_TMP/pi-missing-$missing_case-output" \
      2>"$TEST_TMP/pi-missing-$missing_case-error"; then
    echo "expected missing Pi $missing_case subscription login to fail closed" >&2
    exit 1
  fi
  grep -q 'selected Pi provider subscription is unavailable' "$TEST_TMP/pi-missing-$missing_case-error"
  [[ ! -s "$TEST_TMP/pi-missing-$missing_case-output" ]]
done

# Every admitted provider may launch the same scoped MCP sidecar. The sidecar
# must not even load provider credentials from the broker env file.
mcp_binding="$TEST_TMP/company.binding"
mcp_bearer="$TEST_TMP/company.bearer"
printf 'HSM_COMPANY_ID=%s\n' "$company_id" >"$mcp_binding"
printf '%s\n' 'test-bearer' >"$mcp_bearer"
chmod 600 "$mcp_binding" "$mcp_bearer"
cat >"$TEST_TMP/bin/company-os-mcp-test" <<'EOF'
#!/bin/bash
set -euo pipefail
printf 'scope=%s provider_key=%s company_token=%s audit_required=%s audit_path=%s\n' \
  "${HSM_COMPANY_OS_MCP_TOOLS:-absent}" \
  "${OPENAI_API_KEY:+present}" \
  "${HSM_COMPANY_API_BEARER_TOKEN:+present}" \
  "${HSM_COMPANY_OS_MCP_AUDIT_REQUIRED:-absent}" \
  "${HSM_COMPANY_OS_MCP_AUDIT_PATH:-absent}"
EOF
chmod +x "$TEST_TMP/bin/company-os-mcp-test"

for mcp_provider in claude-code codex pi omp openrouter; do
  mcp_output="$TEST_TMP/mcp-$mcp_provider"
  env -i \
    "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
    "HOME=$TEST_TMP/home" \
    "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
    "COMPANY_OS_BROKER_MCP_SERVER_EXECUTABLE=$TEST_TMP/bin/company-os-mcp-test" \
    "COMPANY_OS_BROKER_PROVIDER=$mcp_provider" \
    "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
    "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
    "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
    "COMPANY_OS_BROKER_RUN_ID=$run_id" \
    "COMPANY_OS_BROKER_MODEL=$mcp_provider/model" \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1' \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=$mcp_provider" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=$mcp_provider/model" \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-mcp-test' \
    'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny' \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=$mcp_provider/model" \
    "HSM_COMPANY_OS_BINDING_FILE=$mcp_binding" \
    "HSM_COMPANY_API_BEARER_FILE=$mcp_bearer" \
    "$BROKER" --mcp >"$mcp_output"
  grep -q "^scope=company_os_health,company_os_dashboard provider_key= company_token= audit_required=1 audit_path=$TEST_TMP/home/.hsmii/company-os/runs/$run_id.mcp.jsonl$" "$mcp_output"
done

echo 'company-os-provider-broker tests passed'
