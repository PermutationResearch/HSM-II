#!/usr/bin/env bash
# Paper-smoke only — stack must already be up (or use company-os-harness.sh smoke).
# Delegates profile to scripts/lib/company-os-unified-harness.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

# shellcheck source=lib/company-os-unified-harness.sh
source "$REPO_ROOT/scripts/lib/company-os-unified-harness.sh"
company_os_unified_harness_init "$REPO_ROOT"

NEXT_URL="${NEXT_URL:-http://127.0.0.1:3050}"
HSM_URL="${HSM_URL:-http://127.0.0.1:3847}"
export NEXT_URL HSM_URL HSM_META_HARNESS_FORCE_WORKER=1

curl -sfS -m 5 "${NEXT_URL}/api/agent-chat-runtime" >/dev/null || {
  echo "error: Next not reachable at ${NEXT_URL}/api/agent-chat-runtime" >&2
  echo "  start stack: bash scripts/company-os-harness.sh up" >&2
  exit 1
}
curl -sfS -m 5 "${HSM_URL}/api/company/health" >/dev/null || {
  echo "error: hsm_console not reachable at ${HSM_URL}" >&2
  exit 1
}

if [[ "${HSM_AGENT_CHAT_PROVIDER}" == "ollama" ]]; then
  company_os_stop_ollama_embed_models
  bash "$REPO_ROOT/scripts/ollama-prewarm.sh"
fi

: "${MH_MIN_MEAN_SCORE:=0.6}"
: "${MH_MIN_FINALIZE_RATE:=0.65}"

if [[ "${MH_SMOKE_LEGACY:-0}" == "1" ]]; then
  TASKS="${MH_SMOKE_TASKS:-3}"
  exec python3 scripts/meta-harness/meta_harness.py --tasks "${TASKS}" \
    --min-mean-score "${MH_MIN_MEAN_SCORE}" \
    --min-finalize-rate "${MH_MIN_FINALIZE_RATE}"
else
  exec python3 scripts/meta-harness/meta_harness.py --paper-smoke \
    --min-mean-score "${MH_MIN_MEAN_SCORE}" \
    --min-finalize-rate "${MH_MIN_FINALIZE_RATE}"
fi
