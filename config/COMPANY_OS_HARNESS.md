# Company OS unified harness

**One entry point for release regression:** `bash scripts/company-os-harness.sh smoke`

**One canonical model:** OpenRouter `openai/gpt-oss-120b:free`

**One scored path:** agent-chat worker stream — not Ax, not Harbor, not `rlm_repl`.

`hsm_native_worker` is the canonical identity for the HSM-II native ReAct worker. New API responses and records use it. `native_hermes` is accepted only when reading historical data; it does **not** identify a separate runtime.


**Unified stack (GraphJin + graphify + codegraph + Ax):** [`COMPANY_OS_UNIFIED_STACK.md`](./COMPANY_OS_UNIFIED_STACK.md) — canonical worker on OpenRouter **`openai/gpt-oss-120b:free`**. **Integrations:** [`COMPANY_OS_INTEGRATIONS.md`](./COMPANY_OS_INTEGRATIONS.md).

---

## Architecture (three lanes, one model)

```mermaid
flowchart LR
  subgraph scored["Meta-harness scores this"]
    Next["Next /api/agent-chat-reply/stream"]
    Worker["hsm_console execute-worker"]
    Native["HSM-II native ReAct"]
    Tools["company_* tools + finalize_response"]
    Next --> Worker --> Native --> Tools
  end
  subgraph code["Code agent lane (optional)"]
    Py["meta-harness Python CodeAgent"]
    Rlm["POST …/rlm-tools/tools/call"]
    Py --> Rlm --> Tools
  end
  subgraph sidecar["Observe only"]
    Ax["optional claude-harness POST /run-ax"]
    Cont["continual JSONL + refiner deltas"]
  end
  subgraph separate["Separate gate"]
    Harbor["Harbor + Ollama in Docker"]
  end
  OpenRouter["OpenRouter openai/gpt-oss-120b:free"]
  OpenRouter --> Native
  OpenRouter --> Py
  OpenRouter --> Ax
  OpenRouter --> Harbor
```

| Lane | Endpoint / script | Model | Meta-harness KPI? |
|------|-------------------|-------|-------------------|
| **Agent-chat worker** | `POST /api/agent-chat-reply/stream` -> **HSM native worker** (`hsm_native_worker`) | `openai/gpt-oss-120b:free` via OpenRouter | **Yes** — `tool_start`, `finalize_response`, mean score |
| **Smol-style code agent** | `HSM_META_HARNESS_EXECUTE=smol_code` → `scripts/meta-harness/smol_code_turn.py` → **`rlm-tools`** | Optional explicit Ollama lane | **Yes** — same `score_turn` KPIs; fewer LLM steps; no Next worker poll |
| **Ax gate** | Optional `claude-harness` **`POST /run-ax`** (`@ax-llm/ax`) | Provider configured through `HSM_AX_*` | **No** — ship/approve overlay only |
| **Harbor** | `bash scripts/company-os-harness.sh harbor` | OpenRouter free | **No** — isolated verdict task |
| **Continual** | `~/.hsm/meta-harness/live/agent_chat_turns.jsonl` | — | Review until promote |

**Do not use `rlm_repl` for Ollama eval.** Executor + REPL often hits `OLLAMA_LATENCY_BUDGET_MS` → 0 tools, score ~0.09.

---


## GEPA task prompts (week-1 slice)

Reflective prompt evolution for the three **iter00_180220** failures (`eng_validate_delivery`, `qa_validate`, `eng_perf`) using NDJSON trajectories + failure taxonomy ([GEPA](https://arxiv.org/abs/2507.19457)).

```bash
# 1) Evolve prompts from prior candidate (deterministic, no Ollama):
bash scripts/company-os-harness.sh gepa-optimize

# 2) Re-score the 3 tasks with evolved prompts (smol_code + openai/gpt-oss-120b:free):
bash scripts/company-os-harness.sh gepa-smoke

# Optional: apply GEPA overrides during full 8-task runs:
HSM_META_HARNESS_GEPA_OVERRIDES=1 bash scripts/company-os-harness.sh smoke-react-8
```

Artifacts: `config/gepa-meta-harness-overrides.json` (prompt overrides + lineage). Optimizer: `scripts/meta-harness/gepa_task_prompt_optimizer.py`.

---
## Commands (canonical)

```bash
bash scripts/company-os-harness.sh profile     # print effective unified profile
bash scripts/company-os-harness.sh up            # restart stack + preflight
bash scripts/company-os-harness.sh ideal         # alias of the strict release smoke
bash scripts/company-os-harness.sh smoke         # strict canonical OpenRouter-free worker smoke
bash scripts/company-os-harness.sh ollama-smoke  # optional local lane; requires explicit OLLAMA_MODEL
bash scripts/company-os-harness.sh smoke-react   # HSM-II native ReAct worker (harder on 4B)
bash scripts/company-os-harness.sh smoke-react-8 # all 8 EVAL_TASKS via HSM-II native ReAct

| **`smoke-react-8`** | `bash scripts/company-os-harness.sh smoke-react-8` | All **8** EVAL_TASKS via HSM native worker (`hsm_native_worker`) |

**smol_code regression (403 / event loop):** models must not call skill slugs (`repo-intel`) via rlm-tools — use `grep`/`read`/`company_*`. Fixed in `company_os_code_tools.py` (sync httpx + allowlist guard).

bash scripts/company-os-harness.sh run           # up + company eval pack + refiner artifacts
bash scripts/company-os-harness.sh harbor        # Harbor hsm-verdict-gate on OpenRouter free
```

Nemotron-Labs-Diffusion via local SGLang:

```bash
set -a && source config/nemotron-sglang.env && set +a
bash scripts/nemotron-sglang-up.sh
bash scripts/nemotron-sglang-smoke.sh
bash scripts/nemotron-sglang-eval-matrix.sh
```

Guide: **`docs/company-os/nemotron-labs-diffusion-sglang-lane.md`**.

Capability-negotiated vLLM serving with chunked prefill, optional LMCache,
speculative decoding, and explicit prefill/decode roles:

```bash
set -a && source config/vllm-serving.env && set +a
bash scripts/vllm-up.sh --dry-run
bash scripts/vllm-up.sh
bash scripts/vllm-smoke.sh
```

Guide: **`docs/company-os/VLLM_CACHE_AND_DISAGGREGATED_SERVING.md`**. Prefill/decode
profiles configure workers but still require a version-matched KV connector and
external request router; a dry run is not cluster-readiness evidence.

**Code agent (Smolagents-inspired):** `smoke-code` sets `HSM_META_HARNESS_EXECUTE=smol_code`. The model emits Python (loops/conditionals in one step); tools run through the same Rust registry as `hsm_native_worker` via `POST …/rlm-tools/tools/call`. Optional full [smolagents](https://github.com/huggingface/smolagents) runtime: `pip install smolagents litellm` and `HSM_CODE_AGENT_USE_SMOLAGENTS=1`.

Ollama eval is the **default** when `HSM_AGENT_CHAT_PROVIDER=ollama`: the harness applies the locked profile (600s worker, 660s telemetry, 4 ReAct turns, embed off, stops embedding models on GPU).

---

## Unified env (Ollama eval — forced by harness)

| Variable | Eval value | Purpose |
|----------|------------|---------|
| `HSM_EXECUTE_WORKER_BACKEND` | `hsm_native_worker` | HSM-II native ReAct + `company_*` tools |
| `HSM_EXECUTOR` | `0` | No RLM REPL |
| `HSM_MEMORY_EMBED_ENABLED` | `0` | No embed API during eval |
| `HSM_MEMORY_RERANK_BRIDGE` | `0` | No qwen3-embedding on GPU |
| `HSM_OPERATOR_WORKER_TIMEOUT_SEC` | `600` | ~10 min worker |
| `HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS` | `660000` | ~11 min SSE wait |
| `HSM_HERMES_MAX_TURNS` | `4` | Room to finalize on 4B |
| `HSM_META_HARNESS_OLLAMA_PAPER_SMOKE` | `1` | Shorter paper-smoke prompts |
| `HSM_OLLAMA_EVAL` | `1` | `company-os-up` respects embed=0, 4 turns |

Full defaults and comments: **`config/qwen3-ollama.env`**.

Implementation: **`scripts/lib/company-os-unified-harness.sh`**.

### Ollama 4B reliability (meta-harness worker path)

When `HSM_OLLAMA_EVAL=1`, the unified profile also sets:

| Variable | Value | Why |
|----------|-------|-----|
| `HSM_TYPED_CONTROLLER_ENABLED` | `0` | Avoids 13k+ skill-catalog payloads that caused turn-0 timeouts |
| `HSM_LLM_TURN0_RETRIES` | `3` | Rust worker retries first Ollama call with backoff |
| `HSM_OLLAMA_MAX_TOKENS` | `2048` | Enough tokens for tool JSON on `/api/chat` |
| `HSM_META_HARNESS_OLLAMA_PREWARM_BETWEEN_TASKS` | `1` | `ollama-prewarm.sh` before tasks 2–3 |
| `HSM_META_HARNESS_FAIL_FAST_LLM_UNAVAILABLE` | `1` | Harness stops polling after unrecoverable turn-0 failure |

**Honest limit:** This maximizes **worker + tools + finalize** on local 4B. It does not make Ax and meta-harness the same benchmark. For a fast model gate only, use `HSM_META_HARNESS_EXECUTE=ax` (no `company_*` tool KPIs).

### Code-agent env (`smoke-code` / `HSM_META_HARNESS_EXECUTE=smol_code`)

| Variable | Default | Purpose |
|----------|---------|---------|
| `HSM_CODE_AGENT_MAX_STEPS` | `6` | Max Ollama→Python iterations (fallback loop) |
| `HSM_CODE_AGENT_USE_SMOLAGENTS` | `0` in harness; `1` tries `smolagents` if installed |
| `HSM_CODE_TOOL_CALL_TIMEOUT_SEC` | `120` | Per-tool HTTP timeout to `rlm-tools` |

Ad-hoc turn: `python3 scripts/meta-harness/smol_code_turn.py --company-id … --persona … --prompt "…" --out /tmp/turn.ndjson`

**Security:** Default harness uses local `exec()` with a restricted namespace (no subprocess). For untrusted models, run inside Docker/E2B/Modal and point `HSM_CODE_AGENT_EXECUTOR` at that sandbox (future).

---

## Legacy aliases (all delegate to the same profile)

| Script | Behavior |
|--------|----------|
| `scripts/company-os-ollama-eval-up.sh` | → `company-os-harness.sh` (same Ollama profile) |
| `scripts/company-os-meta-harness-ideal.sh` | → `company-os-harness.sh` |
| `scripts/company-os-agent-chat-meta-harness-smoke.sh` | Smoke only if stack already up |

---

## Troubleshooting

| Symptom | Fix |
|---------|-----|
| score ~0.09, tools=0 | `bash scripts/company-os-harness.sh up`; confirm `hsm_native_worker`, not `rlm_repl` |
| 409 telemetry timeout while worker still running | Re-run `up` (harness forces 600s/660s); check `profile` |
| Slow / hung first turn | `ollama ps` — only chat model loaded; harness stops embed models |
| OpenRouter key missing | Set `OPENROUTER_API_KEY` in `.env` |
| Ax works, smoke fails | Expected: Ax is lighter; smoke needs full tool loop + finalize |
| Next not on 3050 | `/tmp/hsm-company-os-harness-up.log` |

---

## CI vs local

- **CI** (`.github/workflows/meta-harness.yml`): fixture replay, no live Ollama.
- **Local truth**: `bash scripts/company-os-harness.sh smoke`.

Deep dive: **`docs/EVAL_AND_META_HARNESS.md`**, operator guide **`docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`**.
