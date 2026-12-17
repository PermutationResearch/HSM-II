#!/usr/bin/env bash
# Launch the local macOS stack after installing dependencies and model files.
# The sandbox covers this process tree. Independently running daemons and
# browsers need their own outbound controls.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
if [[ ! -x /usr/bin/sandbox-exec ]]; then
  echo "Offline launcher requires macOS sandbox-exec. Refusing an unrestricted launch." >&2
  exit 1
fi

provider="${HSM_COMPANY_OS_CHAT_PROVIDER_PRESET:-${HSM_AGENT_CHAT_PROVIDER:-ollama}}"
case "$provider" in
  ollama|vllm) ;;
  *) echo "Offline chat requires ollama or vllm." >&2; exit 1 ;;
esac
for model in "${HSM_AGENT_CHAT_MODEL:-}" "${OLLAMA_MODEL:-}" "${HSM_WORKER_LLM_MODEL:-}" "${DEFAULT_LLM_MODEL:-}"; do
  case "$model" in
    *:cloud*|*-cloud*|*:free) echo "Hosted model tags are disabled offline." >&2; exit 1 ;;
  esac
done
export HSM_COMPANY_OS_OFFLINE=1 HSM_COMPANY_OS_IGNORE_ENV_FILES=1
export HSM_COMPANY_OS_CHAT_PROVIDER_PRESET="$provider" HSM_LLM_PROVIDER_ORDER="$provider"
export HSM_OPENROUTER_STACK=0 HSM_COMPANY_OS_SKIP_DOCKER=1
export CARGO_NET_OFFLINE=true NEXT_TELEMETRY_DISABLED=1 OLLAMA_NO_CLOUD=1
unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy
unset OPENROUTER_API_KEY OPENAI_API_KEY ANTHROPIC_API_KEY HSM_REPUTATION_API_KEY

if [[ "${1:-}" == "--certify" ]]; then
  [[ "$provider" == ollama ]] || { echo "Certification needs a local Ollama model" >&2; exit 1; }
  set -- node "$root/scripts/company-os-offline-certify.mjs"
else
  set -- /bin/bash "$root/scripts/company-os-up.sh" "$@"
fi

exec /usr/bin/sandbox-exec -p '(version 1)
(allow default)
(deny network-outbound (remote ip "*:*"))
(allow network-outbound (remote ip "localhost:*"))' "$@"
