# Shared Company OS harness profile — source from bash scripts only.
# Canonical entry: scripts/company-os-harness.sh
# Canonical doc:  config/COMPANY_OS_HARNESS.md

company_os_harness_repo_root() {
  local here="${BASH_SOURCE[1]:-${BASH_SOURCE[0]}}"
  cd "$(dirname "$here")/../.." && pwd
}

company_os_source_qwen3_env() {
  local root="${1:?}"
  if [[ -f "$root/config/qwen3-ollama.env" ]]; then
    # shellcheck source=/dev/null
    set -a && source "$root/config/qwen3-ollama.env" && set +a
  fi
}

# Base harness profile (agent-chat eval path — always HSM-II native ReAct for scored runs).
company_os_apply_base_harness_profile() {
  export HSM_AGENT_CHAT_PROVIDER="${HSM_AGENT_CHAT_PROVIDER:-openrouter}"
  export HSM_OPENROUTER_FREE_MODEL="${HSM_OPENROUTER_FREE_MODEL:-openai/gpt-oss-120b:free}"
  export HSM_WORKER_FREE_OPENROUTER_MODEL="${HSM_WORKER_FREE_OPENROUTER_MODEL:-${HSM_OPENROUTER_FREE_MODEL}}"
  export HSM_AGENT_CHAT_MODEL="${HSM_AGENT_CHAT_MODEL:-${HSM_OPENROUTER_FREE_MODEL}}"
  export DEFAULT_LLM_MODEL="${DEFAULT_LLM_MODEL:-${HSM_OPENROUTER_FREE_MODEL}}"
  export HSM_LLM_PROVIDER_ORDER="${HSM_LLM_PROVIDER_ORDER:-openrouter}"
  export HSM_WORKER_ALLOW_FREE="${HSM_WORKER_ALLOW_FREE:-1}"
  export HSM_OPENROUTER_STACK="${HSM_OPENROUTER_STACK:-1}"
  export HSM_EXECUTE_WORKER_BACKEND="${HSM_EXECUTE_WORKER_BACKEND:-hsm_native_worker}"
  export HSM_EXECUTOR="${HSM_EXECUTOR:-0}"
  if [[ "${HSM_EXECUTE_WORKER_BACKEND}" == "rlm_repl" ]]; then
    export HSM_EXECUTOR=1
  fi
  export HSM_MEMORY_RERANK_BRIDGE="${HSM_MEMORY_RERANK_BRIDGE:-0}"
  export HSM_META_HARNESS_FORCE_WORKER="${HSM_META_HARNESS_FORCE_WORKER:-1}"
  export HSM_META_HARNESS_EXECUTE="${HSM_META_HARNESS_EXECUTE:-agent_chat}"
  export HSM_OPERATOR_CHAT_NO_EVIDENCE_TIMEOUT_MS="${HSM_OPERATOR_CHAT_NO_EVIDENCE_TIMEOUT_MS:-0}"
  export HSM_CONTINUAL_HARNESS_LIVE="${HSM_CONTINUAL_HARNESS_LIVE:-1}"
  export HSM_CLAUDE_HARNESS="${HSM_CLAUDE_HARNESS:-0}"
  export HSM_OLLAMA_SKIP_PREWARM="${HSM_OLLAMA_SKIP_PREWARM:-0}"
}

# Explicit local Ollama eval. Set OLLAMA_MODEL to an installed local tag before using this profile.
# Smolagents-style code agent — Python actions via rlm-tools (no Next worker ReAct loop).
company_os_apply_smol_code_profile() {
  export HSM_META_HARNESS_EXECUTE=smol_code
  export HSM_CODE_AGENT_MAX_STEPS="${HSM_CODE_AGENT_MAX_STEPS:-6}"
  export HSM_CODE_AGENT_USE_SMOLAGENTS="${HSM_CODE_AGENT_USE_SMOLAGENTS:-0}"
  export HSM_CODE_TOOL_CALL_TIMEOUT_SEC="${HSM_CODE_TOOL_CALL_TIMEOUT_SEC:-120}"
}

company_os_apply_ollama_eval_profile() {
  : "${OLLAMA_MODEL:?Set OLLAMA_MODEL to an installed local Ollama tag for the optional Ollama eval profile}"
  export HSM_OLLAMA_EVAL=1
  export HSM_QWEN3_OLLAMA_CHAT="$OLLAMA_MODEL"
  export HSM_AGENT_CHAT_MODEL="$OLLAMA_MODEL"
  export DEFAULT_LLM_MODEL="$OLLAMA_MODEL"
  export HSM_AGENT_CHAT_PROVIDER=ollama
  export HSM_EXECUTE_WORKER_BACKEND=hsm_native_worker
  export HSM_EXECUTOR=0
  export HSM_MEMORY_RERANK_BRIDGE=0
  export HSM_MEMORY_EMBED_ENABLED=0
  export HSM_OPERATOR_WORKER_TIMEOUT_SEC=600
  export HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS=660000
  export HSM_OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS=900000
  export HSM_META_HARNESS_PENDING_WORKER_WAIT_MS=720000
  export HSM_HERMES_MAX_TURNS=4
  export HSM_META_HARNESS_OLLAMA_PAPER_SMOKE=1
  # Keep worker prompts small — typed-controller was injecting skill-catalog chunks (~13k chars) and
  # triggering turn-0 Ollama timeouts on local 4B.
  export HSM_TYPED_CONTROLLER_ENABLED=0
  export HSM_LLM_TURN0_RETRIES=3
  export HSM_OLLAMA_MAX_TOKENS=2048
  export HSM_META_HARNESS_OLLAMA_PREWARM_BETWEEN_TASKS=1
  export HSM_META_HARNESS_PENDING_WORKER_POLL_MS=5000
  # Stop polling once worker log shows unrecoverable turn-0 LLM failure (was 281× ~12 min).
  export HSM_META_HARNESS_FAIL_FAST_LLM_UNAVAILABLE=1
  # Default local smoke: Python code agent + rlm-tools (not ReAct JSON worker loop).
  company_os_apply_smol_code_profile
}

company_os_stop_ollama_embed_models() {
  if ! command -v ollama >/dev/null 2>&1; then
    return 0
  fi
  echo "=== Stopping Ollama embed/rerank models (free GPU for ${HSM_AGENT_CHAT_MODEL:-chat}) ==="
  local tag
  for tag in \
    "${HSM_EMBED_MODEL:-qwen3-embedding:0.6b}" \
    "${HSM_MEMORY_RERANK_OLLAMA_MODEL:-}" \
    "${HSM_QWEN3_OLLAMA_RERANK:-dengcao/Qwen3-Reranker-0.6B:Q8_0}"; do
    [[ -n "$tag" && "$tag" != "${HSM_AGENT_CHAT_MODEL:-}" ]] || continue
    ollama stop "$tag" 2>/dev/null || true
  done
  ollama ps 2>/dev/null || true
}

company_os_print_unified_profile() {
  cat <<EOF
Company OS unified harness
  doc:            config/COMPANY_OS_HARNESS.md
  scored path:    POST /api/agent-chat-reply/stream → execute-worker (${HSM_EXECUTE_WORKER_BACKEND})
  meta-harness:   ${HSM_META_HARNESS_EXECUTE} force_worker=${HSM_META_HARNESS_FORCE_WORKER} code_steps=${HSM_CODE_AGENT_MAX_STEPS:-n/a}
  chat model:     ${HSM_AGENT_CHAT_PROVIDER} / ${HSM_AGENT_CHAT_MODEL:-?}
  worker timeout: ${HSM_OPERATOR_WORKER_TIMEOUT_SEC:-?}s  telemetry_exec=${HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS:-?}ms
  react turns:    ${HSM_HERMES_MAX_TURNS:-?}  embed=${HSM_MEMORY_EMBED_ENABLED:-?}  rerank_bridge=${HSM_MEMORY_RERANK_BRIDGE}
  ax sidecar:     HSM_CLAUDE_HARNESS=${HSM_CLAUDE_HARNESS} model=${HSM_AX_MODEL:-${HSM_AGENT_CHAT_MODEL:-?}} (optional, not scored)
  intel:          codegraph=${HSM_CODEGRAPH_ENABLED:-?} graphjin=${HSM_GRAPHJIN_ENABLED:-0} graphify=${HSM_GRAPHIFY_ENABLED:-?}
  unified doc:    config/COMPANY_OS_UNIFIED_STACK.md
  ollama eval:    HSM_OLLAMA_EVAL=${HSM_OLLAMA_EVAL:-0}  typed_controller=${HSM_TYPED_CONTROLLER_ENABLED:-?}  turn0_retries=${HSM_LLM_TURN0_RETRIES:-?}
  paper_smoke:  ${HSM_META_HARNESS_OLLAMA_PAPER_SMOKE:-0}  prewarm_between_tasks=${HSM_META_HARNESS_OLLAMA_PREWARM_BETWEEN_TASKS:-0}
  URLs:           NEXT=${NEXT_URL:-http://127.0.0.1:3050}  HSM=${HSM_URL:-http://127.0.0.1:3847}
EOF
}

# Source profiles for the canonical OpenRouter-free regression or an explicit Ollama eval.
company_os_unified_harness_init() {
  local root="${1:?}"
  if [[ "${HSM_AGENT_CHAT_PROVIDER:-openrouter}" == "ollama" || "${HSM_OLLAMA_EVAL:-0}" == "1" ]]; then
    company_os_source_qwen3_env "$root"
  fi
  company_os_apply_base_harness_profile
  if [[ "${HSM_AGENT_CHAT_PROVIDER}" == "ollama" || "${HSM_OLLAMA_EVAL:-0}" == "1" ]]; then
    company_os_apply_ollama_eval_profile
    company_os_stop_ollama_embed_models
  fi
}
