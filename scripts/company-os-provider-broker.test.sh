#!/usr/bin/env bash
set -euo pipefail
# Broker credentials and referenced provider configuration must be private.
umask 077

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REAL_BROKER="$ROOT/scripts/company-os-provider-broker"
BROKER="$ROOT/scripts/company-os-provider-broker-test-signer"
REAL_NODE="$(command -v node 2>/dev/null || true)"
REAL_CARGO="$(command -v cargo 2>/dev/null || true)"
REAL_TOOLCHAIN_CARGO="$(rustup which cargo 2>/dev/null || true)"
REAL_TOOLCHAIN_RUSTC="$(rustup which rustc 2>/dev/null || true)"
REAL_CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
REAL_CLAUDE_ACP_LIB="$(find "$HOME/.npm/_npx" -path '*/node_modules/@agentclientprotocol/claude-agent-acp/dist/lib.js' -type f 2>/dev/null | head -1 || true)"
TEST_TMP="$(mktemp -d)"
TEST_TMP="$(cd "$TEST_TMP" && pwd -P)"
trap 'rm -rf "$TEST_TMP"' EXIT
TEST_COMMAND_RECEIPTS="$TEST_TMP/command-receipts"

mkdir -p "$TEST_TMP/bin" "$TEST_TMP/home/.cargo/bin" "$TEST_TMP/codex" "$TEST_TMP/claude"
mkdir -p "$TEST_TMP/home/.pi/agent"
mkdir -p "$TEST_TMP/home/.hsmii"
if [[ -z "$REAL_NODE" ]]; then
  echo 'company-os-provider-broker tests require Node.js' >&2
  exit 1
fi
if [[ -z "$REAL_CARGO" ]]; then
  echo 'company-os-provider-broker tests require Cargo' >&2
  exit 1
fi
if [[ -z "$REAL_TOOLCHAIN_CARGO" ]]; then
  echo 'company-os-provider-broker tests require a resolved Rust toolchain' >&2
  exit 1
fi
if [[ -z "$REAL_TOOLCHAIN_RUSTC" ]]; then
  echo 'company-os-provider-broker tests require a resolved Rust compiler' >&2
  exit 1
fi
TEST_PATH="$TEST_TMP/bin:$(dirname -- "$REAL_TOOLCHAIN_CARGO"):/usr/bin:/bin"
ln -s "$REAL_NODE" "$TEST_TMP/bin/node"
cat >"$TEST_TMP/bin/cargo" <<EOF
#!/usr/bin/env bash
set -euo pipefail
export CARGO_HOME=$(printf '%q' "$REAL_CARGO_HOME")
export TMPDIR="${TMPDIR:-/tmp}"
export RUSTC_WRAPPER=
export CARGO_NET_OFFLINE=true
export CARGO_PROFILE_DEV_DEBUG=0
if [[ -z "\${HSM_COMMAND_RECEIPT_DIR:-}" ]]; then
  export HSM_COMMAND_RECEIPT_DIR=$(printf '%q' "$TEST_COMMAND_RECEIPTS")
fi
exec $(printf '%q' "$REAL_TOOLCHAIN_CARGO") "\$@"
EOF
chmod +x "$TEST_TMP/bin/cargo"
ln -s "$TEST_TMP/bin/cargo" "$TEST_TMP/home/.cargo/bin/cargo"
ln -s "$REAL_TOOLCHAIN_RUSTC" "$TEST_TMP/home/.cargo/bin/rustc"
printf '%s\n' 'provider-broker-test-signing-secret' >"$TEST_TMP/home/.hsmii/company-os-api.bearer"
chmod 600 "$TEST_TMP/home/.hsmii/company-os-api.bearer"
printf '%s\n' '{"test_provider_login":"must-remain-private"}' >"$TEST_TMP/home/.pi/agent/auth.json"
chmod 600 "$TEST_TMP/home/.pi/agent/auth.json"
cat >"$TEST_TMP/codex/auth.json" <<'EOF'
{"auth_mode":"chat","tokens":{"access_token":"e30.eyJleHAiOjQwMDAwMDAwMDB9.sig","refresh_token":"refresh-test","account_id":"00000000-0000-4000-8000-000000000003"}}
EOF
cat >"$TEST_TMP/claude/.credentials.json" <<'EOF'
{"claudeAiOauth":{"accessToken":"sk-ant-oat-anthropic-token-test","refreshToken":"refresh-must-not-copy","expiresAt":4000000000000}}
EOF
# Saved logins whose short-lived access token lapsed: each CLI renews it from
# its refresh token on first use, so readiness must not report a missing login.
mkdir -p "$TEST_TMP/claude-lapsed" "$TEST_TMP/codex-lapsed"
cat >"$TEST_TMP/claude-lapsed/.credentials.json" <<'EOF'
{"claudeAiOauth":{"accessToken":"lapsed-claude-access-fixture","refreshToken":"refresh-held-by-cli","expiresAt":1000}}
EOF
# A JWT-shaped access token whose `exp` (1000) lapsed long ago, assembled at
# run time so no token-shaped literal sits in the source.
lapsed_codex_claims="$(printf '{"exp":1000}' | base64 | tr -d '=\n')"
printf '{"auth_mode":"chat","tokens":{"access_token":"e30.%s.sig","refresh_token":"refresh-held-by-cli","account_id":"00000000-0000-4000-8000-000000000003"}}\n' \
  "$lapsed_codex_claims" >"$TEST_TMP/codex-lapsed/auth.json"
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
if [[ "${1:-}" == "--version" ]]; then
  case "$(basename -- "$0")" in
    codex-acp) printf 'codex-acp %s\n' "${COMPANY_OS_TEST_ADAPTER_VERSION:-1.1.14}" ;;
    claude-agent-acp) printf '%s\n' "${COMPANY_OS_TEST_ADAPTER_VERSION:-0.66.0}" ;;
    *) exit 1 ;;
  esac
  exit 0
fi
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
  mkdir -p "${HOME:?}/.omp"
  touch "$(dirname "$0")/import-seen" "$HOME/.omp/imported-openai-codex"
  exit 0
fi
if [[ "$*" == "token anthropic" ]]; then
  [[ ! -e "$(dirname "$0")/token-unavailable" ]] || exit 1
  touch "$(dirname "$0")/token-seen"
  printf '%s\n' 'sk-ant-oat-omp-bridge-test-token'
  exit 0
fi
if [[ "$*" == "token anthropic --list" ]]; then
  [[ ! -e "$(dirname "$0")/token-unavailable" ]] || exit 1
  printf '%s\n' '1. redacted-test-account'
  exit 0
fi
if [[ "${1:-}" == "token" ]]; then
  echo 'unexpected OMP token arguments' >&2
  exit 1
fi
if [[ "$*" == "usage --json --provider openai-codex --redact" ]]; then
  [[ ! -e "$(dirname "$0")/usage-slow" ]] || sleep 2
  if [[ -e "$HOME/.omp/imported-openai-codex" ]]; then
    printf '%s\n' '{"reports":[{"provider":"openai-codex","limits":[{"status":"ok"}],"metadata":{"allowed":true,"limitReached":false}}]}'
  elif [[ -e "$(dirname "$0")/usage-exhausted" ]]; then
    printf '%s\n' '{"reports":[{"provider":"openai-codex","limits":[{"status":"exhausted","window":{"resetsAt":1787456934000}}],"metadata":{"allowed":false,"limitReached":true}}]}'
  else
    printf '%s\n' '{"reports":[{"provider":"openai-codex","limits":[{"status":"ok"}],"metadata":{"allowed":true,"limitReached":false}}]}'
  fi
  exit 0
fi
if [[ "$*" == "usage --json --provider anthropic --redact" ]]; then
  [[ ! -e "$(dirname "$0")/usage-slow" ]] || sleep 2
  if [[ -n "${ANTHROPIC_OAUTH_TOKEN:-}" ]]; then
    printf '%s\n' '{"reports":[{"provider":"anthropic","limits":[{"status":"ok"}],"metadata":{"allowed":true,"limitReached":false}}]}'
  elif [[ -e "$(dirname "$0")/usage-exhausted" ]]; then
    printf '%s\n' '{"reports":[{"provider":"anthropic","limits":[{"status":"exhausted","window":{"resetsAt":1787456934000}}],"metadata":{"allowed":false,"limitReached":true}}]}'
  else
    printf '%s\n' '{"reports":[{"provider":"anthropic","limits":[{"status":"ok"}],"metadata":{"allowed":true,"limitReached":false}}]}'
  fi
  exit 0
fi
if [[ "$*" == *"fault/provider-error"* ]]; then
  echo 'synthetic provider transport failure' >&2
  exit 42
fi
if [[ "$(basename -- "$0")" == "codex-acp" ]]; then
  [[ -n "${CODEX_PATH:-}" && -x "$CODEX_PATH" ]] || {
    echo 'governed Codex path override is missing' >&2
    exit 1
  }
  "$CODEX_PATH" app-server
fi
if [[ "$(basename -- "$0")" == "claude-agent-acp" && -n "${COMPANY_OS_TEST_REAL_CLAUDE_ACP_LIB:-}" ]]; then
  [[ -x "${COMPANY_OS_TEST_NODE:-}" ]]
  "$COMPANY_OS_TEST_NODE" --input-type=module - "$COMPANY_OS_TEST_REAL_CLAUDE_ACP_LIB" <<'JS'
import { pathToFileURL } from "node:url";

const modulePath = process.argv[2];
const { SettingsManager } = await import(pathToFileURL(modulePath).href);
const manager = new SettingsManager(process.cwd());
await manager.initialize();
const settings = manager.getSettings();
manager.dispose();
const encoded = JSON.stringify(settings.hooks ?? {});
if (!encoded.includes("company_os_governance_hook.py") ||
    !encoded.includes(" pre") || !encoded.includes(" post")) {
  throw new Error("real Claude ACP settings loader did not resolve both governance hooks");
}
process.stdout.write("claude_settings_loader=real-acp-sdk\n");
JS
fi
if [[ -n "${HSM_COMPANY_OS_RUN_GRANT:-}" ]]; then
  [[ -n "${HSM_COMPANY_OS_RUN_GRANT_SIGNATURE:-}" ]]
  [[ -n "${HSM_COMPANY_OS_RUN_ID:-}" ]]
  [[ -d "${HSM_COMPANY_OS_NATIVE_ACTION_STATE_DIR:-}" ]]
  [[ -f "${HSM_COMPANY_OS_NATIVE_GUARD_HOOK:-}" ]]
fi
if [[ "$(basename -- "$0")" == "omp" && "${1:-}" == "--model" ]]; then
  touch "$(dirname -- "$0")/omp-launch.marker"
fi
case "${CODEX_HOME:-}" in
  *company-os-native-guard.*)
    [[ -f "$CODEX_HOME/auth.json" && -f "$CODEX_HOME/hooks.json" ]]
    ;;
esac
case "${CLAUDE_CONFIG_DIR:-}" in
  *company-os-native-guard.*)
    [[ -f "$CLAUDE_CONFIG_DIR/settings.json" ]]
    ;;
esac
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
printf 'claude_code_oauth=%s anthropic_auth=%s\n' \
  "${CLAUDE_CODE_OAUTH_TOKEN:+present}" "${ANTHROPIC_AUTH_TOKEN:+present}"
printf 'omp_agent=%s codex_home=%s\n' \
  "${PI_CODING_AGENT_DIR:-absent}" "${CODEX_HOME:-absent}"
printf 'omp_pwd=%s\n' "$PWD"
if [[ "$(basename -- "$0")" == "omp" && -d "${PI_CODING_AGENT_DIR:-/nonexistent}/sessions" ]]; then
  history="$(cd "${PI_CODING_AGENT_DIR}/sessions" && pwd -P)/test-session.jsonl"
  printf '%s\n' '{"type":"test","output":"intermediate OMP evidence"}' >>"$history"
  printf 'omp_history=%s\n' "$history"
fi
omp_mcp=absent
if [[ "$(basename -- "$0")" == "omp" && -f "${PI_CODING_AGENT_DIR:-/nonexistent}/mcp.json" ]]; then
  omp_mcp=invalid
  [[ ! -e "$PWD/.mcp.json" && ! -e "$PWD/.omp/mcp.json" ]] || omp_mcp=leaked-into-workspace
  if [[ "$omp_mcp" == invalid ]] && /usr/bin/python3 - "${PI_CODING_AGENT_DIR}/mcp.json" \
    "${COMPANY_OS_TEST_EXPECTED_MCP_TOOLS:-company_os_health,company_os_dashboard}" \
    "${COMPANY_OS_TEST_EXPECTED_AUTH_HOME:-}" <<'PY'
import json
import os
import pathlib
import stat
import sys
path = pathlib.Path(sys.argv[1])
assert stat.S_IMODE(path.stat().st_mode) == 0o600, "registration must be private"
config = json.loads(path.read_text(encoding="utf-8"))
settings = path.with_name("config.yml")
assert stat.S_IMODE(settings.stat().st_mode) == 0o600
profile = json.loads(settings.read_text(encoding="utf-8"))["mcp"]
assert profile["shared"] is False and profile["startupTimeoutMs"] == 15000
assert profile["evalNamespaces"] is True and profile["enableProjectConfig"] is False
assert profile["allowedServers"] == profile["acpServers"] == list(config["mcpServers"])
assert list(config) == ["mcpServers"], config
server = config["mcpServers"]["company-os"]
assert server["type"] == "stdio"
assert server["args"] == ["--mcp"]
assert server["command"].endswith("/scripts/company-os-provider-broker"), server["command"]
env = server["env"]
assert env["COMPANY_OS_BROKER_MCP_TOOLS"] == sys.argv[2], env["COMPANY_OS_BROKER_MCP_TOOLS"]
assert env["COMPANY_OS_BROKER_PROVIDER"] == "omp"
assert env["COMPANY_OS_BROKER_OMP_GUARD_STATE"] == os.environ["HSM_COMPANY_OS_NATIVE_ACTION_STATE_DIR"]
assert pathlib.Path(env["COMPANY_OS_BROKER_OMP_GUARD_STATE"]).is_dir()
assert env["COMPANY_OS_BROKER_RUN_GRANT"] and env["COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE"]
if sys.argv[3]:
    assert env["HSM_COMPANY_OS_AUTH_HOME"] == sys.argv[3], env["HSM_COMPANY_OS_AUTH_HOME"]
# The desktop surface is only registered when its tools were granted.
assert "company-os-desktop" not in config["mcpServers"]
# The grant never leaks into the provider environment itself.
assert not os.environ.get("COMPANY_OS_BROKER_RUN_GRANT")
# The sidecar is pinned to the launcher's command ledger: with no database
# lane configured here, every lane key is present and empty.
for ledger_key in (
    "HSM_COMMAND_LEDGER_DATABASE_URL",
    "HSM_COMPANY_OS_DATABASE_URL",
    "HSM_COMPANY_OS_EXECUTOR_DATABASE_URL",
    "HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL",
    "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL",
):
    assert env.get(ledger_key) == "", (ledger_key, env.get(ledger_key))
PY
  then
    omp_mcp=ok
  fi
fi
printf 'omp_mcp=%s\n' "$omp_mcp"
printf 'provider_home=%s company_auth_home=%s\n' \
  "${HOME:-absent}" "${HSM_COMPANY_OS_AUTH_HOME:-absent}"
printf 'native_guard_grant=%s native_guard_signature=%s native_guard_run=%s native_guard_state=%s\n' \
  "${HSM_COMPANY_OS_RUN_GRANT:+present}" \
  "${HSM_COMPANY_OS_RUN_GRANT_SIGNATURE:+present}" \
  "${HSM_COMPANY_OS_RUN_ID:-absent}" \
  "${HSM_COMPANY_OS_NATIVE_ACTION_STATE_DIR:-absent}"
printf 'native_guard_hook=%s codex_hooks=%s claude_settings=%s\n' \
  "${HSM_COMPANY_OS_NATIVE_GUARD_HOOK:-absent}" \
  "${CODEX_HOME:-absent}/hooks.json" \
  "${CLAUDE_CONFIG_DIR:-absent}/settings.json"
claude_auto_memory=absent
if [[ -f "${CLAUDE_CONFIG_DIR:-/nonexistent}/settings.json" ]]; then
  claude_auto_memory="$(/usr/bin/python3 -c 'import json, sys; print("off" if json.load(open(sys.argv[1])).get("autoMemoryEnabled") is False else "on")' "$CLAUDE_CONFIG_DIR/settings.json")"
fi
printf 'claude_auto_memory=%s disable_env=%s\n' \
  "$claude_auto_memory" "${CLAUDE_CODE_DISABLE_AUTO_MEMORY:-absent}"
if ps -o command= -p "$PPID" | grep -q 'company-os-acp-recorder.py'; then
  printf 'acp_parent=recorder\n'
else
  printf 'acp_parent=direct\n'
fi
printf 'native_guard_workspace=%s\n' \
  "${HSM_COMPANY_OS_NATIVE_ACTION_WORKSPACE_ROOT:-absent}"
printf 'signer_material=signing:%s signing_file:%s verifying:%s verifying_file:%s\n' \
  "${HSM_RUN_CAPABILITY_SIGNING_KEY:+present}" \
  "${HSM_RUN_CAPABILITY_SIGNING_KEY_FILE:+present}" \
  "${HSM_RUN_CAPABILITY_VERIFYING_KEY:+present}" \
  "${HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE:+present}"
printf 'codex_path=%s\n' "${CODEX_PATH:-absent}"
EOF
  chmod +x "$path"
}
apply_fake_adapter "$TEST_TMP/bin/omp"
apply_fake_adapter "$TEST_TMP/bin/claude-agent-acp"
apply_fake_adapter "$TEST_TMP/bin/codex-acp"
cat >"$TEST_TMP/bin/codex" <<'EOF'
#!/bin/bash
set -euo pipefail
if [[ "${1:-}" == "--help" ]]; then
  sleep "${COMPANY_OS_TEST_CODEX_HELP_DELAY_SECONDS:-0}"
  if [[ "${COMPANY_OS_TEST_CODEX_NO_HOOK_BYPASS:-0}" != "1" ]]; then
    printf '%s\n' '--dangerously-bypass-hook-trust'
  fi
  exit 0
fi
[[ "$#" -eq 2 ]]
[[ "$1" == "--dangerously-bypass-hook-trust" ]]
[[ "$2" == "app-server" ]]
[[ "${CODEX_HOME:-}" == *company-os-native-guard.* ]]
[[ -f "$CODEX_HOME/hooks.json" ]]
printf 'codex_hook_trust=bypassed-for-broker-vetted-source\n'
EOF
chmod +x "$TEST_TMP/bin/codex"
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
printf '%s\n' '{"type":"test","output":"intermediate Pi evidence"}' >>"$session"
printf 'pi_history=%s\n' "$session"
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
readonly CLAUDE_READY_FIXTURE='{"limits":[{"kind":"session","percent":0,"scope":null,"severity":"normal","is_active":false,"resets_at":null}]}'

assert_readiness() {
  local label="$1" harness="$2" selected_model="$3" expected_status="$4"
  local codex_dir="${5:-$TEST_TMP/codex}" claude_dir="${6:-$TEST_TMP/claude}"
  local claude_usage_fixture="${7:-$CLAUDE_READY_FIXTURE}"
  local readiness_output="$TEST_TMP/readiness-$label.json"
  env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
    "PATH=$TEST_PATH" \
    "HOME=$TEST_TMP/home" \
    "CODEX_HOME=$codex_dir" \
    "CLAUDE_CONFIG_DIR=$claude_dir" \
    "COMPANY_OS_BROKER_USAGE_TIMEOUT_SECONDS=${COMPANY_OS_BROKER_USAGE_TIMEOUT_SECONDS:-8}" \
    'COMPANY_OS_BROKER_TESTING=1' \
    "COMPANY_OS_BROKER_TEST_CLAUDE_USAGE_JSON=$claude_usage_fixture" \
    "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
    "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
    "$BROKER" --readiness "$harness" --model "$selected_model" >"$readiness_output"
  /usr/bin/python3 - "$readiness_output" "$harness" "$selected_model" "$expected_status" "$label" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
assert document["schema"] == "hsm.company_os.provider_readiness.v1"
assert document["harness"] == sys.argv[2]
assert document["model"] == sys.argv[3]
assert document["status"] == sys.argv[4], (sys.argv[5], document["status"], sys.argv[4])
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
assert_readiness claude-direct-omp-bridge claude-code claude-opus-4-7 ready \
  "$TEST_TMP/codex" "$TEST_TMP/missing-claude"
touch "$TEST_TMP/bin/token-unavailable"
assert_readiness claude-direct-stale-omp claude-code claude-opus-4-7 login_required \
  "$TEST_TMP/codex" "$TEST_TMP/missing-claude"
rm -f "$TEST_TMP/bin/token-unavailable"
assert_readiness claude-direct-lapsed-access claude-code claude-opus-4-7 unknown \
  "$TEST_TMP/codex" "$TEST_TMP/claude-lapsed"
assert_readiness codex-lapsed-access codex gpt-5.5 unknown \
  "$TEST_TMP/codex-lapsed" "$TEST_TMP/claude"
claude_fable_exhausted_fixture='{"limits":[{"kind":"session","percent":0,"scope":null,"severity":"normal","is_active":false,"resets_at":null},{"kind":"weekly_all","percent":64,"scope":null,"severity":"normal","is_active":false,"resets_at":"2026-08-25T04:00:00+00:00"},{"kind":"weekly_scoped","percent":100,"scope":{"model":{"id":null,"display_name":"Fable"},"surface":null},"severity":"critical","is_active":true,"resets_at":"2026-08-25T04:00:00+00:00"}]}'
assert_readiness claude-fable-exhausted claude-code claude-fable-5 quota_exhausted \
  "$TEST_TMP/codex" "$TEST_TMP/claude" "$claude_fable_exhausted_fixture"
assert_readiness claude-opus-ignores-fable-limit claude-code claude-opus-5 ready \
  "$TEST_TMP/codex" "$TEST_TMP/claude" "$claude_fable_exhausted_fixture"
claude_batch_output="$TEST_TMP/readiness-claude-batch.json"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "CLAUDE_CONFIG_DIR=$TEST_TMP/claude" \
  'COMPANY_OS_BROKER_TESTING=1' \
  "COMPANY_OS_BROKER_TEST_CLAUDE_USAGE_JSON=$claude_fable_exhausted_fixture" \
  "COMPANY_OS_BROKER_READINESS_CACHE_DIR=$TEST_TMP/readiness-cache" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "$BROKER" --readiness-batch claude-code \
  --models claude-fable-5,claude-opus-5 >"$claude_batch_output"
/usr/bin/python3 - "$claude_batch_output" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
assert document["schema"] == "hsm.company_os.provider_readiness_batch.v1"
assert document["harness"] == "claude-code"
reports = {report["model"]: report for report in document["reports"]}
assert reports["claude-fable-5"]["status"] == "quota_exhausted"
assert reports["claude-fable-5"]["retryAt"] == "2026-08-25T04:00:00+00:00"
assert reports["claude-opus-5"]["status"] == "ready"
assert reports["claude-opus-5"]["retryAt"] is None
PY
claude_bridge_batch_output="$TEST_TMP/readiness-claude-bridge-batch.json"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "CLAUDE_CONFIG_DIR=$TEST_TMP/missing-claude" \
  "COMPANY_OS_BROKER_READINESS_CACHE_DIR=$TEST_TMP/readiness-bridge-cache" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "$BROKER" --readiness-batch claude-code \
  --models claude-fable-5,claude-opus-5 >"$claude_bridge_batch_output"
/usr/bin/python3 - "$claude_bridge_batch_output" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
reports = {report["model"]: report for report in document["reports"]}
assert reports["claude-fable-5"]["status"] == "ready"
assert reports["claude-opus-5"]["status"] == "ready"
assert all("secure OMP credential bridge" in report["message"] for report in reports.values())
PY
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "CLAUDE_CONFIG_DIR=$TEST_TMP/claude" \
  'COMPANY_OS_BROKER_TESTING=1' \
  'COMPANY_OS_BROKER_TEST_CLAUDE_USAGE_JSON={' \
  "COMPANY_OS_BROKER_READINESS_CACHE_DIR=$TEST_TMP/readiness-cache" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "$BROKER" --readiness-batch claude-code \
  --models claude-fable-5,claude-opus-5 >"$TEST_TMP/readiness-claude-batch-cached.json"
/usr/bin/python3 - "$TEST_TMP/readiness-claude-batch-cached.json" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
reports = {report["model"]: report for report in document["reports"]}
assert reports["claude-fable-5"]["status"] == "quota_exhausted"
assert reports["claude-opus-5"]["status"] == "ready"
PY
touch "$TEST_TMP/bin/usage-exhausted"
for harness in omp pi codex; do
  if [[ "$harness" == codex ]]; then
    readiness_model=gpt-5.5
  else
    readiness_model=openai-codex/gpt-5.5
  fi
  assert_readiness "codex-exact-$harness" "$harness" "$readiness_model" ready
done
for harness in omp pi claude-code; do
  if [[ "$harness" == claude-code ]]; then
    readiness_model=claude-opus-4-7
  else
    readiness_model=anthropic/claude-opus-4-7
  fi
  assert_readiness "claude-exact-$harness" "$harness" "$readiness_model" ready
done
rm -f "$TEST_TMP/bin/usage-exhausted"
touch "$TEST_TMP/bin/usage-slow"
COMPANY_OS_BROKER_USAGE_TIMEOUT_SECONDS=0.2 \
  assert_readiness codex-bounded-timeout omp openai-codex/gpt-5.5 unknown
rm -f "$TEST_TMP/bin/usage-slow"

env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
grep -q "adapter provider=absent model=absent company=absent principal=absent scopes=absent run=absent args=--model openai/gpt-5.5 --no-extensions --extension $ROOT/tools/omp-extensions/extensions/company-os-governance.ts acp" "$output" || {
  echo 'unexpected governed OMP adapter output:' >&2
  cat "$output" >&2
  exit 1
}
grep -q "^native_guard_grant=present native_guard_signature=present native_guard_run=$run_id native_guard_state=.*company-os-native-guard.*\/state$" "$output"
grep -q "^native_guard_workspace=$ROOT$" "$output"
grep -q '^signer_material=signing: signing_file: verifying: verifying_file:$' "$output"
grep -q 'provider_key=present company_token=' "$output"
# Without a credential bridge the MCP registration stages its own private
# agent directory, and takes it down with the run.
mcp_only_agent="$(sed -n 's/^omp_agent=\([^ ]*\) codex_home=absent$/\1/p' "$output")"
[[ "$mcp_only_agent" == */company-os-omp-mcp.*/agent && ! -e "$mcp_only_agent" ]] || {
  echo "expected a torn-down OMP MCP agent directory, got: ${mcp_only_agent:-absent}" >&2
  exit 1
}
grep -q '^omp_mcp=ok$' "$output"
omp_history="$(sed -n 's/^omp_history=//p' "$output")"
# Transcripts live in the per-company/provider/workspace store that each
# launch's sessions/ links to, so a later turn can resume the session.
[[ "$omp_history" == "$TEST_TMP/home/.hsmii/company-os/sessions/$company_id/omp/"*/sessions/test-session.jsonl && -f "$omp_history" ]] || {
  echo 'OMP transcript did not survive private-profile cleanup under the persistent user home' >&2
  exit 1
}
grep -q 'intermediate OMP evidence' "$omp_history"
# OMP (a Bun executable) autoloads `.env` from its working directory into the
# environment it hands every MCP server; the governed run starts from the
# bridge's private launch directory, never the workspace.
grep -q "^omp_pwd=.*/company-os-omp-mcp\.[A-Za-z0-9]*/launch$" "$output" || {
  echo 'expected OMP to launch from the private MCP bridge launch directory:' >&2
  grep '^omp_pwd=' "$output" >&2
  exit 1
}
[[ ! -e "$TEST_TMP/should-not-run" ]]

# Capture one valid test grant so the real broker can be challenged directly.
# This proves Ed25519 acceptance plus rejection of payload tampering, a wrong
# public key, and the historical 32-byte bearer-HMAC signature shape.
signed_grant_fixture="$TEST_TMP/signed-grant"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_TEST_SIGN_ONLY_FILE=$signed_grant_fixture" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
  "COMPANY_OS_TEST_EXPECTED_WORKSPACE=$ROOT" \
  "$BROKER" --provider omp --protocol acp
valid_grant="$(sed -n '1p' "$signed_grant_fixture")"
valid_signature="$(sed -n '2p' "$signed_grant_fixture")"

"$TEST_TMP/bin/node" - "$valid_grant" <<'JS'
const claims = JSON.parse(Buffer.from(process.argv[2], "base64url").toString("utf8"));
if (Object.hasOwn(claims, "budget_monthly_cents")) process.exit(1);
JS

expired_run_id=00000000-0000-4000-8000-000000000003
expired_grant_fixture="$TEST_TMP/expired-signed-grant"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_TEST_SIGN_ONLY_FILE=$expired_grant_fixture" \
  'COMPANY_OS_TEST_GRANT_EXPIRES_OFFSET_SECONDS=-60' \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$expired_run_id" \
  "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
  "COMPANY_OS_TEST_EXPECTED_WORKSPACE=$ROOT" \
  "$BROKER" --provider omp --protocol acp
expired_grant="$(sed -n '1p' "$expired_grant_fixture")"
expired_signature="$(sed -n '2p' "$expired_grant_fixture")"
rm -f "$TEST_TMP/bin/omp-launch.marker"
if env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$expired_run_id" \
  "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
  "COMPANY_OS_BROKER_RUN_GRANT=$expired_grant" \
  "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$expired_signature" \
  "HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE=$TEST_TMP/home/.hsmii/company-os-run-capability-signing.pub" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=omp" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai/gpt-5.5" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-expiry-test" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai/gpt-5.5" \
  "$REAL_BROKER" --provider omp --protocol acp \
  >"$TEST_TMP/expired-grant-output" 2>"$TEST_TMP/expired-grant-error"; then
  echo 'expected an expired signed grant to be rejected before provider launch' >&2
  exit 1
fi
grep -q 'run capability grant signature is invalid or its claims are unusable' \
  "$TEST_TMP/expired-grant-error"
[[ ! -e "$TEST_TMP/bin/omp-launch.marker" ]]

recovered_run_id=00000000-0000-4000-8000-000000000004
recovered_grant_fixture="$TEST_TMP/recovered-signed-grant"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_TEST_SIGN_ONLY_FILE=$recovered_grant_fixture" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$recovered_run_id" \
  "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
  "COMPANY_OS_TEST_EXPECTED_WORKSPACE=$ROOT" \
  "$BROKER" --provider omp --protocol acp
recovered_grant="$(sed -n '1p' "$recovered_grant_fixture")"
recovered_signature="$(sed -n '2p' "$recovered_grant_fixture")"
"$TEST_TMP/bin/node" - "$recovered_grant" <<'JS'
const claims = JSON.parse(Buffer.from(process.argv[2], "base64url").toString("utf8"));
if (claims.expires_at_unix <= Math.floor(Date.now() / 1000)) process.exit(1);
JS
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_PROVIDER=omp" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$recovered_run_id" \
  "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
  "COMPANY_OS_BROKER_RUN_GRANT=$recovered_grant" \
  "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$recovered_signature" \
  "HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE=$TEST_TMP/home/.hsmii/company-os-run-capability-signing.pub" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=omp" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai/gpt-5.5" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-expiry-test" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai/gpt-5.5" \
  "$REAL_BROKER" --provider omp --protocol acp \
  >"$TEST_TMP/recovered-grant-output"
grep -q '^omp_mcp=ok$' "$TEST_TMP/recovered-grant-output"
grep -q '^adapter provider=absent model=absent company=absent principal=absent scopes=absent run=absent args=--model openai/gpt-5.5 ' \
  "$TEST_TMP/recovered-grant-output"
[[ -e "$TEST_TMP/bin/omp-launch.marker" ]]

validate_grant_fixture() {
  local grant="$1" signature="$2" verifying_key_file="$3"
  local receipt_dir="${4:-$TEST_COMMAND_RECEIPTS}"
  env -i \
  "HSM_COMMAND_RECEIPT_DIR=$receipt_dir" \
    "PATH=$TEST_PATH" \
    "HOME=$TEST_TMP/home" \
    "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
    "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
    "COMPANY_OS_BROKER_PROVIDER=omp" \
    "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
    "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
    "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
    "COMPANY_OS_BROKER_RUN_ID=$run_id" \
    "COMPANY_OS_BROKER_MODEL=openai/gpt-5.5" \
    "COMPANY_OS_BROKER_RUN_GRANT=$grant" \
    "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$signature" \
    "HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE=$verifying_key_file" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=omp" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openai/gpt-5.5" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-ed25519-test" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny" \
    "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openai/gpt-5.5" \
    "COMPANY_OS_BROKER_VALIDATE_ONLY=1" \
    "$REAL_BROKER" --provider omp --protocol acp
}

validate_grant_fixture \
  "$valid_grant" "$valid_signature" \
  "$TEST_TMP/home/.hsmii/company-os-run-capability-signing.pub"

tampered_grant="$("$TEST_TMP/bin/node" - "$valid_grant" <<'JS'
const claims = JSON.parse(Buffer.from(process.argv[2], "base64url").toString("utf8"));
claims.principal = "tampered-owner";
process.stdout.write(Buffer.from(JSON.stringify(claims), "utf8").toString("base64url"));
JS
)"
if validate_grant_fixture \
  "$tampered_grant" "$valid_signature" \
  "$TEST_TMP/home/.hsmii/company-os-run-capability-signing.pub" \
  >"$TEST_TMP/tampered-grant-output" 2>"$TEST_TMP/tampered-grant-error"; then
  echo 'expected a tampered Ed25519 grant to fail closed' >&2
  exit 1
fi
grep -q 'run capability grant signature is invalid or its claims are unusable' \
  "$TEST_TMP/tampered-grant-error"

"$TEST_TMP/bin/node" "$ROOT/scripts/company-os-run-capability-keygen.mjs" \
  "$TEST_TMP/wrong-signing.key" "$TEST_TMP/wrong-signing.pub"
if validate_grant_fixture \
  "$valid_grant" "$valid_signature" "$TEST_TMP/wrong-signing.pub" \
  >"$TEST_TMP/wrong-key-output" 2>"$TEST_TMP/wrong-key-error"; then
  echo 'expected a grant verified with the wrong Ed25519 key to fail closed' >&2
  exit 1
fi
grep -q 'run capability grant signature is invalid or its claims are unusable' \
  "$TEST_TMP/wrong-key-error"

historical_hmac_signature="$("$TEST_TMP/bin/node" - "$valid_grant" <<'JS'
const { createHmac } = require("node:crypto");
const payload = Buffer.from(process.argv[2], "base64url");
const signedBytes = Buffer.concat([
  Buffer.from("hsm.company_os.run_capability_grant.v1\0", "utf8"),
  payload,
]);
process.stdout.write(createHmac("sha256", "provider-broker-test-signing-secret")
  .update(signedBytes).digest("base64url"));
JS
)"
if validate_grant_fixture \
  "$valid_grant" "$historical_hmac_signature" \
  "$TEST_TMP/home/.hsmii/company-os-run-capability-signing.pub" \
  >"$TEST_TMP/historical-hmac-output" 2>"$TEST_TMP/historical-hmac-error"; then
  echo 'expected a historical bearer-HMAC grant to fail closed' >&2
  exit 1
fi
grep -q 'run capability grant signature is invalid or its claims are unusable' \
  "$TEST_TMP/historical-hmac-error"

# The keyed claim has to stay an idempotency key rather than become a
# per-invocation nonce: the same admitted invocation replays its first receipt
# instead of launching a second provider. The tampered grant, wrong verifying
# key, and historical HMAC cases above all reached the broker's fail-closed
# checks under the same run id, which is the other half of the contract.
replay_receipts="$TEST_TMP/replay-receipts"
validate_grant_fixture \
  "$valid_grant" "$valid_signature" \
  "$TEST_TMP/home/.hsmii/company-os-run-capability-signing.pub" \
  "$replay_receipts"
validate_grant_fixture \
  "$valid_grant" "$valid_signature" \
  "$TEST_TMP/home/.hsmii/company-os-run-capability-signing.pub" \
  "$replay_receipts"
/usr/bin/python3 - "$replay_receipts" <<'PY'
import json
import pathlib
import sys

receipts = [
    json.loads(path.read_text(encoding="utf-8"))
    for path in pathlib.Path(sys.argv[1]).glob("*.json")
]
assert all(
    receipt["command_id"] == "company_os.provider.launch" for receipt in receipts
), receipts
assert sorted(receipt["status"] for receipt in receipts) == ["replayed", "succeeded"], [
    receipt["status"] for receipt in receipts
]
PY

openrouter_output="$TEST_TMP/openrouter-output"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
grep -q "args=--model openrouter/stealth/ox-alpha --no-extensions --extension $ROOT/tools/omp-extensions/extensions/company-os-governance.ts acp" "$openrouter_output"
grep -q '^openrouter_key=present gemini_key= xai_key=$' "$openrouter_output"
grep -q '^provider_key= company_token=$' "$openrouter_output"
grep -q '^anthropic_oauth= anthropic_api=$' "$openrouter_output"

rm -f "$TEST_TMP/bin/import-seen"
if env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
  "$BROKER" --provider omp --protocol acp >"$TEST_TMP/exhausted-output" 2>"$TEST_TMP/exhausted-error"
[[ -s "$TEST_TMP/exhausted-output" ]]
[[ -e "$TEST_TMP/bin/import-seen" ]]
! grep -q 'Codex subscription usage is exhausted' "$TEST_TMP/exhausted-error"
rm -f "$TEST_TMP/bin/import-seen"
rm -f "$TEST_TMP/bin/usage-exhausted"

bridge_output="$TEST_TMP/bridge-output"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
# The Codex credential bridge staged the private agent directory; the MCP
# registration must sit beside it, valid, and be gone with the bridge.
grep -q '^omp_mcp=ok$' "$bridge_output"
omp_bridge_history="$(sed -n 's/^omp_history=//p' "$bridge_output")"
[[ "$omp_bridge_history" == "$TEST_TMP/home/.hsmii/company-os/sessions/$company_id/omp/"*/sessions/test-session.jsonl && -f "$omp_bridge_history" ]]
# A later launch in the same workspace shares the store; it must append to,
# never truncate, the earlier launch's transcript.
[[ "$omp_bridge_history" != "$omp_history" ]] \
  || (( $(grep -c 'intermediate OMP evidence' "$omp_history") >= 2 ))
grep -q 'intermediate OMP evidence' "$omp_history"
grep -q "^omp_pwd=.*/company-os-omp-codex\.[A-Za-z0-9]*/launch$" "$bridge_output" || {
  echo 'expected OMP to launch from the Codex bridge launch directory:' >&2
  grep '^omp_pwd=' "$bridge_output" >&2
  exit 1
}
grep -q 'codex_home=absent' "$bridge_output"
grep -q "company_auth_home=$TEST_TMP/home/.hsmii" "$bridge_output"
grep -q 'provider_key= company_token=' "$bridge_output"
[[ ! -e "$TEST_TMP/should-not-run" ]]
rm -f "$TEST_TMP/bin/import-seen"

late_model_output="$TEST_TMP/late-model-output"
late_model_error="$TEST_TMP/late-model-error"
if env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
  "$REAL_BROKER" --provider omp --protocol acp >"$late_model_output" 2>"$late_model_error"; then
  echo 'expected a missing signed run grant to fail closed' >&2
  exit 1
fi
grep -q 'signed run capability grant is required' "$late_model_error"
[[ ! -s "$late_model_output" ]]
[[ ! -e "$TEST_TMP/bin/import-seen" ]]

claude_output="$TEST_TMP/claude-output"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
grep -q "args=--model anthropic/claude-opus-5 --no-extensions --extension $ROOT/tools/omp-extensions/extensions/company-os-governance.ts acp" "$claude_output"

# Direct Claude Code remains the execution harness. OMP contributes only its
# current Anthropic OAuth token, once, through Claude Code's documented
# process-environment contract; the value must not appear in broker output.
rm -f "$TEST_TMP/bin/token-seen"
direct_claude_output="$TEST_TMP/direct-claude-output"
real_claude_probe_env=()
if [[ -n "$REAL_NODE" && -n "$REAL_CLAUDE_ACP_LIB" ]]; then
  real_claude_probe_env=(
    "COMPANY_OS_TEST_NODE=$REAL_NODE"
    "COMPANY_OS_TEST_REAL_CLAUDE_ACP_LIB=$REAL_CLAUDE_ACP_LIB"
  )
fi
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "CLAUDE_CONFIG_DIR=$TEST_TMP/missing-claude" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_CLAUDE_ACP_EXECUTABLE=$TEST_TMP/bin/claude-agent-acp" \
  'COMPANY_OS_BROKER_PROVIDER=claude-code' \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  'COMPANY_OS_BROKER_PRINCIPAL=test-owner' \
  'COMPANY_OS_BROKER_SCOPES=company_os:tasks' \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  'COMPANY_OS_BROKER_MODEL=claude-opus-4-7' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=claude-code' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=claude-opus-4-7' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-test-attestation' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=claude-opus-4-7' \
  ${real_claude_probe_env[@]+"${real_claude_probe_env[@]}"} \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider claude-code --protocol acp >"$direct_claude_output"
grep -q '^claude_code_oauth=present anthropic_auth=$' "$direct_claude_output"
grep -q '^anthropic_oauth= anthropic_api=$' "$direct_claude_output"
grep -q 'adapter provider=absent model=absent company=absent principal=absent scopes=absent run=absent args=$' "$direct_claude_output"
grep -q "^native_guard_grant=present native_guard_signature=present native_guard_run=$run_id native_guard_state=.*company-os-native-guard.*\/state$" "$direct_claude_output"
if (( ${#real_claude_probe_env[@]} > 0 )); then
  grep -q '^claude_settings_loader=real-acp-sdk$' "$direct_claude_output"
fi
# Company context lives in Company OS; Claude's own auto memory stays off.
grep -q '^claude_auto_memory=off disable_env=1$' "$direct_claude_output" || {
  echo 'governed Claude launch left Claude auto memory on' >&2
  grep '^claude_auto_memory=' "$direct_claude_output" >&2 || true
  exit 1
}
# The chat itself is recorded in Company OS by the ACP recorder.
grep -q '^acp_parent=recorder$' "$direct_claude_output" || {
  echo 'governed Claude ACP launch bypassed the Company OS conversation recorder' >&2
  exit 1
}
claude_settings="$(sed -n 's/^native_guard_hook=.* claude_settings=//p' "$direct_claude_output")"
[[ -n "$claude_settings" && ! -e "${claude_settings%/settings.json}" ]]
[[ -e "$TEST_TMP/bin/token-seen" ]]
if grep -q 'sk-ant-oat-omp-bridge-test-token' "$direct_claude_output"; then
  echo 'direct Claude bridge leaked the provider token' >&2
  exit 1
fi

if env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "CLAUDE_CONFIG_DIR=$TEST_TMP/missing-claude" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_CLAUDE_ACP_EXECUTABLE=$TEST_TMP/bin/claude-agent-acp" \
  'COMPANY_OS_TEST_ADAPTER_VERSION=0.65.0' \
  'COMPANY_OS_BROKER_PROVIDER=claude-code' \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  'COMPANY_OS_BROKER_PRINCIPAL=test-owner' \
  'COMPANY_OS_BROKER_SCOPES=company_os:tasks' \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  'COMPANY_OS_BROKER_MODEL=claude-opus-4-7' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=claude-code' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=claude-opus-4-7' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-claude-version-refusal-test' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=claude-opus-4-7' \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider claude-code --protocol acp \
    >"$TEST_TMP/outdated-claude-output" 2>"$TEST_TMP/outdated-claude-error"; then
  echo 'expected an unproven Claude ACP version to fail closed' >&2
  exit 1
fi
grep -q 'Claude ACP adapter version cannot prove governed hook loading' "$TEST_TMP/outdated-claude-error"
[[ ! -s "$TEST_TMP/outdated-claude-output" ]]

direct_codex_output="$TEST_TMP/direct-codex-output"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "CODEX_HOME=$TEST_TMP/codex" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_CODEX_ACP_EXECUTABLE=$TEST_TMP/bin/codex-acp" \
  "COMPANY_OS_BROKER_CODEX_EXECUTABLE=$TEST_TMP/bin/codex" \
  'COMPANY_OS_TEST_CODEX_HELP_DELAY_SECONDS=6' \
  'COMPANY_OS_BROKER_PROVIDER=codex' \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  'COMPANY_OS_BROKER_PRINCIPAL=test-owner' \
  'COMPANY_OS_BROKER_SCOPES=company_os:tasks' \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  'COMPANY_OS_BROKER_MODEL=codex/model' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=codex' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=codex/model' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-codex-guard-test' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=codex/model' \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider codex --protocol acp >"$direct_codex_output"
grep -q "^native_guard_grant=present native_guard_signature=present native_guard_run=$run_id native_guard_state=.*company-os-native-guard.*\/state$" "$direct_codex_output"
grep -q '^codex_hook_trust=bypassed-for-broker-vetted-source$' "$direct_codex_output"
codex_path="$(sed -n 's/^codex_path=//p' "$direct_codex_output")"
[[ -n "$codex_path" && ! -e "$codex_path" ]]
codex_hooks="$(sed -n 's/^native_guard_hook=.* codex_hooks=\([^ ]*\) claude_settings=.*/\1/p' "$direct_codex_output")"
[[ -n "$codex_hooks" && ! -e "${codex_hooks%/hooks.json}" ]]

if env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "CODEX_HOME=$TEST_TMP/codex" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_CODEX_ACP_EXECUTABLE=$TEST_TMP/bin/codex-acp" \
  "COMPANY_OS_BROKER_CODEX_EXECUTABLE=$TEST_TMP/bin/codex" \
  'COMPANY_OS_TEST_CODEX_NO_HOOK_BYPASS=1' \
  'COMPANY_OS_BROKER_PROVIDER=codex' \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  'COMPANY_OS_BROKER_PRINCIPAL=test-owner' \
  'COMPANY_OS_BROKER_SCOPES=company_os:tasks' \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  'COMPANY_OS_BROKER_MODEL=codex/model' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=codex' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=codex/model' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-codex-hook-trust-refusal-test' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=codex/model' \
  "TMPDIR=$TEST_TMP" \
  "$BROKER" --provider codex --protocol acp \
    >"$TEST_TMP/untrusted-codex-output" 2>"$TEST_TMP/untrusted-codex-error"; then
  echo 'expected Codex without broker-vetted hook trust support to fail closed' >&2
  exit 1
fi
grep -q 'Codex executable cannot prove broker-vetted hook trust support' "$TEST_TMP/untrusted-codex-error"
[[ ! -s "$TEST_TMP/untrusted-codex-output" ]]

if env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  "COMPANY_OS_BROKER_NATIVE_GUARD_EXTENSION=$TEST_TMP/missing-governance-extension.ts" \
  'COMPANY_OS_BROKER_PROVIDER=omp' \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  'COMPANY_OS_BROKER_PRINCIPAL=test-owner' \
  'COMPANY_OS_BROKER_SCOPES=company_os:tasks' \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  'COMPANY_OS_BROKER_MODEL=openrouter/stealth/ox-alpha' \
  "${common_binding_env[@]}" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=openrouter/stealth/ox-alpha' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=openrouter/stealth/ox-alpha' \
  "$BROKER" --provider omp --protocol acp \
    >"$TEST_TMP/missing-native-guard-output" \
    2>"$TEST_TMP/missing-native-guard-error"; then
  echo 'expected governed launch without the native-action extension to fail closed' >&2
  exit 1
fi
grep -q 'native-action extension is not installed' "$TEST_TMP/missing-native-guard-error"
[[ ! -s "$TEST_TMP/missing-native-guard-output" ]]

set +e
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
grep -q 'run capability grant provider contradicts the selected provider' "$TEST_TMP/mismatch"

if env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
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
grep -q 'run capability grant signature is invalid or its claims are unusable' "$TEST_TMP/scope"

run_pi_case() {
  local label="$1" selected_model="$2" expected_auth_provider="$3"
  local pi_output pi_agent pi_home pi_history
  pi_output="$TEST_TMP/pi-output-$label"
  env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
    "PATH=$TEST_PATH" \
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
  grep -q "^pi_args=--no-extensions --extension $TEST_TMP/pi-mcp-adapter/index.ts --extension $ROOT/tools/omp-extensions/extensions/company-os-governance.ts --session .* --model $selected_model --mode rpc$" "$pi_output"
  pi_agent="$(sed -n 's/^pi_agent=//p' "$pi_output")"
  [[ -n "$pi_agent" && "$pi_agent" != absent && ! -e "${pi_agent%/agent}" ]]
  pi_home="$(sed -n 's/^pi_home=//p' "$pi_output")"
  [[ -n "$pi_home" && "$pi_home" != "$TEST_TMP/home" && ! -e "${pi_home%/home}" ]]
  grep -q '^pi_pwd=.*/launch$' "$pi_output"
  pi_history="$(sed -n 's/^pi_history=//p' "$pi_output")"
  [[ "$pi_history" == "$TEST_TMP/home/.hsmii/company-os/runs/$company_id/$run_id/pi/launch-"*/session.jsonl && -f "$pi_history" ]] || {
    echo 'Pi transcript did not survive temporary credential-bridge cleanup' >&2
    exit 1
  }
  grep -q 'intermediate Pi evidence' "$pi_history"
}

run_pi_case openrouter openrouter/stealth/ox-alpha none
run_pi_case codex openai-codex/gpt-5.5 openai-codex
run_pi_case claude anthropic/claude-opus-4-7 anthropic
first_pi_history="$(sed -n 's/^pi_history=//p' "$TEST_TMP/pi-output-openrouter")"
first_pi_digest="$(shasum -a 256 "$first_pi_history")"
run_pi_case retry openrouter/stealth/ox-alpha none
second_pi_history="$(sed -n 's/^pi_history=//p' "$TEST_TMP/pi-output-retry")"
[[ "$first_pi_history" != "$second_pi_history" && "$first_pi_digest" == "$(shasum -a 256 "$first_pi_history")" ]]
/usr/bin/python3 - "$TEST_TMP/home/.hsmii/company-os/runs/$company_id/$run_id" <<'PY'
import json
import pathlib
import stat
import sys
root = pathlib.Path(sys.argv[1])
for path in root.rglob('*'):
    if path.is_dir():
        assert stat.S_IMODE(path.stat().st_mode) == 0o700, path
    elif path.is_file():
        assert path.name in ('launch.json', 'session.jsonl', 'test-session.jsonl'), path
        assert stat.S_IMODE(path.stat().st_mode) == 0o600, path
        text = path.read_text()
        assert 'provider-secret' not in text and 'refresh-test' not in text and 'auth.json' not in text, path
        if path.name == 'launch.json':
            manifest = json.loads(text)
            assert manifest['schema'] == 'company_os.provider_session_history.v1'
            assert manifest['company_id'] == root.parent.name and manifest['run_id'] == root.name
PY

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
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
    "PATH=$TEST_PATH" \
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
printf 'HSM_COMPANY_ID=%s\nHSM_PRINCIPAL_TOKEN=test-principal\n' "$company_id" >"$mcp_binding"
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

probe_broker_mcp_scope() {
  local mcp_provider="$1" mcp_output="$2"
  shift 2
  env -i \
    "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
    "PATH=$TEST_PATH" \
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
    "$@" "$BROKER" --mcp >"$mcp_output"
}

for mcp_provider in claude-code codex pi omp openrouter; do
  mcp_output="$TEST_TMP/mcp-$mcp_provider"
  probe_broker_mcp_scope "$mcp_provider" "$mcp_output"
  grep -q "^scope=company_os_health,company_os_dashboard provider_key= company_token= audit_required=1 audit_path=$TEST_TMP/home/.hsmii/company-os/runs/$run_id.mcp.jsonl$" "$mcp_output"
done

# World-builder grants use the runtime names. Only four have MCP handlers.
probe_broker_mcp_scope omp "$TEST_TMP/world-scope" \
  'COMPANY_OS_BROKER_MCP_TOOLS=company_os_health,company_world_inspect,company_world_history,company_world_propose,company_world_repair,company_world_call'
grep -q '^scope=company_os_health,company_os_world_inspect,company_os_world_history,company_os_world_propose,company_os_world_call ' "$TEST_TMP/world-scope" || {
  echo 'world-builder grant did not produce its exact MCP scope' >&2
  exit 1
}
for invalid_scope in company_world_repair company_world_inspect,company_os_world_inspect \
  company_world_repair,company_os_desktop_computer; do
  if probe_broker_mcp_scope omp "$TEST_TMP/invalid-scope" \
    "COMPANY_OS_BROKER_MCP_TOOLS=$invalid_scope" 2>"$TEST_TMP/invalid-scope.err"; then
    echo 'empty or ambiguous world-builder MCP scope reached the server' >&2
    exit 1
  fi
  grep -Eq 'claims are unusable|grant has no Company OS MCP tools' "$TEST_TMP/invalid-scope.err"
  test ! -s "$TEST_TMP/invalid-scope"
done

# With no deployment override, every provider receives the same narrow,
# read-oriented server-issued tool ceiling. Mutating tools require a separately
# issued task-specific grant and are never inferred by the broker.
: >"$TEST_TMP/default-provider.env"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/default-provider.env" \
  "COMPANY_OS_BROKER_MCP_SERVER_EXECUTABLE=$TEST_TMP/bin/company-os-mcp-test" \
  "COMPANY_OS_BROKER_PROVIDER=codex" \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  "COMPANY_OS_BROKER_PRINCIPAL=test-owner" \
  "COMPANY_OS_BROKER_SCOPES=company_os:tasks" \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=codex/model" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=codex" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=codex/model" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=broker-default-mcp-test" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny" \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=codex/model" \
  "HSM_COMPANY_OS_BINDING_FILE=$mcp_binding" \
  "HSM_COMPANY_API_BEARER_FILE=$mcp_bearer" \
  "$BROKER" --mcp >"$TEST_TMP/mcp-default-scope"
grep -q "^scope=company_os_health,company_os_get_company,company_os_dashboard,company_os_list_tasks,company_os_list_papercuts,company_os_list_papercut_occurrences,company_os_papercut,company_os_list_task_events,company_os_list_agent_runs,company_os_run_story,company_os_workflow_frame_timeline,company_os_discover_tools,company_os_describe_tool,company_os_quality_context provider_key= company_token= audit_required=1 audit_path=$TEST_TMP/home/.hsmii/company-os/runs/$run_id.mcp.jsonl$" "$TEST_TMP/mcp-default-scope"

# The compatibility path must resolve through the typed runner and leave an
# immutable operation receipt, even for a secret-free readiness probe.
runner_receipts="$TEST_TMP/runner-receipts"
readiness_receipt_output="$TEST_TMP/runner-readiness.json"
env -i \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_COMMAND_RECEIPTS" \
  "PATH=$TEST_PATH" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_BROKER_TESTING=1" \
  "COMPANY_OS_BROKER_TEST_CLAUDE_USAGE_JSON=$CLAUDE_READY_FIXTURE" \
  "COMPANY_OS_BROKER_ENV_FILE=$TEST_TMP/provider.env" \
  "HSM_COMMAND_RECEIPT_DIR=$runner_receipts" \
  "$REAL_BROKER" --readiness omp --model openai-codex/gpt-5.5 >"$readiness_receipt_output"
receipt_path="$(find "$runner_receipts" -maxdepth 1 -type f -name '*.json' -print -quit)"
[[ -n "$receipt_path" ]] || { echo 'typed provider broker invocation did not write a receipt' >&2; exit 1; }
/usr/bin/python3 - "$receipt_path" <<'PY'
import json
import sys

receipt = json.load(open(sys.argv[1], encoding="utf-8"))
assert receipt["schema"] == "hsm.company_os.command_execution_receipt.v1"
assert receipt["command_id"] == "company_os.provider.readiness"
assert receipt["legacy_path"] == "scripts/company-os-provider-broker"
assert receipt["status"] == "succeeded"
PY

echo 'company-os-provider-broker tests passed'
