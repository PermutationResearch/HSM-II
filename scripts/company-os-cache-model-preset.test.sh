#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/company-os-cache-model-preset.sh
source "$ROOT/scripts/company-os-cache-model-preset.sh"

(
  export HSM_COMPANY_OS_MODEL_PRESET=cache
  export HSM_OPENROUTER_CACHE_MODEL=openai/gpt-4.1-mini
  export DEFAULT_LLM_MODEL=openrouter/free
  apply_company_os_cache_model_preset >/dev/null 2>&1
  [[ "$HSM_AGENT_CHAT_PROVIDER" == openrouter ]]
  [[ "$DEFAULT_LLM_MODEL" == openai/gpt-4.1-mini ]]
  [[ "$HSM_AGENT_CHAT_MODEL" == openai/gpt-4.1-mini ]]
  [[ "$HSM_MODEL_ROUTING_JSON" == '{"low":"openai/gpt-4.1-mini","medium":"openai/gpt-4.1-mini","high":"openai/gpt-4.1-mini"}' ]]
)

(
  export HSM_COMPANY_OS_MODEL_PRESET=cache
  export HSM_OPENROUTER_STACK=1
  if apply_company_os_cache_model_preset >/dev/null 2>&1; then
    echo "cache preset accepted the explicit free stack" >&2
    exit 1
  fi
)

(
  export HSM_COMPANY_OS_MODEL_PRESET=cache
  export HSM_OPENROUTER_CACHE_MODEL='openrouter/free'
  if apply_company_os_cache_model_preset >/dev/null 2>&1; then
    echo "cache preset accepted a rotating free model" >&2
    exit 1
  fi
)

echo "company-os cache model preset: PASS"
