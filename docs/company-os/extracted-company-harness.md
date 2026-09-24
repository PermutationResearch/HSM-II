# Extracted Company harness (standalone protocol/eval compatibility)

> Gate 4 isolation: this wrapper is not a supported Company execution or
> settlement path. Canonical operator work calls Rust `execute-worker`
> directly, and supported worker backends enter `RuntimeSession`. The wrapper
> remains useful for protocol-shape tests and eval clients that do not settle a
> Company task from its inferred `CompletionEvent` stream.

Codex / Claude Code **shape** without requiring their CLIs:

| Piece | Implementation |
|--------|----------------|
| Thin operator chat | Next `agent-chat` (routing, memory, skills) |
| Extracted harness | `services/claude-harness` **`POST /run`** with **`driver=company`** |
| Agent loop | `hsm_console` **`execute-worker`** → `rlm_repl` or `hsm_native_worker` |
| Model | Whatever the gateway serves — **Ollama**, **OpenRouter**, etc. (`HSM_AGENT_CHAT_MODEL`) |
| Telemetry | **`CompletionEvent`** NDJSON (same contract as Claude Code harness) |

## Env (local Ollama)

```bash
HSM_HARNESS_DRIVER=company
HSM_CLAUDE_HARNESS=1
HSM_CLAUDE_HARNESS_URL=http://127.0.0.1:3848
HSM_OPERATOR_EXTRACTED_HARNESS=1
HSM_EXECUTE_WORKER_BACKEND=rlm_repl
HSM_EXECUTOR=1
HSM_AGENT_CHAT_PROVIDER=ollama
HSM_AGENT_CHAT_MODEL=openai/gpt-oss-120b:free
```

`bash scripts/company-os-up.sh` sources `config/qwen3-ollama.env` and starts the harness sidecar.

## Optional Claude Code CLI

```bash
HSM_CLAUDE_HARNESS=1
HSM_HARNESS_DRIVER=claude
HSM_EXECUTION_BACKEND=claude
```

Uses `claude -p` in `runner.ts` — only when you explicitly want Anthropic's CLI.
`HSM_EXECUTION_BACKEND=claude` alone no longer starts this sidecar: nothing on
the Company path calls it, so `HSM_CLAUDE_HARNESS=1` is the explicit opt-in.

## Meta-harness smol_code

Eval-only: `HSM_META_HARNESS_EXECUTE=smol_code` — not operator dispatch.

## Direct API

```bash
curl -sN http://127.0.0.1:3848/run -H 'Content-Type: application/json' \
  -d '{"task_id":"<uuid>","company_id":"<uuid>","prompt":"/agent …","driver":"company","worker_backend":"rlm_repl"}'
```

The Rust controlled-execute endpoint rejects `backend=claude_harness` and
`backend=ax_harness` with HTTP 410. Call this standalone endpoint only for
protocol/eval compatibility; it is not task authority.
