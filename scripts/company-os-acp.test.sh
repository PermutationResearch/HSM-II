#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LAUNCHER="$ROOT/scripts/company-os-acp"
TEST_TMP="$(mktemp -d)"
trap 'rm -rf "$TEST_TMP"' EXIT

printf '%s\n' \
  'OPENROUTER_API_BASE=https://openrouter.example/v1' \
  'OPENROUTER_API_KEY=test-secret-never-print' \
  'HSM_AGENT_CHAT_MODEL=openrouter/free' \
  >"$TEST_TMP/provider.env"

base_env=(
  env -i
  "PATH=$PATH"
  "HOME=${HOME:-/tmp}"
  "RUSTC_WRAPPER="
  "HSM_ACP_ENV_FILE=$TEST_TMP/provider.env"
  "HSM_ACP_JOURNAL_PATH=$TEST_TMP/evidence.jsonl"
  'HSM_ACP_VERIFIED_HOST_MODEL_BINDING={"schema":"hsm.company_os.host_model_binding.v1","provider":"openrouter","model":"openrouter/free","source":"company_adopted_fallback","attestation":{"authority":"company_os","reference":"company_active_model:openrouter/free"},"fallback_policy":"company_adopted","fallback_reason":"explicit test fallback","requested_model":null,"effective_model":"openrouter/free"}'
  HSM_ACP_VALIDATE_ONLY=1
)

"${base_env[@]}" "$LAUNCHER"

default_state="$TEST_TMP/default-state"
env -i \
  "PATH=$PATH" \
  "HOME=${HOME:-/tmp}" \
  "RUSTC_WRAPPER=" \
  "XDG_STATE_HOME=$default_state" \
  "HSM_ACP_ENV_FILE=$TEST_TMP/provider.env" \
  'HSM_ACP_VERIFIED_HOST_MODEL_BINDING={"schema":"hsm.company_os.host_model_binding.v1","provider":"openrouter","model":"openrouter/free","source":"company_adopted_fallback","attestation":{"authority":"company_os","reference":"company_active_model:openrouter/free"},"fallback_policy":"company_adopted","fallback_reason":"explicit test fallback","requested_model":null,"effective_model":"openrouter/free"}' \
  HSM_ACP_VALIDATE_ONLY=1 \
  "$LAUNCHER"
test -d "$default_state/hsm-ii/company-os-desktop/provider-evidence"
test ! -e "$default_state/hsm-ii/company-os-desktop/provider-evidence.jsonl"
test ! -e "$ROOT/.hsm/company-os-desktop/provider-evidence.jsonl"

partial_output="$TEST_TMP/partial.out"
if "${base_env[@]}" \
  HSM_ACP_VERIFIED_COMPANY_ID=00000000-0000-0000-0000-000000000001 \
  "$LAUNCHER" >"$partial_output" 2>&1; then
  echo "expected a partial desktop authority handoff to fail" >&2
  exit 1
fi
grep -q 'incomplete authorization handoff' "$partial_output"
if grep -q 'test-secret-never-print' "$partial_output"; then
  echo "provider secret leaked in startup diagnostics" >&2
  exit 1
fi

"${base_env[@]}" \
  HSM_ACP_VERIFIED_COMPANY_ID=00000000-0000-0000-0000-000000000001 \
  HSM_ACP_VERIFIED_PRINCIPAL=test-owner \
  HSM_ACP_VERIFIED_SCOPES=company_os:tasks \
  "$LAUNCHER"

"${base_env[@]}" \
  HSM_ACP_PROVIDER_BASE_URL=https://explicit.example/v1 \
  HSM_ACP_MODEL=openrouter/free \
  HSM_ACP_VERIFIED_COMPANY_ID=00000000-0000-0000-0000-000000000001 \
  HSM_ACP_VERIFIED_PRINCIPAL=test-owner \
  HSM_ACP_VERIFIED_SCOPES=company_os:tasks \
  "$LAUNCHER"

protocol_output="$TEST_TMP/protocol.out"
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}' \
  '{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/private/tmp"}}' \
  | env -i \
      "PATH=$PATH" \
      "HOME=${HOME:-/tmp}" \
      "RUSTC_WRAPPER=" \
      "HSM_ACP_ENV_FILE=$TEST_TMP/provider.env" \
      "HSM_ACP_JOURNAL_PATH=$TEST_TMP/protocol-evidence.jsonl" \
      HSM_ACP_MODEL=openrouter/free \
      'HSM_ACP_VERIFIED_HOST_MODEL_BINDING={"schema":"hsm.company_os.host_model_binding.v1","provider":"openrouter","model":"openrouter/free","source":"company_adopted_fallback","attestation":{"authority":"company_os","reference":"company_active_model:openrouter/free"},"fallback_policy":"company_adopted","fallback_reason":"explicit test fallback","requested_model":null,"effective_model":"openrouter/free"}' \
      "$LAUNCHER" >"$protocol_output"
grep -q '"protocolVersion":1' "$protocol_output"
grep -q 'authorization required: verified principal lacks required scope company_os:tasks' "$protocol_output"

echo "company-os-acp launcher tests passed"
