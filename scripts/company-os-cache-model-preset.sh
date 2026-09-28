#!/usr/bin/env bash
# Optional pinned, provider-cache-capable OpenRouter route. Sourced by
# company-os-up.sh after dotenv loading so the operator's preset wins.

apply_company_os_cache_model_preset() {
  local preset="${HSM_COMPANY_OS_MODEL_PRESET:-}"
  [[ -n "$preset" ]] || return 0
  if [[ "$preset" != "cache" ]]; then
    echo "error: HSM_COMPANY_OS_MODEL_PRESET must be cache when set." >&2
    return 1
  fi
  if [[ "${HSM_OPENROUTER_STACK:-0}" == "1" ]]; then
    echo "error: cache model preset conflicts with HSM_OPENROUTER_STACK=1 (free route)." >&2
    return 1
  fi
  case "${HSM_COMPANY_OS_CHAT_PROVIDER_PRESET:-}" in
    ""|openrouter) ;;
    *) echo "error: cache model preset requires the OpenRouter provider." >&2; return 1 ;;
  esac

  local model="${HSM_OPENROUTER_CACHE_MODEL:-openai/gpt-4.1-mini}"
  if [[ ! "$model" =~ ^[A-Za-z0-9._:/-]+$ ]]; then
    echo "error: HSM_OPENROUTER_CACHE_MODEL must be a plain OpenRouter model id." >&2
    return 1
  fi
  if [[ "$model" == "openrouter/free" || "$model" == *:free ]]; then
    echo "error: cache model preset requires a pinned paid model with measured cache support." >&2
    return 1
  fi
  export HSM_AGENT_CHAT_PROVIDER=openrouter
  export HSM_LLM_PROVIDER_ORDER=openrouter
  export DEFAULT_LLM_MODEL="$model"
  export HSM_AGENT_CHAT_MODEL="$model"
  export HSM_MODEL_ROUTING_JSON="{\"low\":\"$model\",\"medium\":\"$model\",\"high\":\"$model\"}"
  echo "Company OS cache model preset: $model (paid OpenRouter route; gateway spend caps apply)." >&2
}
