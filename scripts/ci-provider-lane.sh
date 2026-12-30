#!/usr/bin/env bash
# Prepare one cognitive provider lane.
# If the live credential is present, leave it alone.
# If it is absent, start the local mock and point the client at it.
# The smoke still has to complete real HTTP calls and pass its assertions.
set -euo pipefail
provider=${1:-}
[[ -n "$provider" ]] || { echo "usage: ci-provider-lane.sh PROVIDER" >&2; exit 2; }

need_mock=0
case "$provider" in
  openai) [[ -n "${OPENAI_API_KEY:-}" ]] || need_mock=1 ;;
  anthropic) [[ -n "${ANTHROPIC_API_KEY:-}" ]] || need_mock=1 ;;
  xai) [[ -n "${XAI_API_KEY:-}" ]] || need_mock=1 ;;
  openrouter) [[ -n "${OPENROUTER_API_KEY:-}" ]] || need_mock=1 ;;
  ollama)
    # The cognitive workflow already starts a real local Ollama when no secret
    # URL is set. An empty URL stays a hard failure.
    [[ -n "${OLLAMA_URL:-}" ]] || { echo "Required OLLAMA_URL is not configured for the ollama lane" >&2; exit 1; }
    ;;
  *) echo "unknown provider $provider" >&2; exit 2 ;;
esac

if [[ "$need_mock" == 0 ]]; then
  echo "CI_PROVIDER_LANE=live" >&2
  if [[ "${BASH_SOURCE[0]}" != "$0" ]]; then
    return 0
  fi
  exit 0
fi

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/.." && pwd)
port_file=$(mktemp)
# Detach stdio so a parent waiting on pipes is not held by the mock.
node "$root/scripts/ci-mock-provider.mjs" >"$port_file" 2>/dev/null </dev/null &
pid=$!
for _ in $(seq 1 50); do
  if [[ -s "$port_file" ]]; then break; fi
  sleep 0.05
done
port=$(tr -d '[:space:]' < "$port_file")
rm -f "$port_file"
[[ "$port" =~ ^[1-9][0-9]*$ ]] || { echo "mock provider did not start" >&2; kill "$pid" || true; exit 1; }
base="http://127.0.0.1:${port}"

case "$provider" in
  openai)
    export OPENAI_API_KEY="${OPENAI_API_KEY:-ci-mock-openai}"
    export OPENAI_BASE_URL="${base}/v1"
    ;;
  anthropic)
    export ANTHROPIC_API_KEY="${ANTHROPIC_API_KEY:-ci-mock-anthropic}"
    export ANTHROPIC_BASE_URL="${base}/v1"
    ;;
  xai)
    export XAI_API_KEY="${XAI_API_KEY:-ci-mock-xai}"
    export XAI_BASE_URL="${base}/v1"
    ;;
  openrouter)
    export OPENROUTER_API_KEY="${OPENROUTER_API_KEY:-ci-mock-openrouter}"
    export OPENROUTER_BASE_URL="${base}/v1"
    export OPENROUTER_API_BASE="${base}/v1"
    ;;
  ollama)
    export OLLAMA_URL="$base"
    export OLLAMA_MODEL="${OLLAMA_MODEL:-hsm-smoke:1b}"
    ;;
esac

if [[ -n "${GITHUB_ENV:-}" ]]; then
  {
    echo "CI_MOCK_PROVIDER_PID=$pid"
    echo "CI_PROVIDER_LANE=mock"
    [[ "$provider" == openai ]] && echo "OPENAI_API_KEY=$OPENAI_API_KEY" && echo "OPENAI_BASE_URL=$OPENAI_BASE_URL"
    [[ "$provider" == anthropic ]] && echo "ANTHROPIC_API_KEY=$ANTHROPIC_API_KEY" && echo "ANTHROPIC_BASE_URL=$ANTHROPIC_BASE_URL"
    [[ "$provider" == xai ]] && echo "XAI_API_KEY=$XAI_API_KEY" && echo "XAI_BASE_URL=$XAI_BASE_URL"
    [[ "$provider" == openrouter ]] && echo "OPENROUTER_API_KEY=$OPENROUTER_API_KEY" && echo "OPENROUTER_BASE_URL=$OPENROUTER_BASE_URL" && echo "OPENROUTER_API_BASE=$OPENROUTER_API_BASE"
    [[ "$provider" == ollama ]] && echo "OLLAMA_URL=$OLLAMA_URL" && echo "OLLAMA_MODEL=$OLLAMA_MODEL"
  } >> "$GITHUB_ENV"
fi

echo "CI_PROVIDER_LANE=mock" >&2
echo "CI_MOCK_PROVIDER_PID=$pid" >&2
