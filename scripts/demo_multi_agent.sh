#!/usr/bin/env bash
# Demo: council offline + optional live LLM.
#
# Usage from repo root:
#   ./scripts/demo_multi_agent.sh
#   LIVE=1 ./scripts/demo_multi_agent.sh              # LLM: 2 workers
#   LIVE=1 COMPLEX=1 ./scripts/demo_multi_agent.sh      # LLM: 4 specialists + synthesizer + extra offline Debate/stigmergic
#
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "=== Part A: hsm-council-demo (offline council; LIVE=1 for LLM; COMPLEX=1 for bigger demo) ==="
ARGS=()
[[ "${COMPLEX:-}" == "1" ]] && ARGS+=(--complex)
if [[ "${LIVE:-}" == "1" ]]; then
  ARGS+=(--live)
fi
if [[ ${#ARGS[@]} -gt 0 ]]; then
  cargo run -q -p hyper-stigmergy --features research-tools --bin hsm-council-demo -- "${ARGS[@]}"
else
  cargo run -q -p hyper-stigmergy --features research-tools --bin hsm-council-demo
fi
