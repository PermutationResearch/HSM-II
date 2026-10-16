#!/usr/bin/env bash
# One command: Company OS Postgres when needed, hsm_console, company-console (Next dev),
# OpenRouter-backed native worker chat, and optional sidecar harness services only when requested.
#
# Usage (from repo root):
#   bash scripts/company-os-up.sh
#
# Env (optional):
#   HSM_COMPANY_OS_DATABASE_URL — if already set (non-empty), Docker Postgres is NOT started.
#   HSM_CONSOLE_PORT              — default 3847 (hsm_console)
#   HSM_COMPANY_OS_STATE_HOME     — existing absolute owned API state directory; passes --config without changing HSMII_HOME
#   HSM_COMPANY_CONSOLE_PORT      — default 3050 (next dev)
#   HSM_COMPANY_OS_OUTSIDE_AGENTS=1 — start the authenticated desktop MCP bridge (Zeron engine must be running)
#   HSM_COMPANY_OS_SKIP_DOCKER=1  — skip Docker Postgres and prefer local Postgres bootstrap
#   HSM_COMPANY_OS_SKIP_CONSOLE=1 — do not start hsm_console (Next only); API must already listen on HSM_CONSOLE_PORT
#   HSM_OPERATOR_CHAT_WORKER_FIRST=0 — chat-first / heuristic routing only (opt out of agentic-default)
#   HSM_COMPANY_OS_RELEASE=1      — run `cargo build --release` then target/release/hsm_console
#   HSM_CARGO_NO_DEFAULT_FEATURES=1 — build hsm_console without default Cargo features
#                                   (skips legacy RooDB/MySQL for Postgres-only runtime QA)
#   HSM_SKILL_EXTERNAL_DIRS       — optional extra SKILL.md trees; this script prepends <repo>/skills when absent
#   HSM_AGENT_CHAT_PROVIDER       — default `openrouter`; supported local lanes include `ollama` and `vllm`
#   HSM_EXECUTION_BACKEND         — `native` (default), `codex`, or `claude`; `codex` selects the local subscription lane
#   HSM_EXECUTE_WORKER_BACKEND    — default `hsm_native_worker` (HSM-II native ReAct worker)
#   HSM_OPENROUTER_FREE_MODEL       — when using OpenRouter, default for `DEFAULT_LLM_MODEL` /
#                                   `HSM_AGENT_CHAT_MODEL` / uniform `HSM_MODEL_ROUTING_JSON` if those are unset
#   HSM_COMPANY_OS_MODEL_PRESET=cache — opt into a pinned paid OpenRouter model with measured prompt-cache hits
#   HSM_OPENROUTER_CACHE_MODEL     — model for that preset (default openai/gpt-4.1-mini)
#   HSM_MODEL_ROUTING_JSON / DEFAULT_LLM_MODEL / HSM_AGENT_CHAT_MODEL — optional overrides (not overwritten when set)
#   HSM_SRT / HSM_TOOL_SANDBOX    — SRT is optional; set `HSM_SRT=1 HSM_TOOL_SANDBOX=srt` to enable it
#   HSM_COMPANY_OS_ALLOW_DEGRADED — unset: the default OpenRouter lane starts UI/API-only when no key is set;
#                                   0: refuse to start without it (container credential boundary); 1: also for vLLM
#   HSM_COMPANY_OS_IGNORE_ENV_FILES=1 — ignore repo .env and Console .env.local (CI/diagnostic isolation)
#   HSM_COMPANY_OS_SKIP_BUILD=1    — launch an existing hsm_console binary without invoking Cargo
#   HSM_OTEL_LEDGER_PROJECTION=1   — build with `otlp-telemetry` and project finished runs to OpenSearch
#                                    (docs/company-os/OPENSEARCH_AGENT_TRACES.md)
#   HSM_CONSOLE_STARTUP_RETRIES   — retry initial hsm_console startup (default 5)
#   HSM_CONSOLE_STARTUP_RETRY_DELAY_SECS — first retry delay, doubled up to 30s (default 2)
#   HSM_COMPANY_API_BEARER_FILE    — private stable local API bearer material (default: <HSMII_HOME>/company-os-api.bearer)
#   HSM_COMPANY_OS_PLATFORM_PRINCIPAL — optional named identity for global control-plane mutations; tenant owners never qualify
#   HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE — private platform token material (default: <HSMII_HOME>/company-os-platform-principal.token)
#   HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH=1 — explicit test-only opt-in to the insecure local bypass
#   HSM_SUPERVISOR_STABLE_UPTIME_SECONDS — healthy uptime before restart backoff resets (default 30)
#   HSM_DOCKER_BASH               — default `0` for Company OS up (avoid docker-wrapped bash in worker runs);
#                                   host bash then runs under HSM_BASH_ISOLATE (macOS: seatbelt by default;
#                                   bare Linux host: refused unless firejail/unshare or HSM_UNSAFE_HOST_BASH=1)
#   HSM_RTK_MODE                  — `auto` (default), `disabled`, or `required` for governed bash output projection
#   HSM_RTK_BIN                   — RTK executable name/path (default: `rtk`)
#                                 Default is `HSM_SRT=0 HSM_TOOL_SANDBOX=docker`.
#   OLLAMA_URL                    — default http://127.0.0.1:11434
#   OLLAMA_MODEL / HSM_AGENT_CHAT_MODEL — local model tag to use for company-console agent chat
#   HSM_EMBED_MODEL               — default qwen3-embedding:0.6b (company memory hybrid)
#   HSM_EMBED_DIM                 — default 768 (pgvector width; truncates Qwen3 1024-d)
#   HSM_EMBED_BACKEND             — ollama (default) or openai for LM Studio :1234/v1/embeddings
#   HSM_MEMORY_RERANK_URL         — default http://127.0.0.1:8765/rerank when bridge enabled
#   HSM_MEMORY_RERANK_BRIDGE=1    — start scripts/memory-rerank-bridge.py (Qwen3-Reranker upstream)
#   HSM_MEMORY_RERANK_LLAMACPP_URL — upstream rerank API (default http://127.0.0.1:1234/v1/rerank)
#   See docs/company-os/QWEN3_LOCAL_MEMORY.md
#
# ── Optional Claude/Ax harness sidecar ────────────────────────────────────────
#   HSM_CLAUDE_HARNESS=1          — start the TypeScript claude-harness service (port 3848)
#                                   execute-worker will route tasks to claude -p --output-format stream-json
#   HSM_CLAUDE_HARNESS_PORT       — default 3848 (claude-harness listen port)
#   HSM_CLAUDE_MAX_TURNS          — default 30 (max agent turns for harness runs)
#
# ── Optional executor service (pi-executor code-execution model) ──────────────
#   HSM_EXECUTOR=1                — start the executor service alongside the harness
#                                   Provides execute(code)/resume(id) tools to the agent.
#                                   Requires HSM_CLAUDE_HARNESS=1.
#   HSM_EXECUTOR_PORT             — default 3849
#   HSM_EXECUTOR_SOURCE_ADMIN_TOKEN — optional dedicated bearer for host-only source registration
#   HSM_EXECUTOR_CONTROL_TOKEN      — optional dedicated bearer for executor lifecycle control
#   HSM_AGENT_CHAT_HARNESS=1        — start extracted agent-chat harness (Console NDJSON proxy)
#   HSM_AGENT_CHAT_HARNESS_PORT   — default 3850 (3850 avoids clash with executor on 3849)
#   HSM_EXTRACTED_HARNESSES=1       — start claude-harness + agent-chat-harness (Ax /run-ax on 3848)
#                                   These three sidecar flags are honored only from the launching
#                                   shell; values in .env / Console .env.local are ignored.
#   HSM_EXECUTOR_CWD              — working directory for executor sandbox (default: repo root)
#   HSM_ELICITATION_CALLBACK_URL  — set automatically to harness elicit-notify endpoint
#
# Host bash/argv tools can opt into Anthropic `srt` with `HSM_SRT=1` (see repo `src/harness/srt_sandbox.rs`).
# Stop: Ctrl+C (stops Next + hsm_console). Postgres container is left running (data kept).
#       To stop DB:  bash scripts/company_os_postgres.sh down
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
_explicit_br_bv_binding_file="${HSM_BR_BV_BINDING_FILE:-}"

redact_database_url() {
  local url="${1:-}"
  if [[ "$url" == *"://"* && "$url" == *"@"* ]]; then
    printf '%s://***:***@%s\n' "${url%%://*}" "${url#*@}"
  elif [[ -n "$url" ]]; then
    printf '<configured>\n'
  else
    printf '<unset>\n'
  fi
}

assert_private_env_file() {
  local env_file="${1:?env file path required}"
  local env_mode
  if [[ -L "$env_file" ]]; then
    echo "error: refusing symlink environment file: $env_file" >&2
    return 1
  fi
  env_mode="$(stat -f '%Lp' "$env_file" 2>/dev/null || stat -c '%a' "$env_file" 2>/dev/null)" || {
    echo "error: cannot inspect environment file permissions: $env_file" >&2
    return 1
  }
  case "$env_mode" in
    400|600) ;;
    *)
      echo "error: environment file must not be readable by group or other users: $env_file (mode $env_mode); run chmod 600 '$env_file'" >&2
      return 1
      ;;
  esac
}

CC="${CC:-$ROOT/web/company-console}"
_explicit_unpublished_migrations="${HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS:-}"

# Eval sidecars (claude-harness :3848, agent-chat-harness :3850) start only when
# the launching shell asks for them. The env files below are shared with the
# Console and the Rust binary, so a flag left in web/company-console/.env.local
# booted two services the Company path never calls. Ignored flags are exported
# as 0 so the binary's own dotenv pass cannot re-enable them.
CALLER_OWNED_SIDECAR_FLAGS="HSM_EXTRACTED_HARNESSES HSM_CLAUDE_HARNESS HSM_AGENT_CHAT_HARNESS"
capture_caller_sidecar_flags() {
  local name
  for name in $CALLER_OWNED_SIDECAR_FLAGS; do
    if [[ -n "${!name+x}" ]]; then
      printf -v "_caller_has_$name" '%s' 1
      printf -v "_caller_value_$name" '%s' "${!name}"
    else
      printf -v "_caller_has_$name" '%s' 0
    fi
  done
}
restore_caller_sidecar_flags() {
  local name has_var value_var
  for name in $CALLER_OWNED_SIDECAR_FLAGS; do
    has_var="_caller_has_$name"
    value_var="_caller_value_$name"
    if [[ "${!has_var}" == "1" ]]; then
      export "$name=${!value_var}"
    else
      if [[ -n "${!name:-}" && "${!name}" != "0" ]]; then
        echo "note: ignoring $name=${!name} from env files; eval sidecars start only when the launching shell sets it" >&2
      fi
      export "$name=0"
    fi
    unset "$has_var" "$value_var"
  done
}
capture_caller_sidecar_flags
# Env files come from the shared contract (config/env-files.txt), read by this
# script, the br/bv opener, and the Rust binary alike. This list used to be
# hardcoded per script: company-os-up.sh read two files and open-br-bv-tldraw.sh
# read three, so a server started here came up without the Beads executor
# credential from .env.br-bv.local and answered 401 to every governed evidence
# write. Add a file to config/env-files.txt, never to one launcher.
if [[ "${HSM_COMPANY_OS_IGNORE_ENV_FILES:-0}" != "1" ]]; then
  _env_list="$ROOT/config/env-files.txt"
  if [[ -f "$_env_list" ]]; then
    while IFS= read -r _env_rel; do
      _env_rel="${_env_rel%%#*}"
      _env_rel="$(printf '%s' "$_env_rel" | awk '{$1=$1;print}')"
      [[ -n "$_env_rel" ]] || continue
      [[ -f "$ROOT/$_env_rel" ]] || continue
      assert_private_env_file "$ROOT/$_env_rel"
      set -a
      # shellcheck disable=SC1090
      . "$ROOT/$_env_rel"
      set +a
    done < "$_env_list"
    unset _env_rel
  else
    echo "warning: $_env_list is missing; falling back to .env and Console .env.local only" >&2
    for _env_fallback in "$ROOT/.env" "$CC/.env.local"; do
      [[ -f "$_env_fallback" ]] || continue
      assert_private_env_file "$_env_fallback"
      set -a
      # shellcheck disable=SC1090
      . "$_env_fallback"
      set +a
    done
    unset _env_fallback
  fi
  unset _env_list
fi

# A private recovery or desktop launch may explicitly authorize a precise
# migration set. Preserve that caller-owned decision across dotenv loading;
# otherwise a stale or empty repo env file can silently erase it.
if [[ -n "$_explicit_unpublished_migrations" ]]; then
  export HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS="$_explicit_unpublished_migrations"
fi
unset _explicit_unpublished_migrations
restore_caller_sidecar_flags

# Loading checkout env files above may restore a migration-owner URL that the
# managed desktop intentionally excluded. Ordinary desktop startup uses the
# existing schema and runtime lanes; only explicit migration mode acquires it.
if [[ "${HSM_COMPANY_OS_DESKTOP_MANAGED_RUNTIME:-0}" == "1" \
  && "${HSM_COMPANY_OS_AUTO_MIGRATE:-0}" == "0" ]]; then
  export HSM_COMPANY_OS_MIGRATION_DATABASE_URL=""
fi

# A frozen desktop code root need not be the API's durable state home. Resolve
# this explicit selection before local auth or launcher locks can create data.
# Never create or silently replace an existing operator state directory.
if [[ "${HSM_COMPANY_OS_STATE_HOME+x}" == "x" ]]; then
  if [[ "$HSM_COMPANY_OS_STATE_HOME" != /* || ! -d "$HSM_COMPANY_OS_STATE_HOME" \
    || -L "$HSM_COMPANY_OS_STATE_HOME" || ! -O "$HSM_COMPANY_OS_STATE_HOME" ]]; then
    echo "error: HSM_COMPANY_OS_STATE_HOME must name an absolute, owned, existing directory without a symlink." >&2
    exit 1
  fi
fi

# Finite model-gateway ceilings for companies without a gateway policy row. The
# developer path supplies the same defaults as the installer, Compose, and the
# gateway's own platform fallback; set a larger value in .env to raise them.
export HSM_GATEWAY_DEFAULT_DAILY_SPEND_CAP_USD="${HSM_GATEWAY_DEFAULT_DAILY_SPEND_CAP_USD:-25}"
export HSM_GATEWAY_DEFAULT_MONTHLY_SPEND_CAP_USD="${HSM_GATEWAY_DEFAULT_MONTHLY_SPEND_CAP_USD:-250}"
export HSM_GATEWAY_DEFAULT_MAX_THREAD_TURNS="${HSM_GATEWAY_DEFAULT_MAX_THREAD_TURNS:-200}"
export HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN="${HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN:-200000}"
# USD per 1k completion tokens; the gateway refuses paid work when this is unset.
export HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD="${HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD:-0.002}"

# RTK is an optional projection after the original bash command passes Company
# OS admission. Its local recall store sits under the Company OS data home, and
# telemetry is disabled for product and development runs.
export HSM_RTK_MODE="${HSM_RTK_MODE:-auto}"
export HSM_RTK_BIN="${HSM_RTK_BIN:-rtk}"
_rtk_data_home="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
export HSM_RTK_RECALL_DB="${HSM_RTK_RECALL_DB:-${_rtk_data_home}/rtk/recall.db}"
export RTK_TELEMETRY_DISABLED=1
unset _rtk_data_home

# An explicit isolated binding wins over the normal repo binding loaded by the
# shared env contract. This supports proof/recovery environments without
# rewriting the operator's canonical `.env.br-bv.local` identity.
export HSM_BR_BV_BINDING_FILE="${_explicit_br_bv_binding_file:-$ROOT/.env.br-bv.local}"
if [[ -n "$_explicit_br_bv_binding_file" && -f "$HSM_BR_BV_BINDING_FILE" ]]; then
  assert_private_env_file "$HSM_BR_BV_BINDING_FILE"
  set -a
  # shellcheck disable=SC1090
  . "$HSM_BR_BV_BINDING_FILE"
  set +a
fi
unset _explicit_br_bv_binding_file

# The executor bearer is valid for one Company OS tenant only. The explicit
# variable wins; normal repo-local launches bind it to the canonical company
# selected by .env.br-bv.local.
if [[ -n "${HSM_BEADS_OUTBOX_EXECUTOR_TOKEN:-}" ]] \
  && [[ -z "${HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID:-}" ]] \
  && [[ -n "${HSM_COMPANY_ID:-}" ]]; then
  export HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID="$HSM_COMPANY_ID"
fi

# Normal local launches fail closed even when a legacy .env requests no-auth.
# The explicit test opt-in is isolated in the helper; child processes inherit
# the bearer through the environment, never through command arguments.
# shellcheck source=scripts/company-os-local-auth.sh
source "$ROOT/scripts/company-os-local-auth.sh"

# Operator routes never default to open auth: with no OPERATOR_SECRET the helper
# generates one into a private file under the auth home (open mode needs an
# explicit HSM_OPERATOR_AUTH_OPEN=1). It exports before any child starts so
# hsm_console and the agent tools hold the same secret as the Console.
# shellcheck source=scripts/company-os-operator-auth.sh
source "$ROOT/scripts/company-os-operator-auth.sh"

# Parent-shell / CLI preset wins over .env.local Ollama defaults (e.g. OpenRouter :free stack).
if [[ -n "${HSM_COMPANY_OS_CHAT_PROVIDER_PRESET:-}" ]]; then
  case "${HSM_COMPANY_OS_CHAT_PROVIDER_PRESET}" in
    ollama|vllm|openrouter) ;;
    *)
      echo "error: HSM_COMPANY_OS_CHAT_PROVIDER_PRESET must be ollama, vllm, or openrouter." >&2
      exit 1
      ;;
  esac
  export HSM_AGENT_CHAT_PROVIDER="$HSM_COMPANY_OS_CHAT_PROVIDER_PRESET"
  # A provider preset is a complete route selection, not merely a display
  # label. Do not retain a stale multi-provider order from a sourced env file.
  export HSM_LLM_PROVIDER_ORDER="$HSM_AGENT_CHAT_PROVIDER"
fi
if [[ "${HSM_OPENROUTER_STACK:-0}" == "1" && -z "${HSM_COMPANY_OS_CHAT_PROVIDER_PRESET:-}" ]]; then
  export HSM_AGENT_CHAT_PROVIDER=openrouter
  export HSM_WORKER_ALLOW_FREE="${HSM_WORKER_ALLOW_FREE:-1}"
  _or_free="${HSM_WORKER_FREE_OPENROUTER_MODEL:-${HSM_OPENROUTER_FREE_MODEL:-}}"
  if [[ -z "$_or_free" ]]; then
    _or_free="openai/gpt-oss-120b:free"
  fi
  # Force OpenRouter :free lane — do not keep Ollama tags from web/company-console/.env.local.
  export HSM_WORKER_FREE_OPENROUTER_MODEL="$_or_free"
  export HSM_OPENROUTER_FREE_MODEL="$_or_free"
  export DEFAULT_LLM_MODEL="$_or_free"
  export HSM_AGENT_CHAT_MODEL="$_or_free"
  export HSM_LLM_PROVIDER_ORDER=openrouter
  export HSM_EXECUTE_WORKER_BACKEND="${HSM_EXECUTE_WORKER_BACKEND:-hsm_native_worker}"
  export HSM_EXECUTOR="${HSM_EXECUTOR:-1}"
  export HSM_CLAUDE_HARNESS="${HSM_CLAUDE_HARNESS:-0}"
  export HSM_OLLAMA_SKIP_PREWARM=1
  export HSM_MODEL_ROUTING_JSON="{\"low\":\"$_or_free\",\"medium\":\"$_or_free\",\"high\":\"$_or_free\"}"
  unset _or_free
fi

# shellcheck source=scripts/company-os-cache-model-preset.sh
source "$ROOT/scripts/company-os-cache-model-preset.sh"
apply_company_os_cache_model_preset || exit 1

ollama_model_exists() {
  local target="$1"
  [[ -n "$target" ]] || return 1
  # Ollama list prints "name:latest" — match exact tag or name:latest.
  ollama list 2>/dev/null | awk 'NR>1 {print $1}' | grep -E "^${target}(:latest)?$" >/dev/null 2>&1
}

# Optional Ollama tags for local-only overrides (chat / embed / rerank-via-embed).
HSM_QWEN3_OLLAMA_CHAT="${HSM_QWEN3_OLLAMA_CHAT:-}"
HSM_QWEN3_OLLAMA_EMBED="${HSM_QWEN3_OLLAMA_EMBED:-qwen3-embedding:0.6b}"

# OpenRouter-style slugs from .env (e.g. google/gemma-4-31b-it:free) are not valid `ollama run` tags.
looks_like_openrouter_slug() {
  case "$1" in
    */*) return 0 ;;
    *:free) return 0 ;;
  esac
  return 1
}

resolve_ollama_chat_model() {
  local candidate="${1:-}"
  # A provider/model pair is one contract.  Env files can legitimately carry
  # an OpenRouter slug for the cloud lane while a local launch selects Ollama;
  # never pass that slug through as an Ollama model (the old behavior produced
  # `ollama_model=openrouter/free`, which made every worker turn finish with no
  # tool evidence).  Prefer the explicit candidate, then the local fallback
  # tags already supplied by the same env contract.
  local fallback
  if [[ -n "$candidate" ]] && ! looks_like_openrouter_slug "$candidate" \
    && ollama_model_exists "$candidate" 2>/dev/null; then
    echo "$candidate"
    return 0
  fi
  for fallback in "${OLLAMA_MODEL:-}" "${HSM_WORKER_LLM_MODEL:-}" "${HSM_QWEN3_OLLAMA_CHAT:-}"; do
    [[ -n "$fallback" ]] || continue
    [[ "$fallback" == "$candidate" ]] && continue
    looks_like_openrouter_slug "$fallback" && continue
    if ollama_model_exists "$fallback" 2>/dev/null; then
      echo "$fallback"
      return 0
    fi
  done
  echo ""
}

apply_qwen3_ollama_stack() {
  if [[ "${HSM_AGENT_CHAT_PROVIDER}" != "ollama" ]]; then
    return 0
  fi
  local chat
  chat="$(resolve_ollama_chat_model "${HSM_AGENT_CHAT_MODEL:-${OLLAMA_MODEL:-}}")"
  export OLLAMA_MODEL="$chat"
  export HSM_AGENT_CHAT_MODEL="$chat"
  export DEFAULT_LLM_MODEL="$chat"
  export HSM_MODEL_ROUTING_JSON="{\"low\":\"$chat\",\"medium\":\"$chat\",\"high\":\"$chat\"}"
  export_qwen3_memory_defaults
}

detect_first_ollama_model() {
  if ollama_model_exists "$HSM_QWEN3_OLLAMA_CHAT" 2>/dev/null; then
    echo "$HSM_QWEN3_OLLAMA_CHAT"
    return 0
  fi
  local preferred
  preferred="$(ollama list 2>/dev/null | awk 'NR>1 && $1 != "" {print $1}' | grep -E '^qwen3\\.5' | head -1 || true)"
  if [[ -n "$preferred" ]]; then
    echo "$preferred"
    return 0
  fi
  ollama list 2>/dev/null | awk 'NR>1 && $1 != "" {print $1; exit}'
}

export_qwen3_memory_defaults() {
  local chat
  chat="$(resolve_ollama_chat_model "${HSM_AGENT_CHAT_MODEL:-${OLLAMA_MODEL:-}}")"
  export OLLAMA_MODEL="$chat"
  export HSM_AGENT_CHAT_MODEL="$chat"
  export DEFAULT_LLM_MODEL="$chat"
  export HSM_EMBED_MODEL="${HSM_EMBED_MODEL:-$HSM_QWEN3_OLLAMA_EMBED}"
  export HSM_EMBED_DIM="${HSM_EMBED_DIM:-768}"
  if [[ "${HSM_OLLAMA_EVAL:-0}" == "1" ]]; then
    export HSM_MEMORY_EMBED_ENABLED="${HSM_MEMORY_EMBED_ENABLED:-0}"
  else
    export HSM_MEMORY_EMBED_ENABLED="${HSM_MEMORY_EMBED_ENABLED:-1}"
  fi
  export HSM_MEMORY_RERANK_BACKEND="${HSM_MEMORY_RERANK_BACKEND:-ollama_embed}"
  export HSM_MEMORY_RERANK_OLLAMA_MODEL="${HSM_MEMORY_RERANK_OLLAMA_MODEL:-$HSM_QWEN3_OLLAMA_EMBED}"
  export HSM_MEMORY_RERANK_BRIDGE="${HSM_MEMORY_RERANK_BRIDGE:-0}"
  export HSM_EXECUTE_WORKER_BACKEND="${HSM_EXECUTE_WORKER_BACKEND:-hsm_native_worker}"
  export HSM_CONSOLE_CODE_AGENT="${HSM_CONSOLE_CODE_AGENT:-hsm_native_worker}"
  export HSM_CLAUDE_HARNESS="${HSM_CLAUDE_HARNESS:-0}"
  export HSM_CLAUDE_HARNESS_URL="${HSM_CLAUDE_HARNESS_URL:-}"
  if [[ "${HSM_EXECUTE_WORKER_BACKEND}" == "rlm_repl" || "${HSM_CONSOLE_CODE_AGENT}" == "rlm_repl" ]]; then
    export HSM_EXECUTOR="${HSM_EXECUTOR:-1}"
  else
    export HSM_EXECUTOR="${HSM_EXECUTOR:-0}"
  fi
  if [[ "${HSM_MEMORY_RERANK_BRIDGE:-0}" == "1" && -z "${HSM_MEMORY_RERANK_URL:-}" ]]; then
    export HSM_MEMORY_RERANK_URL="http://127.0.0.1:8765/rerank"
  fi
}

# Qwen3 local stack (timeouts, embed, typed-controller caps) — must load before child processes start.
# Skip when operator already chose OpenRouter (e.g. HSM_WORKER_ALLOW_FREE + :free models).
if [[ -f "$ROOT/config/qwen3-ollama.env" && "${HSM_AGENT_CHAT_PROVIDER:-openrouter}" == "ollama" ]]; then
  # shellcheck source=/dev/null
  set -a && source "$ROOT/config/qwen3-ollama.env" && set +a
fi

# Remap stale qwen2.5:* (and similar) from .env.local before any subprocess reads model env.
export HSM_AGENT_CHAT_PROVIDER="${HSM_AGENT_CHAT_PROVIDER:-openrouter}"
apply_qwen3_ollama_stack

# Register the repository's installed portable packs even when an env file
# places HSMII_HOME in a separate data directory. This exposes catalog entries;
# importing, trusting, and enabling skills still use their governed routes.
_skill_dirs="${HSM_SKILL_EXTERNAL_DIRS:-}"
_repo_skill_dirs=""
for _relative_skill_root in skills .agents/skills .claude/skills; do
  if [[ -d "$ROOT/$_relative_skill_root" ]]; then
    _repo_skills="$(cd "$ROOT/$_relative_skill_root" && pwd -P)"
    if [[ ",${_skill_dirs},${_repo_skill_dirs}," != *",${_repo_skills},"* ]]; then
      _repo_skill_dirs="${_repo_skill_dirs:+${_repo_skill_dirs},}${_repo_skills}"
    fi
  fi
done
if [[ -n "$_repo_skill_dirs" ]]; then
  export HSM_SKILL_EXTERNAL_DIRS="${_repo_skill_dirs}${_skill_dirs:+,${_skill_dirs}}"
fi
unset _repo_skills _skill_dirs _repo_skill_dirs _relative_skill_root

# Quality workspace eval packs (Next /api/eval-run → meta_harness.py)
if command -v python3 &>/dev/null; then
  # shellcheck disable=SC1091
  . "$ROOT/scripts/meta-harness/ensure_venv.sh"
  meta_harness_python "$ROOT" >/dev/null || true
fi

HSM_CONSOLE_PORT="${HSM_CONSOLE_PORT:-3847}"
HSM_COMPANY_CONSOLE_PORT="${HSM_COMPANY_CONSOLE_PORT:-3050}"
if [[ "${HSM_COMPANY_OS_OUTSIDE_AGENTS:-0}" == "1" ]]; then
  # Export before starting the API: its durable OAuth grants bind this exact resource.
  # shellcheck source=scripts/company-os-outside-agents-config.sh
  source "$ROOT/scripts/company-os-outside-agents-config.sh"
  configure_company_os_outside_agents "$ROOT"
fi
HSM_CONSOLE_STARTUP_RETRIES="${HSM_CONSOLE_STARTUP_RETRIES:-5}"
HSM_CONSOLE_STARTUP_RETRY_DELAY_SECS="${HSM_CONSOLE_STARTUP_RETRY_DELAY_SECS:-2}"
if [[ ! "$HSM_CONSOLE_STARTUP_RETRIES" =~ ^[1-9][0-9]*$ ]]; then
  echo "error: HSM_CONSOLE_STARTUP_RETRIES must be a positive integer." >&2
  exit 2
fi
if [[ ! "$HSM_CONSOLE_STARTUP_RETRY_DELAY_SECS" =~ ^[1-9][0-9]*$ ]]; then
  echo "error: HSM_CONSOLE_STARTUP_RETRY_DELAY_SECS must be a positive integer." >&2
  exit 2
fi
COMPOSE="$ROOT/compose/company-os-postgres.yml"
DOCKER_DB_URL="postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os"
CONSOLE_ORIGIN="http://127.0.0.1:${HSM_CONSOLE_PORT}"
HEALTH_URL="${CONSOLE_ORIGIN}/api/company/health"

# Keep the local API bearer out of process arguments. curl reads its private
# Authorization header from stdin as config material, so process listings and
# launcher diagnostics expose only "--config -".
company_api_curl() {
  if [[ "${HSM_COMPANY_API_ALLOW_NO_AUTH:-0}" == "1" ]] \
    || [[ -z "${HSM_COMPANY_API_BEARER_TOKEN:-}" ]]; then
    command curl "$@"
    return
  fi
  local escaped_bearer="${HSM_COMPANY_API_BEARER_TOKEN//\\/\\\\}"
  escaped_bearer="${escaped_bearer//\"/\\\"}"
  printf 'header = "Authorization: Bearer %s"\n' "$escaped_bearer" \
    | command curl --config - "$@"
}

# Own the whole local supervisor tree, not only the API port. A secondary
# launcher using HSM_COMPANY_OS_SKIP_CONSOLE=1 used to start a second pair of
# Beads sidecars against the existing API. Their distinct instance IDs made
# ordinary polling look like hundreds of worker crashes and let projection
# watchers contend for the same single-writer lock.
COMPANY_OS_LAUNCHER_LOCK_DIR=""
release_company_os_launcher_lock() {
  [[ -n "${COMPANY_OS_LAUNCHER_LOCK_DIR:-}" ]] || return 0
  local owner_file="$COMPANY_OS_LAUNCHER_LOCK_DIR/owner.pid"
  local owner_pid=""
  if [[ -f "$owner_file" && ! -L "$owner_file" ]]; then
    IFS= read -r owner_pid <"$owner_file" || true
  fi
  if [[ "$owner_pid" == "$$" ]]; then
    unlink "$owner_file" 2>/dev/null || true
    rmdir "$COMPANY_OS_LAUNCHER_LOCK_DIR" 2>/dev/null || true
  fi
  COMPANY_OS_LAUNCHER_LOCK_DIR=""
}

acquire_company_os_launcher_lock() {
  if [[ "${HSM_COMPANY_OS_SINGLETON:-1}" == "0" ]]; then
    echo "warning: Company OS launcher singleton disabled explicitly." >&2
    return 0
  fi
  local auth_home="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
  local lock_dir="${HSM_COMPANY_OS_LAUNCHER_LOCK_DIR_OVERRIDE:-$auth_home/company-os-${HSM_CONSOLE_PORT}.launcher.lock}"
  local owner_file="$lock_dir/owner.pid"
  local owner_pid=""
  (umask 077; mkdir -p "$auth_home")
  if [[ -L "$lock_dir" ]]; then
    echo "error: refusing symlink Company OS launcher lock: $lock_dir" >&2
    return 1
  fi
  if mkdir -m 700 "$lock_dir" 2>/dev/null; then
    (umask 077; printf '%s\n' "$$" >"$owner_file")
    COMPANY_OS_LAUNCHER_LOCK_DIR="$lock_dir"
    return 0
  fi
  if [[ -f "$owner_file" && ! -L "$owner_file" ]]; then
    IFS= read -r owner_pid <"$owner_file" || true
  fi
  if [[ -z "$owner_pid" ]]; then
    echo "error: Company OS launcher lock has no verifiable owner: $lock_dir" >&2
    echo "  Inspect the lock before removing it; refusing to race a starting launcher." >&2
    return 1
  fi
  # A crashed launcher's PID can be reused by the new launcher itself. In that
  # case `kill -0 "$owner_pid"` probes this process and falsely reports a live
  # competing owner even though this invocation did not create the lock.
  if [[ "$owner_pid" == "$$" && "$COMPANY_OS_LAUNCHER_LOCK_DIR" == "$lock_dir" ]]; then
    return 0
  fi
  if [[ "$owner_pid" != "$$" && "$owner_pid" =~ ^[1-9][0-9]*$ ]] \
    && kill -0 "$owner_pid" 2>/dev/null; then
    echo "error: Company OS launcher already owns port ${HSM_CONSOLE_PORT} (pid ${owner_pid})." >&2
    echo "  Stop that launcher before starting another supervisor tree." >&2
    return 1
  fi
  if [[ -n "$owner_pid" && ! "$owner_pid" =~ ^[1-9][0-9]*$ ]]; then
    echo "error: malformed Company OS launcher lock owner in $owner_file" >&2
    return 1
  fi
  unlink "$owner_file" 2>/dev/null || true
  if ! rmdir "$lock_dir" 2>/dev/null || ! mkdir -m 700 "$lock_dir" 2>/dev/null; then
    echo "error: could not reclaim stale Company OS launcher lock: $lock_dir" >&2
    return 1
  fi
  (umask 077; printf '%s\n' "$$" >"$owner_file")
  COMPANY_OS_LAUNCHER_LOCK_DIR="$lock_dir"
}

acquire_company_os_launcher_lock
trap release_company_os_launcher_lock EXIT

# The public launcher (scripts/company-os-agentchat.sh) passes a phase file so
# its readiness budget covers service startup only, never the first-run cargo
# build or npm installs that run while this supervisor reports `preparing`.
report_launch_phase() {
  [[ -n "${HSM_COMPANY_OS_LAUNCH_PHASE_FILE:-}" ]] || return 0
  printf '%s\n' "$1" >"$HSM_COMPANY_OS_LAUNCH_PHASE_FILE" 2>/dev/null || true
}
report_launch_phase preparing

# Canonical default: OpenRouter free. Ollama remains an explicit local-only override.
export HSM_AGENT_CHAT_PROVIDER="${HSM_AGENT_CHAT_PROVIDER:-openrouter}"
# Default ON: operator turns prefer execute-worker (multi-turn tools / MCP / workspace search). Pure chit-chat still uses conversational LLM.
export HSM_OPERATOR_CHAT_WORKER_FIRST="${HSM_OPERATOR_CHAT_WORKER_FIRST:-1}"
export HSM_SRT="${HSM_SRT:-0}"
export HSM_TOOL_SANDBOX="${HSM_TOOL_SANDBOX:-docker}"
# Execution backend:
#   native (default): HSM-II native execute-worker loop using the selected chat provider
#   codex: governed vendor_cli:codex lane using the local Codex subscription + executor MCP
#   claude: executor + local Claude CLI path (the claude-harness sidecar is
#           eval tooling that task execution refuses with 410; start it
#           explicitly with HSM_CLAUDE_HARNESS=1)
#   openrouter: compatibility label for explicit cloud/free-model runs
export HSM_EXECUTION_BACKEND="${HSM_EXECUTION_BACKEND:-native}"
export HSM_EXECUTE_WORKER_BACKEND="${HSM_EXECUTE_WORKER_BACKEND:-hsm_native_worker}"
if [[ "${HSM_EXECUTION_BACKEND}" == "codex" ]]; then
  # shellcheck source=scripts/company-os-native-codex-env.sh
  source "$ROOT/scripts/company-os-native-codex-env.sh"
fi
if [[ "${HSM_EXECUTION_BACKEND}" == "claude" ]]; then
  export HSM_OPERATOR_CLAUDE_CODE_MODE=1
  # Nothing on the Company path calls the sidecar (execute answers 410), so the
  # claude backend neither starts nor requires it unless a caller opts in.
  export HSM_CLAUDE_HARNESS="${HSM_CLAUDE_HARNESS:-0}"
  export HSM_CLAUDE_HARNESS_REQUIRED="${HSM_CLAUDE_HARNESS_REQUIRED:-0}"
  if [[ "${HSM_CLAUDE_HARNESS}" != "1" ]]; then
    export HSM_CLAUDE_HARNESS_URL=""
  fi
  export HSM_EXECUTOR=1
  export HSM_CLAUDE_CLI_REQUIRE_LOCAL=1
else
  export HSM_OPERATOR_CLAUDE_CODE_MODE=0
  # Preserve explicit HSM_CLAUDE_HARNESS=1 for optional Ax/Claude sidecars.
  export HSM_CLAUDE_HARNESS="${HSM_CLAUDE_HARNESS:-0}"
  export HSM_CLAUDE_HARNESS_REQUIRED=0
  # Preserve HSM_EXECUTOR=1 when set (RLM REPL + executor for meta-harness on Ollama).
  export HSM_EXECUTOR="${HSM_EXECUTOR:-0}"
  export HSM_CLAUDE_CLI_REQUIRE_LOCAL=0
  if [[ "${HSM_CLAUDE_HARNESS}" != "1" ]]; then
    export HSM_CLAUDE_HARNESS_URL=""
  fi
  if [[ "${HSM_OLLAMA_EVAL:-0}" == "1" ]]; then
    export HSM_HERMES_MAX_TURNS="${HSM_HERMES_MAX_TURNS:-4}"
  else
    export HSM_HERMES_MAX_TURNS="${HSM_HERMES_MAX_TURNS:-8}"
  fi
  if [[ "${HSM_AGENT_CHAT_PROVIDER}" == "ollama" ]]; then
    # Worker + thin harness: Ollama only (see ensure_ollama_chat_backend for model tag).
    export HSM_LLM_PROVIDER_ORDER=ollama
    apply_qwen3_ollama_stack
  elif [[ "${HSM_AGENT_CHAT_PROVIDER}" == "vllm" ]]; then
    # vLLM remains an inference backend behind the canonical OpenAI-compatible
    # transport; it is not a second agent execution loop.
    _vllm_model="${HSM_VLLM_MODEL:-${HSM_AGENT_CHAT_MODEL:-${DEFAULT_LLM_MODEL:-}}}"
    if [[ -z "${_vllm_model}" ]]; then
      echo "error: HSM_AGENT_CHAT_PROVIDER=vllm requires HSM_VLLM_MODEL or HSM_AGENT_CHAT_MODEL." >&2
      exit 1
    fi
    export HSM_VLLM_MODEL="${_vllm_model}"
    export HSM_AGENT_CHAT_MODEL="${_vllm_model}"
    export DEFAULT_LLM_MODEL="${_vllm_model}"
    export HSM_VLLM_BASE_URL="${HSM_VLLM_BASE_URL:-http://127.0.0.1:8000/v1}"
    export HSM_VLLM_API_KEY="${HSM_VLLM_API_KEY:-local-vllm}"
    export HSM_LLM_PROVIDER_ORDER=vllm
    if [[ -z "${HSM_MODEL_ROUTING_JSON:-}" ]]; then
      export HSM_MODEL_ROUTING_JSON="{\"low\":\"${_vllm_model}\",\"medium\":\"${_vllm_model}\",\"high\":\"${_vllm_model}\"}"
    fi
    unset _vllm_model
  else
    # Force OpenRouter execution lane; ignore stale shell exports from prior Claude sessions.
    _free_model="${HSM_OPENROUTER_FREE_MODEL:-openai/gpt-oss-120b:free}"
    export HSM_LLM_PROVIDER_ORDER=openrouter
    export DEFAULT_LLM_MODEL="${DEFAULT_LLM_MODEL:-$_free_model}"
    export HSM_AGENT_CHAT_MODEL="${HSM_AGENT_CHAT_MODEL:-$_free_model}"
    if [[ -z "${HSM_MODEL_ROUTING_JSON:-}" ]]; then
      export HSM_MODEL_ROUTING_JSON="{\"low\":\"$_free_model\",\"medium\":\"$_free_model\",\"high\":\"$_free_model\"}"
    fi
    unset _free_model
  fi
fi

ensure_executor_source_admin_token() {
  if [[ "${HSM_EXECUTOR:-0}" != "1" ]]; then
    return 0
  fi
  if [[ -n "${HSM_EXECUTOR_SOURCE_ADMIN_TOKEN:-}" ]]; then
    return 0
  fi
  if [[ "${HSM_COMPANY_OS_SKIP_CONSOLE:-0}" == "1" ]]; then
    echo "error: an existing hsm_console cannot receive an auto-generated executor source-admin bearer." >&2
    echo "  Set HSM_EXECUTOR_SOURCE_ADMIN_TOKEN in both processes before enabling the RLM executor." >&2
    return 1
  fi
  if command -v openssl &>/dev/null; then
    export HSM_EXECUTOR_SOURCE_ADMIN_TOKEN="$(openssl rand -hex 32)"
  elif command -v python3 &>/dev/null; then
    export HSM_EXECUTOR_SOURCE_ADMIN_TOKEN="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
  else
    echo "error: cannot generate HSM_EXECUTOR_SOURCE_ADMIN_TOKEN (openssl or python3 required)." >&2
    return 1
  fi
}

ensure_executor_source_admin_token

ensure_executor_control_token() {
  if [[ "${HSM_EXECUTOR:-0}" != "1" ]]; then
    return 0
  fi
  if [[ -n "${HSM_EXECUTOR_CONTROL_TOKEN:-}" ]]; then
    return 0
  fi
  if [[ "${HSM_COMPANY_OS_SKIP_CONSOLE:-0}" == "1" ]]; then
    echo "error: an existing hsm_console cannot receive an auto-generated executor control bearer." >&2
    echo "  Set HSM_EXECUTOR_CONTROL_TOKEN in the executor, Console, and harness before enabling the RLM executor." >&2
    return 1
  fi
  if command -v openssl &>/dev/null; then
    export HSM_EXECUTOR_CONTROL_TOKEN="$(openssl rand -hex 32)"
  elif command -v python3 &>/dev/null; then
    export HSM_EXECUTOR_CONTROL_TOKEN="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
  else
    echo "error: cannot generate HSM_EXECUTOR_CONTROL_TOKEN (openssl or python3 required)." >&2
    return 1
  fi
}

ensure_executor_control_token

if [[ -z "${HSM_CLAUDE_CLI_PATH:-}" ]]; then
  _claude_local="$ROOT/external/claude-code-from-npm/package/cli.js"
  if [[ -f "$_claude_local" ]]; then
    export HSM_CLAUDE_CLI_PATH="$_claude_local"
  fi
  unset _claude_local
fi
# Company OS operator turns expect Claude Code-style local shell tools; avoid docker-run wrapper by default.
# Host bash is still kernel-isolated (posix_sandbox.rs): Seatbelt on macOS, firejail/unshare on Linux, or
# refused. Set HSM_UNSAFE_HOST_BASH=1 explicitly to run model-authored commands bare (local development only).
export HSM_DOCKER_BASH="${HSM_DOCKER_BASH:-0}"
export OLLAMA_URL="${OLLAMA_URL:-http://127.0.0.1:11434}"
OLLAMA_BASE="${OLLAMA_URL%/}"
OLLAMA_HEALTH_URL="${OLLAMA_BASE}/api/tags"
OLLAMA_PID=""
OLLAMA_STARTED_BY_SCRIPT=0

usage() {
  sed -n '1,25p' "$0" | tail -n +2
}

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
  usage
  exit 0
fi

ensure_docker_postgres() {
  if ! command -v docker &>/dev/null; then
    echo "error: Docker not found and no reachable Company OS Postgres endpoint is available." >&2
    echo "  Install Docker Desktop, or set HSM_COMPANY_OS_DATABASE_URL to a reachable DB and use HSM_COMPANY_OS_SKIP_DOCKER=1," >&2
    echo "  or run:  bash scripts/company_os_postgres_local.sh  (Homebrew Postgres)" >&2
    exit 1
  fi
  docker compose -f "$COMPOSE" up -d
  echo "Waiting for Postgres (healthcheck)…"
  local i
  for i in $(seq 1 90); do
    if docker compose -f "$COMPOSE" exec -T company-os-postgres pg_isready -U hsm -d hsm_company_os &>/dev/null; then
      return 0
    fi
    sleep 1
  done
  echo "error: Postgres did not become ready in time." >&2
  exit 1
}

try_local_postgres_bootstrap() {
  if ! command -v psql &>/dev/null; then
    return 1
  fi
  if ! "$ROOT/scripts/company_os_postgres_local.sh" >/tmp/hsm-company-os-local-postgres.log 2>&1; then
    return 1
  fi
  local local_db_port
  local_db_port="${PGPORT:-5432}"
  export HSM_COMPANY_OS_DATABASE_URL="postgres://hsm:hsm@127.0.0.1:${local_db_port}/hsm_company_os"
  echo "Using local Postgres bootstrap at $(redact_database_url "${HSM_COMPANY_OS_DATABASE_URL}")"
  return 0
}

ensure_company_os_database_url() {
  # Prefer explicit URL when reachable.
  if [[ -n "${HSM_COMPANY_OS_DATABASE_URL:-}" ]]; then
    _db_url="${HSM_COMPANY_OS_DATABASE_URL}"
    _db_probe="unknown"
    if postgres_endpoint_reachable "$_db_url"; then
      _db_probe="reachable"
    else
      case "$?" in
        1) _db_probe="unreachable" ;;
        *) _db_probe="unknown" ;;
      esac
    fi

    if [[ "$_db_probe" == "reachable" ]]; then
      echo "Using existing HSM_COMPANY_OS_DATABASE_URL (Postgres endpoint reachable)."
      return 0
    fi
    if [[ "$_db_probe" == "unknown" ]]; then
      echo "Using existing HSM_COMPANY_OS_DATABASE_URL (endpoint preflight unavailable)."
      return 0
    fi
    echo "warning: existing HSM_COMPANY_OS_DATABASE_URL appears unreachable: $(redact_database_url "$_db_url")" >&2
  fi

  # Next prefer Docker unless explicitly skipped.
  if [[ "${HSM_COMPANY_OS_SKIP_DOCKER:-0}" != "1" ]]; then
    if command -v docker &>/dev/null; then
      if docker info >/dev/null 2>&1; then
        ensure_docker_postgres
        export HSM_COMPANY_OS_DATABASE_URL="$DOCKER_DB_URL"
        echo "Exported HSM_COMPANY_OS_DATABASE_URL for this session: $(redact_database_url "$DOCKER_DB_URL")"
        return 0
      fi
      echo "warning: Docker CLI found but daemon is unavailable; trying local Postgres bootstrap." >&2
    else
      echo "warning: Docker not found; trying local Postgres bootstrap." >&2
    fi
  fi

  # Last fallback: local (Homebrew) Postgres bootstrap.
  if try_local_postgres_bootstrap; then
    return 0
  fi

  echo "error: no reachable Company OS Postgres endpoint is available." >&2
  echo "  Tried: existing HSM_COMPANY_OS_DATABASE_URL, Docker Postgres, local Postgres bootstrap." >&2
  echo "  Fix by doing one of:" >&2
  echo "    1) Start Docker Desktop and rerun." >&2
  echo "    2) Start local Postgres (brew services start postgresql@16) and rerun." >&2
  echo "    3) Set HSM_COMPANY_OS_DATABASE_URL to a reachable remote Postgres URL." >&2
  exit 1
}

postgres_url_host_port() {
  local url="$1"
  local authority host port
  authority="${url#*://}"
  authority="${authority#*@}"
  authority="${authority%%/*}"
  authority="${authority%%\?*}"
  if [[ -z "$authority" ]]; then
    return 1
  fi

  if [[ "$authority" == \[*\] ]]; then
    host="${authority#\[}"
    host="${host%\]}"
    port="5432"
  elif [[ "$authority" == \[*\]:* ]]; then
    host="${authority#\[}"
    host="${host%%\]*}"
    port="${authority##*:}"
  elif [[ "$authority" == *:* ]]; then
    host="${authority%:*}"
    port="${authority##*:}"
  else
    host="$authority"
    port="5432"
  fi

  [[ -n "$host" && -n "$port" ]] || return 1
  printf '%s %s\n' "$host" "$port"
}

postgres_endpoint_reachable() {
  local url="$1"
  local parsed host port
  parsed="$(postgres_url_host_port "$url" 2>/dev/null || true)"
  [[ -n "$parsed" ]] || return 2
  host="${parsed% *}"
  port="${parsed##* }"
  if command -v nc &>/dev/null; then
    nc -z -w 1 "$host" "$port" >/dev/null 2>&1
    return $?
  fi
  # Without `nc` we cannot probe reliably; do not block startup.
  return 2
}

MEMORY_RERANK_BRIDGE_PID=""

start_memory_rerank_bridge() {
  if [[ "${HSM_MEMORY_RERANK_BRIDGE:-0}" != "1" ]]; then
    return 0
  fi
  if ! command -v python3 &>/dev/null; then
    echo "warn: HSM_MEMORY_RERANK_BRIDGE=1 but python3 missing — skip rerank bridge" >&2
    return 0
  fi
  local bridge_url="${HSM_MEMORY_RERANK_URL:-http://127.0.0.1:8765/rerank}"
  local health="${bridge_url%/rerank}/rerank"
  if curl -sfS -m 1 -X POST "$health" -H 'Content-Type: application/json' -d '{"query":"","candidates":[]}' >/dev/null 2>&1; then
    echo "memory-rerank-bridge already listening at ${bridge_url}"
    return 0
  fi
  echo "Starting memory-rerank-bridge → ${HSM_MEMORY_RERANK_LLAMACPP_URL:-http://127.0.0.1:1234/v1/rerank} …"
  python3 "$ROOT/scripts/memory-rerank-bridge.py" >/tmp/hsm-memory-rerank-bridge.log 2>&1 &
  MEMORY_RERANK_BRIDGE_PID=$!
  local i
  for i in $(seq 1 20); do
    if curl -sfS -m 1 -X POST "$health" -H 'Content-Type: application/json' -d '{"query":"","candidates":[]}' >/dev/null 2>&1; then
      echo "memory-rerank-bridge ready at ${bridge_url}"
      return 0
    fi
    sleep 0.25
  done
  echo "warn: memory-rerank-bridge did not respond — see /tmp/hsm-memory-rerank-bridge.log" >&2
}

ensure_ollama_chat_backend() {
  if [[ "${HSM_AGENT_CHAT_PROVIDER}" != "ollama" ]]; then
    return 0
  fi
  if ! command -v ollama &>/dev/null; then
    echo "error: HSM_AGENT_CHAT_PROVIDER=ollama but the \`ollama\` CLI is not installed." >&2
    exit 1
  fi
  if ! command -v curl &>/dev/null || ! curl -sfS -m 2 "$OLLAMA_HEALTH_URL" >/dev/null; then
    echo "Starting ollama serve on ${OLLAMA_URL}…"
    ollama serve >/tmp/hsm-company-os-ollama.log 2>&1 &
    OLLAMA_PID=$!
    OLLAMA_STARTED_BY_SCRIPT=1
    local i
    for i in $(seq 1 40); do
      if curl -sfS -m 2 "$OLLAMA_HEALTH_URL" >/dev/null; then
        break
      fi
      sleep 0.5
    done
  fi
  if ! curl -sfS -m 2 "$OLLAMA_HEALTH_URL" >/dev/null; then
    echo "error: Ollama did not respond at ${OLLAMA_HEALTH_URL}." >&2
    echo "  See /tmp/hsm-company-os-ollama.log if this script started it." >&2
    exit 1
  fi

  local resolved_model
  resolved_model="$(resolve_ollama_chat_model "${HSM_AGENT_CHAT_MODEL:-${OLLAMA_MODEL:-}}")"
  if [[ -z "$resolved_model" ]]; then
    echo "error: HSM_AGENT_CHAT_PROVIDER=ollama requires OLLAMA_MODEL or HSM_AGENT_CHAT_MODEL set to an installed local chat model." >&2
    echo "  Embed: ollama pull $HSM_QWEN3_OLLAMA_EMBED" >&2
    echo "  Or unset HSM_AGENT_CHAT_PROVIDER to use the canonical OpenRouter free profile." >&2
    exit 1
  fi
  if ! ollama_model_exists "$resolved_model"; then
    echo "error: Ollama model '$resolved_model' is not installed locally." >&2
    echo "  Install chat model:  bash scripts/ollama-pull-chat-model.sh" >&2
    echo "  Set OLLAMA_MODEL to an installed local model, or use the default OpenRouter free profile." >&2
    exit 1
  fi

  export OLLAMA_MODEL="$resolved_model"
  export HSM_AGENT_CHAT_MODEL="$resolved_model"
  export DEFAULT_LLM_MODEL="$resolved_model"
}

# True when Rust `srt_sandbox_enabled()` would be on: HSM_SRT truthy OR HSM_TOOL_SANDBOX=srt.
srt_sandbox_wanted() {
  local srt_raw="${HSM_SRT:-0}"
  local srt_lc
  srt_lc="$(printf '%s' "$srt_raw" | tr '[:upper:]' '[:lower:]')"
  case "$srt_lc" in
    1|true|yes|on) return 0 ;;
  esac
  local tool_lc
  tool_lc="$(printf '%s' "${HSM_TOOL_SANDBOX:-}" | tr '[:upper:]' '[:lower:]')"
  [[ "$tool_lc" == "srt" ]] && return 0
  return 1
}

start_claude_harness() {
  local harness_dir="$ROOT/services/claude-harness"
  if [[ "${HSM_CLAUDE_CLI_REQUIRE_LOCAL:-0}" == "1" ]]; then
    if [[ -z "${HSM_CLAUDE_CLI_PATH:-}" ]] || [[ ! -f "${HSM_CLAUDE_CLI_PATH}" ]]; then
      echo "error: HSM_CLAUDE_CLI_REQUIRE_LOCAL=1 but local Claude CLI path is unavailable." >&2
      echo "  Expected: $ROOT/external/claude-code-from-npm/package/cli.js" >&2
      echo "  Set HSM_CLAUDE_CLI_PATH explicitly if you moved it." >&2
      exit 1
    fi
  fi
  if [[ ! -d "$harness_dir/node_modules" ]]; then
    echo "Installing claude-harness npm dependencies…"
    (cd "$harness_dir" && npm ci --silent)
  fi
  local harness_port="${HSM_CLAUDE_HARNESS_PORT:-3848}"
  echo "Starting claude-harness on http://127.0.0.1:${harness_port}…"
  # Run from inside the harness dir so tsx resolves from its own node_modules.
  (cd "$harness_dir" && HSM_CLAUDE_HARNESS_PORT="$harness_port" \
    node_modules/.bin/tsx src/index.ts) \
    >/tmp/hsm-claude-harness.log 2>&1 &
  HARNESS_PID=$!
  # Wait for harness health
  local i
  for i in $(seq 1 20); do
    if command -v curl &>/dev/null && curl -sfS -m 1 "http://127.0.0.1:${harness_port}/health" &>/dev/null; then
      export HSM_CLAUDE_HARNESS_URL="http://127.0.0.1:${harness_port}"
      echo "claude-harness ready at ${HSM_CLAUDE_HARNESS_URL}"
      return 0
    fi
    sleep 0.5
  done
  echo "warning: claude-harness did not respond on port ${harness_port}." >&2
  export HSM_CLAUDE_HARNESS_URL=""
  if [[ "${HSM_CLAUDE_HARNESS_REQUIRED:-0}" == "1" ]]; then
    echo "error: HSM_CLAUDE_HARNESS_REQUIRED=1 and claude-harness is not healthy." >&2
    echo "  Check: /tmp/hsm-claude-harness.log" >&2
    tail -n 80 /tmp/hsm-claude-harness.log >&2 || true
    exit 1
  fi
  return 0  # non-fatal
}

start_agent_chat_harness() {
  local harness_dir="$ROOT/services/agent-chat-harness"
  if [[ ! -d "$harness_dir/node_modules" ]]; then
    echo "Installing agent-chat-harness npm dependencies…"
    (cd "$harness_dir" && npm ci --silent)
  fi
  local harness_port="${HSM_AGENT_CHAT_HARNESS_PORT:-3850}"
  echo "Starting agent-chat-harness on http://127.0.0.1:${harness_port}…"
  (cd "$harness_dir" && HSM_AGENT_CHAT_HARNESS_PORT="$harness_port" \
    HSM_COMPANY_CONSOLE_URL="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:${HSM_COMPANY_CONSOLE_PORT}}" \
    node_modules/.bin/tsx src/index.ts) \
    >/tmp/hsm-agent-chat-harness.log 2>&1 &
  AGENT_CHAT_HARNESS_PID=$!
  local i
  for i in $(seq 1 20); do
    if command -v curl &>/dev/null && curl -sfS -m 1 "http://127.0.0.1:${harness_port}/health" &>/dev/null; then
      export HSM_AGENT_CHAT_HARNESS_URL="http://127.0.0.1:${harness_port}"
      echo "agent-chat-harness ready at ${HSM_AGENT_CHAT_HARNESS_URL}"
      return 0
    fi
    sleep 0.5
  done
  echo "warning: agent-chat-harness did not respond on port ${harness_port}." >&2
  export HSM_AGENT_CHAT_HARNESS_URL=""
  if [[ "${HSM_AGENT_CHAT_HARNESS_REQUIRED:-0}" == "1" ]]; then
    echo "error: HSM_AGENT_CHAT_HARNESS_REQUIRED=1 and agent-chat-harness is not healthy." >&2
    echo "  Check: /tmp/hsm-agent-chat-harness.log" >&2
    tail -n 80 /tmp/hsm-agent-chat-harness.log >&2 || true
    exit 1
  fi
  return 0
}

start_executor() {
  local executor_dir="$ROOT/services/executor"
  if [[ ! -d "$executor_dir/node_modules" ]]; then
    echo "Installing executor npm dependencies…"
    (cd "$executor_dir" && npm ci --silent)
  fi
  local executor_port="${HSM_EXECUTOR_PORT:-3849}"
  local executor_cwd="${HSM_EXECUTOR_CWD:-$ROOT}"
  local harness_port="${HSM_CLAUDE_HARNESS_PORT:-3848}"
  echo "Starting executor on http://127.0.0.1:${executor_port}…"
  (cd "$executor_dir" && \
    HSM_EXECUTOR_PORT="$executor_port" \
    HSM_EXECUTOR_CWD="$executor_cwd" \
    HSM_ELICITATION_CALLBACK_URL="http://127.0.0.1:${harness_port}/elicit/notify" \
    node_modules/.bin/tsx src/index.ts) \
    >/tmp/hsm-executor.log 2>&1 &
  EXECUTOR_PID=$!
  # Wait for executor health
  local i
  for i in $(seq 1 20); do
    if command -v curl &>/dev/null && curl -sfS -m 1 "http://127.0.0.1:${executor_port}/health" &>/dev/null; then
      export HSM_EXECUTOR_URL="http://127.0.0.1:${executor_port}"
      echo "executor ready at ${HSM_EXECUTOR_URL}"
      return 0
    fi
    sleep 0.5
  done
  echo "warning: executor did not respond on port ${executor_port} — executor mode unavailable." >&2
  export HSM_EXECUTOR_URL=""
  EXECUTOR_PID=""
  return 0  # non-fatal
}

ensure_srt_runtime() {
  if ! srt_sandbox_wanted; then
    return 0
  fi
  local srt_bin="${HSM_SRT_BIN:-srt}"
  if ! command -v "$srt_bin" &>/dev/null; then
    echo "error: host tool sandbox is on (HSM_SRT / HSM_TOOL_SANDBOX) but '$srt_bin' is not on PATH." >&2
    echo "  Install with: npm install -g @anthropic-ai/sandbox-runtime" >&2
    echo "  Or disable: HSM_SRT=0 and HSM_TOOL_SANDBOX=docker (or any value other than srt)." >&2
    exit 1
  fi
  # Use absolute path so worker subprocesses can always spawn `srt` even with trimmed PATH.
  export HSM_SRT_BIN="$(command -v "$srt_bin")"
  if ! command -v rg &>/dev/null; then
    echo "warning: ripgrep (\`rg\`) not on PATH — upstream \`srt\` may fail its dependency check." >&2
    echo "  Install: brew install ripgrep   (or add rg to PATH)" >&2
  fi
}

ensure_selected_provider() {
  case "${HSM_AGENT_CHAT_PROVIDER}" in
    openrouter)
      if [[ -n "${OPENROUTER_API_KEY:-}" || -n "${HSM_OPENROUTER_API_KEY:-}" ]]; then
        return 0
      fi
      if [[ "${HSM_EXECUTION_BACKEND:-native}" == "codex" ]]; then
        echo "warning: OpenRouter conversational fallback is unavailable; governed worker execution will use the selected local Codex subscription." >&2
        return 0
      fi
      # Opening the workspace needs no model key; only agent turns do. An
      # explicit HSM_COMPANY_OS_ALLOW_DEGRADED=0 (the container credential
      # boundary) keeps the strict refusal.
      if [[ "${HSM_COMPANY_OS_ALLOW_DEGRADED:-1}" == "1" ]]; then
        echo "warning: degraded UI/API-only startup; OpenRouter worker is unavailable because OPENROUTER_API_KEY is not set." >&2
        return 0
      fi
      echo "error: the default OpenRouter worker requires OPENROUTER_API_KEY (HSM_COMPANY_OS_ALLOW_DEGRADED=0)." >&2
      echo "  Export OPENROUTER_API_KEY, select an explicit local provider, or unset HSM_COMPANY_OS_ALLOW_DEGRADED for UI/API-only startup." >&2
      exit 1
      ;;
    vllm)
      if [[ "${HSM_VLLM_ROLE:-standalone}" == "prefill" ]]; then
        echo "error: a vLLM prefill-only worker is not a Company OS generation endpoint." >&2
        echo "  Point HSM_VLLM_BASE_URL at the disaggregated router/decode-facing endpoint." >&2
        exit 1
      fi
      local base="${HSM_VLLM_BASE_URL:-http://127.0.0.1:8000/v1}"
      base="${base%/}"
      local root="${base%/v1}"
      if curl -fsS -m 2 "${root}/health" >/dev/null 2>&1 \
        || curl -fsS -m 2 -H "Authorization: Bearer ${HSM_VLLM_API_KEY:-local-vllm}" "${base}/models" >/dev/null 2>&1; then
        return 0
      fi
      if [[ "${HSM_COMPANY_OS_ALLOW_DEGRADED:-0}" == "1" ]]; then
        echo "warning: degraded UI/API-only startup; vLLM is unavailable at ${base}." >&2
        return 0
      fi
      echo "error: HSM_AGENT_CHAT_PROVIDER=vllm but no endpoint answered at ${base}." >&2
      echo "  Start it with bash scripts/vllm-up.sh, or set HSM_COMPANY_OS_ALLOW_DEGRADED=1." >&2
      exit 1
      ;;
    *) return 0 ;;
  esac
}

ensure_selected_provider
ensure_company_os_database_url

# True if something is already accepting connections on the console port (avoids bind(48) + false-positive health).
console_api_reachable() {
  if command -v curl &>/dev/null && company_api_curl -sfS -m 1 "$HEALTH_URL" &>/dev/null; then
    return 0
  fi
  if command -v nc &>/dev/null && nc -z 127.0.0.1 "$HSM_CONSOLE_PORT" 2>/dev/null; then
    return 0
  fi
  return 1
}

export HSM_CONSOLE_URL="${HSM_CONSOLE_URL:-$CONSOLE_ORIGIN}"
# Empty = same-origin Next proxy (recommended). Set to $CONSOLE_ORIGIN only for direct Rust + CORS.
export NEXT_PUBLIC_API_BASE="${NEXT_PUBLIC_API_BASE:-}"
export NEXT_PUBLIC_HSM_COMPANY_CONSOLE_PORT="${HSM_COMPANY_CONSOLE_PORT}"
export NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN="http://localhost:${HSM_COMPANY_CONSOLE_PORT}"
# WebAuthn RP ids must be effective domains: an IP literal like 127.0.0.1 is not
# a registrable domain suffix, so `WebauthnBuilder::new` rejects it outright and
# every human-approval ceremony fails to initialise. `localhost` is the loopback
# case the spec does allow over plain http, and the RP id must be a suffix of the
# ceremony origin's host -- so both default to localhost together.
export HSM_WEBAUTHN_RP_ID="${HSM_WEBAUTHN_RP_ID:-localhost}"
export HSM_WEBAUTHN_ORIGIN="${HSM_WEBAUTHN_ORIGIN:-http://localhost:${HSM_COMPANY_CONSOLE_PORT}}"
ensure_srt_runtime
apply_qwen3_ollama_stack
ensure_ollama_chat_backend
if [[ "${HSM_AGENT_CHAT_PROVIDER}" == "ollama" && "${HSM_OLLAMA_SKIP_PREWARM:-0}" != "1" ]]; then
  bash "$ROOT/scripts/ollama-prewarm.sh" || echo "warn: Ollama prewarm failed — first worker turn may be slow (see scripts/ollama-prewarm.sh)" >&2
fi
start_memory_rerank_bridge

# Start claude-harness when HSM_CLAUDE_HARNESS=1
if [[ "${HSM_EXTRACTED_HARNESSES:-0}" == "1" ]]; then
  export HSM_CLAUDE_HARNESS=1
  export HSM_AGENT_CHAT_HARNESS=1
fi
if [[ "${HSM_CLAUDE_HARNESS:-0}" == "1" ]]; then
  start_claude_harness
  # Start executor alongside the harness when HSM_EXECUTOR=1
  if [[ "${HSM_EXECUTOR:-0}" == "1" ]]; then
    start_executor
  fi
fi
# RLM REPL executor without Claude harness (Ollama / OpenRouter meta-harness ideal path).
if [[ "${HSM_EXECUTOR:-0}" == "1" && "${HSM_CLAUDE_HARNESS:-0}" != "1" ]]; then
  start_executor
fi
if [[ "${HSM_AGENT_CHAT_HARNESS:-0}" == "1" ]]; then
  start_agent_chat_harness
else
  # A URL inherited from an env file must not advertise a harness that never started.
  export HSM_AGENT_CHAT_HARNESS_URL=""
fi

# A selected native Codex path is a startup contract, not a best-effort
# sidecar. Validate the exact command tuple, private subscription auth, and
# live executor before admitting the Company OS API that can dispatch work.
if [[ "${HSM_EXECUTION_BACKEND}" == "codex" ]]; then
  node "$ROOT/scripts/company-os-native-doctor.mjs" --execution-path codex
fi

if [[ "${HSM_COMPANY_OS_SKIP_CONSOLE:-0}" == "1" ]]; then
  if ! console_api_reachable; then
    echo "error: HSM_COMPANY_OS_SKIP_CONSOLE=1 but nothing responds at ${HEALTH_URL} (port ${HSM_CONSOLE_PORT})." >&2
    echo "  Start hsm_console first, or fix HSM_CONSOLE_PORT / HSM_CONSOLE_URL." >&2
    exit 1
  fi
  echo "HSM_COMPANY_OS_SKIP_CONSOLE=1 — skipping hsm_console start (using existing API on port ${HSM_CONSOLE_PORT})."
elif console_api_reachable; then
  echo "error: Company OS API already reachable at ${HEALTH_URL} — port ${HSM_CONSOLE_PORT} is in use." >&2
  echo "  Stop the existing process, e.g.:  lsof -nP -iTCP:${HSM_CONSOLE_PORT} -sTCP:LISTEN" >&2
  echo "  Or run Next only against that API:  HSM_COMPANY_OS_SKIP_CONSOLE=1 bash scripts/company-os-up.sh" >&2
  echo "  Or pick another port:  HSM_CONSOLE_PORT=3848 bash scripts/company-os-up.sh" >&2
  exit 1
fi

CC="$ROOT/web/company-console"
if [[ ! -d "$CC" ]]; then
  echo "error: missing $CC" >&2
  exit 1
fi

if [[ ! -d "$CC/node_modules" ]]; then
  echo "Installing company-console npm dependencies…"
    (cd "$CC" && npm ci)
fi

HSM_PID=""
OUTSIDE_AGENT_PID=""
HSM_STARTED_AT=0
HARNESS_PID=""
AGENT_CHAT_HARNESS_PID=""
EXECUTOR_PID=""
BEADS_SYNC_PID=""
BEADS_SYNC_STARTED_AT=0
BEADS_SYNC_ENABLED=0
# `ENABLED` means "running right now"; `DESIRED` means "configuration says this
# sidecar must run". Supervision keys off `DESIRED` so a start attempt that
# fails cannot retire a sidecar the operator asked for.
BEADS_SYNC_DESIRED=0
BEADS_OUTBOX_PID=""
BEADS_OUTBOX_STARTED_AT=0
BEADS_OUTBOX_ENABLED=0
BEADS_OUTBOX_DESIRED=0
WORLD_REPAIR_PID=""
WORLD_REPAIR_STARTED_AT=0
WORLD_REPAIR_ENABLED=0
WORLD_REPAIR_DESIRED=0
HSM_CONSOLE_FALLBACK_MODE="none"
HSM_CONSOLE_START_MODE="default"
HSM_CONSOLE_BUILD_COMPLETE=0
HSM_CONSOLE_BINARY=""
stop_console() {
  if [[ -n "${OUTSIDE_AGENT_PID:-}" ]] && kill -0 "$OUTSIDE_AGENT_PID" 2>/dev/null; then
    kill "$OUTSIDE_AGENT_PID" 2>/dev/null || true
    wait "$OUTSIDE_AGENT_PID" 2>/dev/null || true
  fi
  if [[ -n "${HSM_PID:-}" ]] && kill -0 "$HSM_PID" 2>/dev/null; then
    kill "$HSM_PID" 2>/dev/null || true
    wait "$HSM_PID" 2>/dev/null || true
  fi
  local console_pid_file="${HSM_CONSOLE_PID_FILE:-${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}/hsm-console.pid}"
  if [[ -f "$console_pid_file" ]] && [[ "$(tr -d '[:space:]' < "$console_pid_file")" == "${HSM_PID:-}" ]]; then
    rm -f "$console_pid_file"
  fi
  if [[ -n "${HARNESS_PID:-}" ]] && kill -0 "$HARNESS_PID" 2>/dev/null; then
    kill "$HARNESS_PID" 2>/dev/null || true
    wait "$HARNESS_PID" 2>/dev/null || true
  fi
  if [[ -n "${AGENT_CHAT_HARNESS_PID:-}" ]] && kill -0 "$AGENT_CHAT_HARNESS_PID" 2>/dev/null; then
    kill "$AGENT_CHAT_HARNESS_PID" 2>/dev/null || true
    wait "$AGENT_CHAT_HARNESS_PID" 2>/dev/null || true
  fi
  if [[ -n "${EXECUTOR_PID:-}" ]] && kill -0 "$EXECUTOR_PID" 2>/dev/null; then
    kill "$EXECUTOR_PID" 2>/dev/null || true
    wait "$EXECUTOR_PID" 2>/dev/null || true
  fi
  if [[ -n "${BEADS_SYNC_PID:-}" ]] && kill -0 "$BEADS_SYNC_PID" 2>/dev/null; then
    kill "$BEADS_SYNC_PID" 2>/dev/null || true
    wait "$BEADS_SYNC_PID" 2>/dev/null || true
  fi
  local projection_pid_file="${HSM_BEADS_PROJECTION_PID_FILE:-${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}/beads-projection-sync.pid}"
  if [[ -f "$projection_pid_file" ]] && [[ "$(tr -d '[:space:]' < "$projection_pid_file")" == "${BEADS_SYNC_PID:-}" ]]; then
    rm -f "$projection_pid_file"
  fi
  if [[ -n "${BEADS_OUTBOX_PID:-}" ]] && kill -0 "$BEADS_OUTBOX_PID" 2>/dev/null; then
    kill "$BEADS_OUTBOX_PID" 2>/dev/null || true
    wait "$BEADS_OUTBOX_PID" 2>/dev/null || true
  fi
  local outbox_pid_file="${HSM_BEADS_OUTBOX_PID_FILE:-${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}/beads-outbox-worker.pid}"
  if [[ -f "$outbox_pid_file" ]] && [[ "$(tr -d '[:space:]' < "$outbox_pid_file")" == "${BEADS_OUTBOX_PID:-}" ]]; then
    rm -f "$outbox_pid_file"
  fi
  if [[ -n "${WORLD_REPAIR_PID:-}" ]] && kill -0 "$WORLD_REPAIR_PID" 2>/dev/null; then
    kill "$WORLD_REPAIR_PID" 2>/dev/null || true
    wait "$WORLD_REPAIR_PID" 2>/dev/null || true
  fi
  local repair_pid_file="${HSM_WORLD_REPAIR_PID_FILE:-${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}/world-repair-worker.pid}"
  if [[ -f "$repair_pid_file" ]] && [[ "$(tr -d '[:space:]' < "$repair_pid_file")" == "${WORLD_REPAIR_PID:-}" ]]; then
    rm -f "$repair_pid_file"
  fi
  if [[ "${OLLAMA_STARTED_BY_SCRIPT:-0}" == "1" ]] && [[ -n "${OLLAMA_PID:-}" ]] && kill -0 "$OLLAMA_PID" 2>/dev/null; then
    kill "$OLLAMA_PID" 2>/dev/null || true
    wait "$OLLAMA_PID" 2>/dev/null || true
  fi
  if [[ -n "${MEMORY_RERANK_BRIDGE_PID:-}" ]] && kill -0 "$MEMORY_RERANK_BRIDGE_PID" 2>/dev/null; then
    kill "$MEMORY_RERANK_BRIDGE_PID" 2>/dev/null || true
    wait "$MEMORY_RERANK_BRIDGE_PID" 2>/dev/null || true
  fi
  release_company_os_launcher_lock
}

trap stop_console EXIT

prepare_hsm_console_binary() {
  if [[ "${HSM_CONSOLE_BUILD_COMPLETE:-0}" == "1" ]]; then
    if [[ -n "${HSM_CONSOLE_BINARY:-}" && -x "$HSM_CONSOLE_BINARY" ]]; then
      return 0
    fi
    if [[ "${HSM_COMPANY_OS_SKIP_BUILD:-0}" == "1" ]]; then
      echo "error: the verified hsm_console binary is no longer executable: ${HSM_CONSOLE_BINARY:-<unset>}" >&2
      return 1
    fi
    echo "warning: the verified hsm_console binary disappeared; rebuilding it." >&2
    HSM_CONSOLE_BUILD_COMPLETE=0
    HSM_CONSOLE_BINARY=""
  fi

  local cargo_target_dir="${CARGO_TARGET_DIR:-$ROOT/target}"
  if [[ "$cargo_target_dir" != /* ]]; then
    cargo_target_dir="$ROOT/$cargo_target_dir"
  fi
  local build_mode="debug"
  local selected_binary="$cargo_target_dir/debug/hsm_console"
  if [[ "${HSM_COMPANY_OS_RELEASE:-0}" == "1" ]]; then
    build_mode="release"
    selected_binary="$cargo_target_dir/release/hsm_console"
  fi

  local -a extra_features=()
  if [[ "${HSM_OBJECT_STORE:-}" == [sS]3 ]]; then
    # The blob API is compiled behind this Cargo feature. Build it whenever
    # the configured store needs it, including the no-default-features lane.
    extra_features=(--features s3-object-storage)
  fi
  if [[ "${HSM_OTEL_LEDGER_PROJECTION:-0}" == "1" ]]; then
    # The ledger span projector is compiled behind this feature. Without it the
    # flag only logs a warning and no spans reach OpenSearch.
    extra_features+=(--features otlp-telemetry)
  fi

  case "${HSM_COMPANY_OS_SKIP_BUILD:-0}" in
    0)
      # HSM_CARGO_NO_DEFAULT_FEATURES=1 drops the legacy/optional features but
      # keeps `full`, the product composition. A core-only console is a
      # deliberate `--no-default-features` build (docs/company-os/PLUGIN_RING.md),
      # never what an operator gets from the launcher.
      if [[ "$build_mode" == "release" ]]; then
        if [[ "${HSM_CARGO_NO_DEFAULT_FEATURES:-0}" == "1" ]]; then
          cargo build --release --bin hsm_console --no-default-features --features full "${extra_features[@]}" || return 1
        else
          cargo build --release --bin hsm_console "${extra_features[@]}" || return 1
        fi
      elif [[ "${HSM_CARGO_NO_DEFAULT_FEATURES:-0}" == "1" ]]; then
        cargo build --bin hsm_console --no-default-features --features full "${extra_features[@]}" || return 1
      else
        cargo build --bin hsm_console "${extra_features[@]}" || return 1
      fi
      ;;
    1)
      ;;
    *)
      echo "error: HSM_COMPANY_OS_SKIP_BUILD must be 0 or 1." >&2
      return 1
      ;;
  esac

  if [[ ! -x "$selected_binary" ]]; then
    if [[ "${HSM_COMPANY_OS_SKIP_BUILD:-0}" == "1" ]]; then
      echo "error: HSM_COMPANY_OS_SKIP_BUILD=1 requires an existing executable: $selected_binary" >&2
    else
      echo "error: Cargo completed without producing an executable hsm_console binary: $selected_binary" >&2
    fi
    return 1
  fi
  HSM_CONSOLE_BINARY="$selected_binary"
  HSM_CONSOLE_BUILD_COMPLETE=1
}

start_hsm_console() {
  local sandbox_mode="$1" # "default" | "fallback_nosrt"
  prepare_hsm_console_binary || return 1
  local -a console_args=(--port "$HSM_CONSOLE_PORT")
  if [[ "${HSM_COMPANY_OS_STATE_HOME+x}" == "x" ]]; then
    console_args+=(--config "$HSM_COMPANY_OS_STATE_HOME")
  fi
  local build_mode="debug"
  if [[ "${HSM_COMPANY_OS_RELEASE:-0}" == "1" ]]; then
    build_mode="release"
  fi
  if [[ "$sandbox_mode" == "fallback_nosrt" ]]; then
    echo "Starting hsm_console (${build_mode}) on ${CONSOLE_ORIGIN} with fallback sandbox mode (HSM_SRT=0)…"
    env HSM_SRT=0 HSM_TOOL_SANDBOX=docker "$HSM_CONSOLE_BINARY" "${console_args[@]}" &
  else
    echo "Starting hsm_console (${build_mode}) on ${CONSOLE_ORIGIN}…"
    "$HSM_CONSOLE_BINARY" "${console_args[@]}" &
  fi
  HSM_PID=$!
  HSM_STARTED_AT="$(date +%s)"
  local console_pid_file="${HSM_CONSOLE_PID_FILE:-${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}/hsm-console.pid}"
  # PID files help external discovery; this supervisor owns the child through
  # HSM_PID even when the disk cannot persist that auxiliary record.
  if ! (umask 077; mkdir -p "$(dirname "$console_pid_file")" && printf '%s\n' "$HSM_PID" > "$console_pid_file"); then
    echo "warning: could not write console PID file $console_pid_file; supervising PID $HSM_PID in memory." >&2 || true
  fi
}

report_hsm_console_startup_exit() {
  local console_exit_status=0
  if wait "$HSM_PID" 2>/dev/null; then
    console_exit_status=0
  else
    console_exit_status=$?
  fi
  echo "error: hsm_console exited during startup with status ${console_exit_status} (port ${HSM_CONSOLE_PORT} likely already in use, migration failed, or sandbox/network policy blocked startup)." >&2
  echo "  See the hsm_console output above and:  lsof -nP -iTCP:${HSM_CONSOLE_PORT} -sTCP:LISTEN" >&2
}

wait_console_health() {
  sleep 0.6
  if [[ -n "$HSM_PID" ]] && ! kill -0 "$HSM_PID" 2>/dev/null; then
    report_hsm_console_startup_exit
    return 1
  fi
  echo "Waiting for hsm_console health…"
  for _ in $(seq 1 120); do
    if [[ -n "$HSM_PID" ]] && ! kill -0 "$HSM_PID" 2>/dev/null; then
      report_hsm_console_startup_exit
      return 1
    fi
    if command -v curl &>/dev/null; then
      if company_api_curl -sfS -m 2 "$HEALTH_URL" &>/dev/null; then
        break
      fi
    elif command -v nc &>/dev/null; then
      if nc -z 127.0.0.1 "$HSM_CONSOLE_PORT" 2>/dev/null; then
        break
      fi
    else
      sleep 2
      break
    fi
    sleep 0.5
  done

  if [[ -n "$HSM_PID" ]] && ! kill -0 "$HSM_PID" 2>/dev/null; then
    report_hsm_console_startup_exit
    return 1
  fi
  if command -v curl &>/dev/null && ! company_api_curl -sfS -m 2 "$HEALTH_URL" &>/dev/null; then
    return 1
  fi
  return 0
}

stop_failed_hsm_console_start() {
  local console_pid_file="${HSM_CONSOLE_PID_FILE:-${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}/hsm-console.pid}"
  if [[ -n "${HSM_PID:-}" ]] && kill -0 "$HSM_PID" 2>/dev/null; then
    kill "$HSM_PID" 2>/dev/null || true
    wait "$HSM_PID" 2>/dev/null || true
  fi
  if [[ -f "$console_pid_file" ]] && [[ "$(tr -d '[:space:]' < "$console_pid_file")" == "${HSM_PID:-}" ]]; then
    rm -f "$console_pid_file"
  fi
  HSM_PID=""
  HSM_STARTED_AT=0
}

start_hsm_console_until_ready() {
  local attempt delay mode
  delay="$HSM_CONSOLE_STARTUP_RETRY_DELAY_SECS"
  mode="default"
  for ((attempt = 1; attempt <= HSM_CONSOLE_STARTUP_RETRIES; attempt++)); do
    if start_hsm_console "$mode" && wait_console_health; then
      HSM_CONSOLE_START_MODE="$mode"
      if [[ "$mode" == "fallback_nosrt" ]]; then
        HSM_CONSOLE_FALLBACK_MODE="fallback-nested-sandbox"
      fi
      return 0
    fi

    stop_failed_hsm_console_start
    if [[ "$mode" == "default" ]] \
      && srt_sandbox_wanted \
      && [[ "${HSM_COMPANY_OS_DISABLE_SANDBOX_RETRY:-0}" != "1" ]]; then
      mode="fallback_nosrt"
      echo "warning: hsm_console failed under sandboxed settings; retrying with fallback-nested-sandbox mode (HSM_SRT=0)." >&2
    elif (( attempt < HSM_CONSOLE_STARTUP_RETRIES )); then
      echo "warning: hsm_console was not ready; retrying startup in ${delay}s (attempt $((attempt + 1))/${HSM_CONSOLE_STARTUP_RETRIES})." >&2
    fi

    if (( attempt < HSM_CONSOLE_STARTUP_RETRIES )); then
      sleep "$delay"
      delay=$((delay * 2))
      (( delay > 30 )) && delay=30
    fi
  done
  return 1
}

start_beads_projection_sync() {
  BEADS_SYNC_PID=""
  BEADS_SYNC_ENABLED=0
  if [[ "${HSM_BEADS_PROJECTION_SYNC:-1}" == "0" ]]; then
    BEADS_SYNC_DESIRED=0
    return 0
  fi
  local binding_file="${HSM_BR_BV_BINDING_FILE:-$ROOT/.env.br-bv.local}"
  if [[ ! -f "$binding_file" ]]; then
    BEADS_SYNC_DESIRED=0
    echo "   • Beads projection: off (no $binding_file control-plane binding)"
    return 0
  fi
  # Past this point configuration wants the reconciler, so ownership is
  # recorded before anything that can fail transiently.
  BEADS_SYNC_DESIRED=1
  local interval_ms="${HSM_BEADS_PROJECTION_SYNC_INTERVAL_MS:-120000}"
  if [[ ! "$interval_ms" =~ ^[1-9][0-9]*$ ]]; then
    echo "error: HSM_BEADS_PROJECTION_SYNC_INTERVAL_MS must be a positive integer." >&2
    return 1
  fi
  local sync_home="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
  local sync_log="$sync_home/beads-projection-sync.log"
  (umask 077; mkdir -p "$sync_home")
  node "$ROOT/scripts/sync-br-bv-company-os.mjs" \
    --watch --interval-ms "$interval_ms" >>"$sync_log" 2>&1 &
  BEADS_SYNC_PID=$!
  BEADS_SYNC_STARTED_AT="$(date +%s)"
  BEADS_SYNC_ENABLED=1
  local sync_pid_file="${HSM_BEADS_PROJECTION_PID_FILE:-$sync_home/beads-projection-sync.pid}"
  if ! (umask 077; printf '%s\n' "$BEADS_SYNC_PID" > "$sync_pid_file"); then
    echo "warning: could not write Beads projection PID file $sync_pid_file; supervising PID $BEADS_SYNC_PID in memory." >&2 || true
  fi
  echo "   • Beads projection: periodic reconciler started (log: $sync_log)" || true
}

start_beads_outbox_worker() {
  BEADS_OUTBOX_PID=""
  BEADS_OUTBOX_ENABLED=0
  if [[ "${HSM_BEADS_OUTBOX_WORKER:-1}" == "0" ]]; then
    BEADS_OUTBOX_DESIRED=0
    return 0
  fi
  local binding_file="${HSM_BR_BV_BINDING_FILE:-$ROOT/.env.br-bv.local}"
  if [[ ! -f "$binding_file" ]]; then
    BEADS_OUTBOX_DESIRED=0
    echo "   • Beads outbox: off (no $binding_file company/executor binding)"
    return 0
  fi
  # Configuration wants the executor. Record that before the config probe: the
  # probe reads a binding that can be momentarily unreadable during a restart,
  # and a failed probe must leave the sidecar supervised, not retired.
  BEADS_OUTBOX_DESIRED=1
  local outbox_config
  if ! outbox_config="$(node "$ROOT/scripts/company-os-beads-outbox-worker.mjs" --config-check)"; then
    echo "warning: Beads outbox worker is not configured; automatic Company OS → Beads settlement is off." >&2
    return 0
  fi
  local worker_home="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
  local worker_log="$worker_home/beads-outbox-worker.log"
  (umask 077; mkdir -p "$worker_home")
  node "$ROOT/scripts/company-os-beads-outbox-worker.mjs" --watch >>"$worker_log" 2>&1 &
  BEADS_OUTBOX_PID=$!
  BEADS_OUTBOX_STARTED_AT="$(date +%s)"
  BEADS_OUTBOX_ENABLED=1
  local worker_pid_file="${HSM_BEADS_OUTBOX_PID_FILE:-$worker_home/beads-outbox-worker.pid}"
  if ! (umask 077; printf '%s\n' "$BEADS_OUTBOX_PID" > "$worker_pid_file"); then
    echo "warning: could not write Beads outbox PID file $worker_pid_file; supervising PID $BEADS_OUTBOX_PID in memory." >&2 || true
  fi
  echo "   • Beads outbox: unattended governed executor started (log: $worker_log)" || true
  # The worker enrolls its own identity (hsm-r1bi). Until an owner approves it
  # once, say where, instead of leaving the request only in the worker log.
  case "$outbox_config" in
    *'"identity":"enrolled"'*|*'"identity":"break_glass_principal_token"'*) ;;
    *) echo "   • Beads outbox: approve the worker once in ${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:${HSM_COMPANY_CONSOLE_PORT:-3050}}/workspace/governance (its code is in $worker_log)" || true ;;
  esac
}

start_world_repair_worker() {
  WORLD_REPAIR_PID=""
  WORLD_REPAIR_ENABLED=0
  if [[ "${HSM_WORLD_REPAIR_WORKER:-0}" == "0" ]]; then
    WORLD_REPAIR_DESIRED=0
    return 0
  fi
  local binding_file="${HSM_BR_BV_BINDING_FILE:-$ROOT/.env.br-bv.local}"
  if [[ ! -f "$binding_file" ]]; then
    WORLD_REPAIR_DESIRED=0
    echo "   • World repair: off (no $binding_file company/executor binding)"
    return 0
  fi
  # Configuration wants the executor. Record that before the config probe: the
  # probe reads a binding that can be momentarily unreadable during a restart,
  # and a failed probe must leave the sidecar supervised, not retired.
  WORLD_REPAIR_DESIRED=1
  local repair_config
  if ! repair_config="$(node "$ROOT/scripts/company-os-world-repair-worker.mjs" --config-check)"; then
    echo "warning: World repair worker is not configured; world failure publication is off." >&2
    return 0
  fi
  local worker_home="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
  local worker_log="$worker_home/world-repair-worker.log"
  (umask 077; mkdir -p "$worker_home")
  node "$ROOT/scripts/company-os-world-repair-worker.mjs" --watch >>"$worker_log" 2>&1 &
  WORLD_REPAIR_PID=$!
  WORLD_REPAIR_STARTED_AT="$(date +%s)"
  WORLD_REPAIR_ENABLED=1
  local worker_pid_file="${HSM_WORLD_REPAIR_PID_FILE:-$worker_home/world-repair-worker.pid}"
  if ! (umask 077; printf '%s\n' "$WORLD_REPAIR_PID" > "$worker_pid_file"); then
    echo "warning: could not write World repair PID file $worker_pid_file; supervising PID $WORLD_REPAIR_PID in memory." >&2 || true
  fi
  echo "   • World repair: enrolled publication worker started (log: $worker_log)" || true
}

supervisor_restart_policy() {
  local current_backoff="$1"
  local started_at="$2"
  local now="${3:-$(date +%s)}"
  local stable_window="${HSM_SUPERVISOR_STABLE_UPTIME_SECONDS:-30}"
  if [[ ! "$stable_window" =~ ^[1-9][0-9]*$ ]]; then
    stable_window=30
  fi
  if [[ "$started_at" =~ ^[0-9]+$ ]] \
    && (( started_at > 0 && now >= started_at && now - started_at >= stable_window )); then
    printf '1 1\n'
    return 0
  fi
  local next_backoff=$((current_backoff * 2))
  if (( next_backoff > 30 )); then next_backoff=30; fi
  printf '%s %s\n' "$current_backoff" "$next_backoff"
}

start_outside_agent_bridge() {
  bash "$ROOT/scripts/company-os-outside-agents.sh" &
  OUTSIDE_AGENT_PID=$!
}

supervise_company_os_children() {
  local foreground_pid="${1:-}"
  local console_backoff=1
  local beads_backoff=1
  local world_repair_backoff=1
  local world_repair_start_failures=0
  local beads_outbox_backoff=1
  local beads_sync_start_failures=0
  local beads_outbox_start_failures=0
  local next_backoff=1
  local outside_agent_backoff=1
  local restart_policy restart_delay
  while true; do
    if [[ "${HSM_COMPANY_OS_OUTSIDE_AGENTS:-0}" == "1" ]] \
      && { [[ -z "${OUTSIDE_AGENT_PID:-}" ]] || ! kill -0 "$OUTSIDE_AGENT_PID" 2>/dev/null; }; then
      if [[ -n "${OUTSIDE_AGENT_PID:-}" ]]; then wait "$OUTSIDE_AGENT_PID" 2>/dev/null || true; fi
      echo "warning: outside-agent bridge exited; restarting in ${outside_agent_backoff}s." >&2
      sleep "$outside_agent_backoff"
      if (( outside_agent_backoff < 30 )); then outside_agent_backoff=$((outside_agent_backoff * 2)); fi
      if (( outside_agent_backoff > 30 )); then outside_agent_backoff=30; fi
      start_outside_agent_bridge
    fi
    if [[ -n "$foreground_pid" ]] && ! kill -0 "$foreground_pid" 2>/dev/null; then
      wait "$foreground_pid" 2>/dev/null || true
      if [[ "${NEXT_SUPERVISED:-0}" == "1" ]]; then
        restart_policy="$(supervisor_restart_policy "$next_backoff" "${NEXT_STARTED_AT:-0}")"
        restart_delay="${restart_policy%% *}"
        next_backoff="${restart_policy##* }"
        echo "warning: Company Console UI exited; restarting in ${restart_delay}s." >&2
        sleep "$restart_delay"
        start_next_console
        foreground_pid="$NEXT_PID"
      else
        return 0
      fi
    fi

    if [[ "${HSM_COMPANY_OS_SKIP_CONSOLE:-0}" != "1" ]] \
      && { [[ -z "${HSM_PID:-}" ]] || ! kill -0 "$HSM_PID" 2>/dev/null; }; then
      if [[ -n "${HSM_PID:-}" ]]; then wait "$HSM_PID" 2>/dev/null || true; fi
      restart_policy="$(supervisor_restart_policy "$console_backoff" "${HSM_STARTED_AT:-0}")"
      restart_delay="${restart_policy%% *}"
      console_backoff="${restart_policy##* }"
      echo "warning: hsm_console exited; restarting in ${restart_delay}s." >&2
      sleep "$restart_delay"
      if start_hsm_console "$HSM_CONSOLE_START_MODE" && wait_console_health; then
        echo "hsm_console supervision recovered on ${CONSOLE_ORIGIN}."
      else
        if [[ -n "${HSM_PID:-}" ]] && kill -0 "$HSM_PID" 2>/dev/null; then
          kill "$HSM_PID" 2>/dev/null || true
          wait "$HSM_PID" 2>/dev/null || true
        fi
        # A process that stayed alive while failing its health probe did not
        # earn the stable-uptime reset window.
        HSM_STARTED_AT=0
      fi
    fi

    if [[ "${BEADS_SYNC_DESIRED:-0}" == "1" ]] \
      && { [[ -z "${BEADS_SYNC_PID:-}" ]] || ! kill -0 "$BEADS_SYNC_PID" 2>/dev/null; }; then
      if [[ -n "${BEADS_SYNC_PID:-}" ]]; then wait "$BEADS_SYNC_PID" 2>/dev/null || true; fi
      restart_policy="$(supervisor_restart_policy "$beads_backoff" "${BEADS_SYNC_STARTED_AT:-0}")"
      restart_delay="${restart_policy%% *}"
      beads_backoff="${restart_policy##* }"
      echo "warning: Beads projection reconciler exited; restarting in ${restart_delay}s." >&2
      sleep "$restart_delay"
      start_beads_projection_sync
      if [[ "$BEADS_SYNC_ENABLED" == "1" ]]; then
        beads_sync_start_failures=0
      else
        beads_sync_start_failures=$((beads_sync_start_failures + 1))
        # A start attempt that produced no child did not earn the stable-uptime
        # reset, so backoff keeps growing and the failure keeps being reported.
        BEADS_SYNC_STARTED_AT=0
        echo "warning: Beads projection reconciler did not restart (consecutive failures: ${beads_sync_start_failures}); still supervised, retrying." >&2
      fi
    fi
    if [[ "${BEADS_OUTBOX_DESIRED:-0}" == "1" ]] \
      && { [[ -z "${BEADS_OUTBOX_PID:-}" ]] || ! kill -0 "$BEADS_OUTBOX_PID" 2>/dev/null; }; then
      if [[ -n "${BEADS_OUTBOX_PID:-}" ]]; then wait "$BEADS_OUTBOX_PID" 2>/dev/null || true; fi
      restart_policy="$(supervisor_restart_policy "$beads_outbox_backoff" "${BEADS_OUTBOX_STARTED_AT:-0}")"
      restart_delay="${restart_policy%% *}"
      beads_outbox_backoff="${restart_policy##* }"
      echo "warning: Beads outbox executor exited; restarting in ${restart_delay}s." >&2
      sleep "$restart_delay"
      start_beads_outbox_worker
      if [[ "$BEADS_OUTBOX_ENABLED" == "1" ]]; then
        beads_outbox_start_failures=0
      else
        beads_outbox_start_failures=$((beads_outbox_start_failures + 1))
        BEADS_OUTBOX_STARTED_AT=0
        echo "warning: Beads outbox executor did not restart (consecutive failures: ${beads_outbox_start_failures}); still supervised, retrying." >&2
      fi
    fi
    if [[ "${WORLD_REPAIR_DESIRED:-0}" == "1" ]] \
      && { [[ -z "${WORLD_REPAIR_PID:-}" ]] || ! kill -0 "$WORLD_REPAIR_PID" 2>/dev/null; }; then
      if [[ -n "${WORLD_REPAIR_PID:-}" ]]; then wait "$WORLD_REPAIR_PID" 2>/dev/null || true; fi
      restart_policy="$(supervisor_restart_policy "$world_repair_backoff" "${WORLD_REPAIR_STARTED_AT:-0}")"
      restart_delay="${restart_policy%% *}"
      world_repair_backoff="${restart_policy##* }"
      echo "warning: World repair publication worker exited; restarting in ${restart_delay}s." >&2
      sleep "$restart_delay"
      start_world_repair_worker
      if [[ "$WORLD_REPAIR_ENABLED" == "1" ]]; then
        world_repair_start_failures=0
      else
        world_repair_start_failures=$((world_repair_start_failures + 1))
        WORLD_REPAIR_STARTED_AT=0
        echo "warning: World repair publication worker did not restart (consecutive failures: ${world_repair_start_failures}); still supervised, retrying." >&2
      fi
    fi
    sleep 2
  done
}

if [[ "${HSM_COMPANY_OS_SKIP_CONSOLE:-0}" != "1" ]]; then
  if [[ "${HSM_COMPANY_OS_RELEASE:-0}" == "1" ]]; then
    echo "Building hsm_console (release)…"
  else
    echo "Building hsm_console (debug; first compile may take a while)…"
  fi
  if ! start_hsm_console_until_ready; then
    echo "error: hsm_console did not respond at $HEALTH_URL after ${HSM_CONSOLE_STARTUP_RETRIES} startup attempts (see logs above)." >&2
    exit 1
  fi
fi

if [[ "${HSM_COMPANY_OS_OUTSIDE_AGENTS:-0}" == "1" ]]; then
  start_outside_agent_bridge
fi

start_beads_projection_sync
start_beads_outbox_worker
start_world_repair_worker

# Beads drift gate at boot: records a bv_drift gate result against the
# committed .bv/baseline.json (scheduled invocation until a CI pipeline
# exists). Non-fatal — a critical drift is recorded as a FAIL gate and
# surfaced here, never blocks the stack. HSM_BEADS_DRIFT_GATE=0 disables.
if [[ "${HSM_BEADS_DRIFT_GATE:-1}" != "0" ]] && command -v bv >/dev/null 2>&1 && [[ -f .bv/baseline.json ]]; then
  drift_gate_bead="${HSM_BEADS_DRIFT_GATE_BEAD:-hsm-g2vq}"
  drift_bead_line="$(br show "$drift_gate_bead" 2>/dev/null | head -1 || true)"
  if [[ -z "$drift_bead_line" || "$drift_bead_line" == *"CLOSED]"* || "$drift_bead_line" == *"TOMBSTONE]"* ]]; then
    echo "   • Beads drift:     WARNING — gate bead ${drift_gate_bead} is closed or missing; drift gate results are landing on a dead bead. Point HSM_BEADS_DRIFT_GATE_BEAD at an open standing bead." >&2
  fi
  if drift_out=$(node scripts/beads-verification-gates.mjs drift "$drift_gate_bead" 2>/dev/null); then
    echo "   • Beads drift:     OK vs committed baseline (gate recorded)"
  else
    case $? in
      1) echo "   • Beads drift:     CRITICAL drift vs baseline — FAIL gate recorded: ${drift_out}" ;;
      *) echo "   • Beads drift:     gate not recorded (bv/br unavailable or errored)" ;;
    esac
  fi
fi

report_launch_phase services

echo ""
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo " Company OS is up"
echo "   • API / graph:     ${CONSOLE_ORIGIN}/api/company/*"
echo "   • Health:          ${HEALTH_URL}"
echo "   • UI (Next dev):   http://localhost:${HSM_COMPANY_CONSOLE_PORT}"
echo "   • Power Mode:      on by default on localhost; top-right control exposes safe advanced surfaces"
echo "   • Chat backend:    ${HSM_AGENT_CHAT_PROVIDER}"
echo "   • Exec backend:    ${HSM_EXECUTION_BACKEND}"
echo "   • Worker backend:  ${HSM_EXECUTE_WORKER_BACKEND}"
echo "   • Tool sandbox:    HSM_SRT=${HSM_SRT} (${HSM_TOOL_SANDBOX})"
if command -v "${HSM_RTK_BIN}" >/dev/null 2>&1; then
  echo "   • RTK projection:  ${HSM_RTK_MODE} (${HSM_RTK_BIN})"
else
  echo "   • RTK projection:  fallback to raw output (${HSM_RTK_BIN} not found)"
fi
echo "   • Console launch:  ${HSM_CONSOLE_FALLBACK_MODE}"
if [[ -n "${HSM_CLAUDE_HARNESS_URL:-}" ]]; then
  echo "   • Claude harness:  ${HSM_CLAUDE_HARNESS_URL}  (POST /run, /run-ax, /optimize-ax)"
  if [[ -n "${HSM_CLAUDE_CLI_PATH:-}" ]]; then
    echo "   • Claude CLI:      ${HSM_CLAUDE_CLI_PATH}"
  fi
  if [[ -n "${HSM_EXECUTOR_URL:-}" ]]; then
    echo "   • Executor:        ${HSM_EXECUTOR_URL}  (code-execution model — execute/resume tools)"
  else
    echo "   • Executor:        off  (HSM_EXECUTOR=1 to enable code-execution model)"
  fi
else
  echo "   • Claude harness:  off  (HSM_CLAUDE_HARNESS=1 or HSM_EXTRACTED_HARNESSES=1)"
fi
if [[ -n "${HSM_AGENT_CHAT_HARNESS_URL:-}" ]]; then
  echo "   • Agent-chat harness: ${HSM_AGENT_CHAT_HARNESS_URL}  (Console NDJSON proxy)"
else
  echo "   • Agent-chat harness: off  (HSM_AGENT_CHAT_HARNESS=1 or HSM_EXTRACTED_HARNESSES=1)"
fi
if [[ "${HSM_AGENT_CHAT_PROVIDER}" == "ollama" ]]; then
  echo "   • Local model:     ${HSM_AGENT_CHAT_MODEL}"
  echo "   • Ollama:          ${OLLAMA_URL}"
fi
echo "   • DB endpoint:      $(redact_database_url "${HSM_COMPANY_OS_DATABASE_URL}")"
if [[ "${HSM_COMPANY_OS_SKIP_CONSOLE:-0}" == "1" ]]; then
  echo " Ctrl+C stops Next (hsm_console was not started by this script)."
else
  echo " Ctrl+C stops Next + hsm_console. Postgres container keeps running."
fi
echo "   Stop DB: bash scripts/company_os_postgres.sh down"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo ""

if [[ "${HSM_COMPANY_OS_SKIP_NEXT:-0}" == "1" ]]; then
  echo "HSM_COMPANY_OS_SKIP_NEXT=1 — supervising Company OS API and sidecars without starting the Company Console UI."
  trap 'stop_console; exit 130' INT
  trap 'stop_console; exit 143' TERM
  supervise_company_os_children
  exit 0
fi

cd "$CC"
# HSM_CONSOLE_URL / NEXT_PUBLIC_API_BASE already exported for this shell + child.
# Run Next in the background so this shell stays in the foreground process group and
# receives Ctrl+C; then we stop Next and hsm_console reliably.
NEXT_PID=""
NEXT_STARTED_AT=0
NEXT_SUPERVISED=0
start_next_console() {
  # Operator routes fail closed unless a secret is configured or open mode is
  # opted into explicitly (web/company-console/app/lib/auth.ts). The secret was
  # resolved by company-os-operator-auth.sh; never print it, only where it lives.
  case "${OPERATOR_AUTH_SOURCE:-}" in
    file)
      echo "company-console: operator key is stored in ${HSM_OPERATOR_SECRET_FILE} (mode 0600). Paste its contents at /operator-login to sign in."
      ;;
    open)
      echo "company-console: OPERATOR_SECRET is unset and HSM_OPERATOR_AUTH_OPEN=1 was set explicitly; operator routes run in OPEN mode on 127.0.0.1. Local development only."
      ;;
  esac
  bash scripts/run-next-with-path.sh dev -H 127.0.0.1 -p "$HSM_COMPANY_CONSOLE_PORT" &
  NEXT_PID=$!
  NEXT_STARTED_AT="$(date +%s)"
}
if command -v nc &>/dev/null && nc -z 127.0.0.1 "$HSM_COMPANY_CONSOLE_PORT" 2>/dev/null; then
  echo "company-console already listening on http://localhost:${HSM_COMPANY_CONSOLE_PORT}; reusing existing UI."
  trap 'stop_console; exit 130' INT
  trap 'stop_console; exit 143' TERM
  supervise_company_os_children
else
  NEXT_SUPERVISED=1
  start_next_console
  trap 'kill "$NEXT_PID" 2>/dev/null || true; wait "$NEXT_PID" 2>/dev/null || true; stop_console; exit 130' INT
  trap 'kill "$NEXT_PID" 2>/dev/null || true; wait "$NEXT_PID" 2>/dev/null || true; stop_console; exit 143' TERM
  supervise_company_os_children "$NEXT_PID"
fi
