# Company execution harness (`services/claude-harness`)

> Runtime-consolidation boundary: this service is standalone protocol/eval
> tooling. It is not registered as a supported Company execution backend and
> its `CompletionEvent` terminal must not settle a Company task. Canonical
> Company work enters Rust `execute-worker` directly.

**Default:** model-agnostic **`HSM_HARNESS_DRIVER=company`** → `execute-worker` + Ollama/OpenRouter/any gateway model.

**Optional:** `HSM_HARNESS_DRIVER=claude` → Claude Code CLI (`claude -p`).

# Claude harness (legacy title)

Runs **Claude Code** (`claude -p --output-format stream-json`) and maps lines to **`CompletionEvent`** (same JSON shape as `src/runtime_control.rs`) so the Company Console and Rust runtime gates stay consistent.

## Tools (same backend as the Rust worker)

| Surface | What you see in stream-json |
|--------|------------------------------|
| **Native Hermes** (`hsm_console` execute-worker) | `tool_use` names like `list_directory`, `bash`, `company_list_tasks` |
| **This harness + MCP** (`HSM_EXECUTOR_URL` set) | MCP tools **`execute`**, **`resume`**, plus Claude builtins (`Read`, `Bash`, …) |

`execute` runs sandboxed TypeScript that uses **`tools.call(name, params)`** against the executor registry — the same kind of calls the Rust agent loop uses. Finishing a turn without native tool names in the stream is normal: **`execute` is the umbrella tool**; Company Console treats **`execute`** as high-value evidence (`HIGH_VALUE_WORKER_TOOLS` in `web/company-console/app/lib/agent-chat-server.ts`).

## Env

- `HSM_EXECUTOR_URL` — optional; when set, MCP config wires **execute/resume** (see `executor/src/mcp-server.ts`).
- `HSM_CLAUDE_HARNESS_SESSION_DIR` — persisted session JSON for resume/debug (default `.hsmii/claude-harness-sessions`).

## Related

- **[Ax (@ax-llm/ax)](https://github.com/ax-llm/ax)** — typed signatures, AxGEPA; see also [`docs/company-os/ax-harness-evolution-stack.md`](../../docs/company-os/ax-harness-evolution-stack.md) (FlashEvolve + Continual Harness map).

- **`docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md`** — locked **`NEXT_URL` / `HSM_URL` / meta-harness / LongMemEval** env matrix (compare scores across runs).
- **`services/agent-chat-harness`** — headless **`POST /run`** against Company Console **`/api/agent-chat-reply/stream`** (operator NDJSON passthrough + logs; default port **3849**; mirrors this package’s HTTP shape).

## Ax (DSPy-style) typed turns — additive runner

In addition to the Claude Code subprocess path, the harness exposes an
**Ax-typed** path that returns a structured artifact the Gate can verify
deterministically: `{ answer, confidence, ship: "approve" | "block" }`.

| Endpoint | Body | Purpose |
|---|---|---|
| `POST /run-ax` | `{ task_id, task, provider?, api_key?, model? }` | One typed agent turn. Streams `ax_turn_start` → `ax_turn_assistant` → `ax_turn_complete` as NDJSON `CompletionEvent`s — same shape as `/run`. |
| `POST /optimize-ax` | `{ task_id, trainset: [{ task, expected_ship }], num_trials?, provider?, ... }` | Runs **AxGEPA** over the demo-turn signature against a labeled trainset; emits `ax_optimize_start` → `ax_optimize_complete` with Pareto front summary. |

Provider resolution: request-body fields override env (`HSM_AX_PROVIDER`,
`HSM_AX_API_KEY` or `ANTHROPIC_API_KEY` / `OPENAI_API_KEY`, `HSM_AX_MODEL`).
Provider defaults to `anthropic`.

Additive: `/run` (Claude Code subprocess path) is unchanged and remains the
default. Both paths emit the same `CompletionEvent` contract — the Rust gate
parses them identically.
