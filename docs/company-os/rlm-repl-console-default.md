# RLM REPL — default console worker (Codex-class)

## Contract

| Turn type | Path |
|-----------|------|
| Substantive repo/doc/coding | `worker-dispatch` → `POST …/execute-worker` with `backend=rlm_repl` |
| Thin chat | Conversational LLM or `hsm_native_worker` execute-worker |
| Meta-harness eval | Optional `HSM_META_HARNESS_EXECUTE=smol_code` (Python `smol_code_turn.py` only) |

Console **does not** spawn `smol_code_turn.py` on operator dispatch anymore.

## Env (local Ollama)

From `config/qwen3-ollama.env`:

```bash
HSM_CONSOLE_CODE_AGENT=rlm_repl
HSM_EXECUTE_WORKER_BACKEND=rlm_repl
HSM_EXECUTOR=1
HSM_EXECUTOR_URL=http://127.0.0.1:3849
```

Start stack: `bash scripts/company-os-up.sh` (starts executor when `HSM_EXECUTOR=1`).

## Model driver

RLM REPL steps use `LlmClient` / company gateway → the configured provider and `HSM_AGENT_CHAT_MODEL` (OpenRouter free by default). That replaces a separate smol_code protocol for console; smol remains a **meta-harness** code-agent implementation.

## Tools

Inside the REPL: `tools.call('company_*', …)`, read/grep, and typed workspace
effects. `write` and `edit` lower to the governed workspace-effect/Hashline
path with an explicit write set and receipt; raw `bash` is not an RLM workspace
mutation surface. Do not register ColGREP/OfficeMD as chat-native tools — use
read-only adapters or a governed `tools.call` bridge.
