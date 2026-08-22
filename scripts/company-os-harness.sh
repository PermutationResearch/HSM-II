#!/usr/bin/env bash
# Canonical Company OS harness — one stack, one profile, one doc.
#
#   config/COMPANY_OS_HARNESS.md
#   scripts/lib/company-os-unified-harness.sh
#
# Scored path: Next /api/agent-chat-reply/stream → HSM-II native ReAct worker → company_* tools
#
# Usage:
#   bash scripts/company-os-harness.sh [up|ideal|smoke|smoke-openrouter-free|smoke-react|smoke-code|ollama-smoke|run|harbor|profile]
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

MODE="${1:-up}"
HARNESS_UP_PID=""

cleanup_owned_stack() {
  if [[ -n "${HARNESS_UP_PID:-}" ]] && kill -0 "$HARNESS_UP_PID" 2>/dev/null; then
    kill "$HARNESS_UP_PID" 2>/dev/null || true
    wait "$HARNESS_UP_PID" 2>/dev/null || true
  fi
}
trap cleanup_owned_stack EXIT INT TERM

if [[ "$MODE" != "ollama-smoke" ]]; then
  export HSM_OPENROUTER_STACK=1
  export HSM_AGENT_CHAT_PROVIDER=openrouter
  export HSM_OPENROUTER_FREE_MODEL="${HSM_OPENROUTER_FREE_MODEL:-openai/gpt-oss-120b:free}"
  export HSM_WORKER_FREE_OPENROUTER_MODEL="${HSM_WORKER_FREE_OPENROUTER_MODEL:-${HSM_OPENROUTER_FREE_MODEL}}"
  export HSM_AGENT_CHAT_MODEL="${HSM_AGENT_CHAT_MODEL:-${HSM_OPENROUTER_FREE_MODEL}}"
  export DEFAULT_LLM_MODEL="${DEFAULT_LLM_MODEL:-${HSM_OPENROUTER_FREE_MODEL}}"
  export HSM_LLM_PROVIDER_ORDER=openrouter
  export HSM_EXECUTE_WORKER_BACKEND=hsm_native_worker
  export HSM_EXECUTOR=0
  export HSM_OLLAMA_SKIP_PREWARM=1
fi

# shellcheck source=lib/company-os-unified-harness.sh
source "$REPO_ROOT/scripts/lib/company-os-unified-harness.sh"
company_os_unified_harness_init "$REPO_ROOT"

assert_ports_available() {
  local p listeners
  for p in "${HSM_COMPANY_CONSOLE_PORT:-3050}" "${HSM_CONSOLE_PORT:-3847}" \
    "${HSM_CLAUDE_HARNESS_PORT:-3848}" "${HSM_EXECUTOR_PORT:-3849}"; do
    listeners="$(lsof -nP -iTCP:"$p" -sTCP:LISTEN -t 2>/dev/null || true)"
    if [[ -n "$listeners" ]]; then
      echo "error: port $p is already in use by pid(s): $listeners" >&2
      echo "  Stop the existing service or select another Company OS port; the harness will not kill unrelated processes." >&2
      return 1
    fi
  done
}

wait_for_stack() {
  local next_port="${HSM_COMPANY_CONSOLE_PORT:-3050}"
  local hsm_port="${HSM_CONSOLE_PORT:-3847}"
  local harness_port="${HSM_CLAUDE_HARNESS_PORT:-3848}"
  for _ in $(seq 1 90); do
    local ok=1
    curl -sfS -m 3 "http://127.0.0.1:${hsm_port}/api/company/health" >/dev/null || ok=0
    curl -sfS -m 3 "http://127.0.0.1:${next_port}/api/agent-chat-runtime" >/dev/null || ok=0
    if [[ "${HSM_CLAUDE_HARNESS:-0}" == "1" ]]; then
      curl -sfS -m 3 "http://127.0.0.1:${harness_port}/health" >/dev/null || ok=0
    fi
    if [[ "$ok" == "1" ]]; then
      return 0
    fi
    sleep 2
  done
  return 1
}

start_stack() {
  company_os_print_unified_profile
  echo "=== Starting Company OS harness stack ==="
  assert_ports_available
  bash "$REPO_ROOT/scripts/company-os-up.sh" > /tmp/hsm-company-os-harness-up.log 2>&1 &
  HARNESS_UP_PID=$!
  if ! wait_for_stack; then
    echo "error: stack did not become healthy (see /tmp/hsm-company-os-harness-up.log)" >&2
    tail -50 /tmp/hsm-company-os-harness-up.log >&2 || true
    exit 1
  fi
  if [[ "${HSM_AGENT_CHAT_PROVIDER:-openrouter}" == "ollama" ]]; then
    bash "$REPO_ROOT/scripts/ollama-prewarm.sh"
  fi
  export NEXT_URL="${NEXT_URL:-http://127.0.0.1:${HSM_COMPANY_CONSOLE_PORT:-3050}}"
  export HSM_URL="${HSM_URL:-http://127.0.0.1:${HSM_CONSOLE_PORT:-3847}}"
  python3 "$REPO_ROOT/scripts/meta-harness/preflight_stack.py"
  curl -sfS "${NEXT_URL}/api/agent-chat-runtime" | python3 -c "import json,sys; print(json.dumps(json.load(sys.stdin), indent=2))" || true
  echo "  company-os-up pid=$HARNESS_UP_PID (log: /tmp/hsm-company-os-harness-up.log)"
}

run_meta_harness() {
  local pack_flag=("$@")
  export NEXT_URL="${NEXT_URL:-http://127.0.0.1:3050}"
  export HSM_URL="${HSM_URL:-http://127.0.0.1:3847}"
  : "${MH_MIN_MEAN_SCORE:=0.6}"
  : "${MH_MIN_FINALIZE_RATE:=0.65}"
  exec python3 "$REPO_ROOT/scripts/meta-harness/meta_harness.py" \
    "${pack_flag[@]}" \
    --min-mean-score "$MH_MIN_MEAN_SCORE" \
    --min-finalize-rate "$MH_MIN_FINALIZE_RATE"
}

case "$MODE" in
  up)
    start_stack
    echo "Ready: bash scripts/company-os-harness.sh smoke"
    wait "$HARNESS_UP_PID"
    ;;
  ideal)
    start_stack
    echo "=== Ideal release smoke (OpenRouter free · ${HSM_AGENT_CHAT_MODEL}) ==="
    HSM_NEW_OPERATOR_AUTO_UP=0 HSM_NEW_OPERATOR_REQUIRE_GRADE=1 \
      bash "$REPO_ROOT/scripts/company-os-new-operator-smoke.sh"
    ;;
  smoke)
    start_stack
    echo "=== New-operator release smoke (OpenRouter free · ${HSM_AGENT_CHAT_MODEL}) ==="
    HSM_NEW_OPERATOR_AUTO_UP=0 HSM_NEW_OPERATOR_REQUIRE_GRADE=1 \
      bash "$REPO_ROOT/scripts/company-os-new-operator-smoke.sh"
    ;;
  smoke-openrouter-free)
    start_stack
    echo "=== New-operator release smoke (OpenRouter free · ${HSM_AGENT_CHAT_MODEL}) ==="
    HSM_NEW_OPERATOR_AUTO_UP=0 HSM_NEW_OPERATOR_REQUIRE_GRADE=1 \
      bash "$REPO_ROOT/scripts/company-os-new-operator-smoke.sh"
    ;;
  ollama-smoke)
    company_os_apply_ollama_eval_profile
    company_os_apply_smol_code_profile
    start_stack
    echo "=== Optional explicit Ollama meta-harness smoke (${HSM_AGENT_CHAT_MODEL}) ==="
    run_meta_harness --paper-smoke
    ;;
  smoke-react)
    export HSM_META_HARNESS_EXECUTE=agent_chat
    start_stack
    echo "=== Meta-harness paper-smoke (HSM-II native ReAct worker) ==="
    run_meta_harness --paper-smoke
    ;;
  smoke-react-8|full-8)
    export HSM_META_HARNESS_EXECUTE=agent_chat
    start_stack
    echo "=== Meta-harness 8 tasks (HSM-II native ReAct · ${HSM_AGENT_CHAT_MODEL}) ==="
    run_meta_harness
    ;;
  smoke-code)
    echo "error: smoke-code is an optional Ollama-only lane; use 'ollama-smoke' with OLLAMA_MODEL set." >&2
    exit 2
    ;;
  run)
    start_stack
    local cand="iter_harness_$(date -u +%Y%m%dT%H%MZ)"
    run_meta_harness \
      --pack "$REPO_ROOT/docs/company-os/examples/company-eval-pack.example.yaml" \
      --candidate-id "$cand"
    ;;
  harbor)
    bash "$REPO_ROOT/scripts/harbor-openrouter-free.sh" "${2:-eval/harbor-tasks/hsm-verdict-gate}"
    ;;
  gepa-optimize)
    : "${GEPA_CANDIDATE_DIR:=${HOME}/.hsm/meta-harness/candidates/iter00_180220}"
    echo "=== GEPA task prompt optimizer (source: ${GEPA_CANDIDATE_DIR}) ==="
    python3 "$REPO_ROOT/scripts/meta-harness/gepa_task_prompt_optimizer.py" \
      --candidate-dir "$GEPA_CANDIDATE_DIR" \
      --no-llm \
      --output "$REPO_ROOT/config/gepa-meta-harness-overrides.json"
    ;;
  gepa-smoke)
    start_stack
    echo "=== GEPA smoke: 3 failing tasks + evolved prompts (${HSM_AGENT_CHAT_MODEL}) ==="
    run_meta_harness --gepa-smoke
    ;;
  profile)
    company_os_print_unified_profile
    ;;
  fil-one-archive)
    bash "$REPO_ROOT/scripts/company-os-harness-fil-one-archive.sh" "${@:2}"
    ;;
  nightly)
    start_stack
    echo "=== Nightly: meta-harness smoke + Fil One archive ==="
    run_meta_harness --paper-smoke
    bash "$REPO_ROOT/scripts/company-os-harness-fil-one-archive.sh" --after-smoke
    if [[ "${HSM_TRACE_ROUTER:-0}" == "1" ]]; then
      bash "$REPO_ROOT/scripts/trace-router/nightly-train-activate.sh" || echo "trace-router nightly failed (non-fatal)" >&2
      bash "$REPO_ROOT/scripts/trace-router/ab-smoke.sh" || echo "trace-router A/B failed (non-fatal)" >&2
    fi
    ;;
  -h|--help)
    sed -n '1,12p' "$0"
    echo ""
    sed -n '1,40p' "$REPO_ROOT/config/COMPANY_OS_HARNESS.md"
    ;;
  *)
    echo "usage: $0 [up|ideal|smoke|smoke-openrouter-free|smoke-react|smoke-react-8|smoke-code|ollama-smoke|gepa-optimize|gepa-smoke|run|harbor|profile|fil-one-archive|nightly]" >&2
    exit 1
    ;;
esac
