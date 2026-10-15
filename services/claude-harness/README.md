# Claude Code + Ax harness (`services/claude-harness`)

> Runtime-consolidation boundary: this service is optional standalone
> protocol/eval tooling, started only with `HSM_CLAUDE_HARNESS=1`. It is not a
> Company execution backend and its `CompletionEvent` terminal must not settle a
> Company task. Company work enters Rust `execute-worker` directly; a governed
> Claude Code task runs through the `vendor_cli` lane
> ([`services/vendor-cli-shim`](../vendor-cli-shim/README.md)).

| Endpoint | What it runs |
|---|---|
| `POST /run` | Claude Code CLI (`claude -p --output-format stream-json`). `driver` may be omitted, `claude`, or `claude_cli`. |
| `POST /run-ax`, `POST /optimize-ax` | Ax typed turns and AxGEPA optimization (see below). Called by the Console Ax gate. |
| `POST /v1/chat/completions` | OpenAI-compatible single turn, bound to the attended Claude host. |

The former `driver=company` proxy to `execute-worker` is retired. `/run`
refuses it with HTTP 410, including when it comes from a stale
`HSM_HARNESS_DRIVER=company`; any other unknown driver is a 400.

Model routing is host-authoritative. A model-aware request carries an immutable
`host_model_binding` (`hsm.company_os.host_model_binding.v1`) with the selected
provider/model, source (`codex_host`, `claude_host`, `zeron_selected`, or
`company_adopted_fallback`), non-secret attestation, and fallback policy. The
harness records that binding on every emitted event and forwards it unchanged to
`execute-worker`; it never invents an Ollama/OpenRouter fallback for an attended
Codex or Claude turn.

# Claude harness (legacy title)

Runs **Claude Code** (`claude -p --output-format stream-json`) and maps lines to **`CompletionEvent`** (same JSON shape as `src/runtime_control.rs`) so the Company Console and Rust runtime gates stay consistent.

## Tools (same backend as the Rust worker)

| Surface | What you see in stream-json |
|--------|------------------------------|
| **Native Hermes** (`hsm_console` execute-worker) | `tool_use` names like `list_directory`, `bash`, `company_list_tasks` |
| **This harness + MCP** (`HSM_EXECUTOR_URL` set) | MCP tool **`execute`**; host-owned routes handle any continuation |

`execute` runs sandboxed TypeScript that uses **`tools.call(name, params)`** against the executor registry — the same kind of calls the Rust agent loop uses. Finishing a turn without native tool names in the stream is normal: **`execute` is the umbrella tool**; Company Console treats **`execute`** as high-value evidence (`HIGH_VALUE_WORKER_TOOLS` in `web/company-console/app/lib/agent-chat-server.ts`).

## Env

- `HSM_EXECUTOR_URL` — optional; when set, MCP config wires **execute/resume** (see `executor/src/mcp-server.ts`).
- `HSM_EXECUTOR_URL` — optional; when set, MCP config wires **execute** (see `executor/src/mcp-server.ts`).
- `HSM_CLAUDE_HARNESS_SESSION_DIR` — persisted session JSON for resume/debug (default `~/.hsmii/company-os/claude-harness/sessions`).

The compatibility `POST /v1/chat/completions` endpoint is also fail-closed:
its body must include the same `host_model_binding` used by the attended
Claude host. A bare OpenAI-style `model` field is only a consistency check; it
cannot select or authorize a model. The response echoes provider, requested /
effective model, source, fallback reason, usage, and any provider-reported cost.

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
| `POST /run-ax` | `{ task_id, task, host_model_binding, api_key?, provider?, model? }` | One typed agent turn. `host_model_binding` is required and authoritative; `provider?` and `model?` may only repeat the bound values. Streams `ax_turn_start` → `ax_turn_assistant` → `ax_turn_complete` as NDJSON `CompletionEvent`s — same shape as `/run`. |
| `POST /optimize-ax` | `{ task_id, trainset: [{ task, expected_ship }], host_model_binding, num_trials?, api_key?, provider?, ... }` | Runs **AxGEPA** over the demo-turn signature against a labeled trainset; both student and teacher use the immutable binding. Emits `ax_optimize_start` → `ax_optimize_complete` with Pareto front summary. |

Provider/model resolution comes from the authenticated `host_model_binding`;
the harness rejects missing or contradictory bindings instead of selecting a
process-global model. The Claude Code subprocess lane additionally requires a
`claude_host` binding; `company_adopted_fallback` is reserved for the
unattended Company worker lane and is refused by the attended CLI adapter.
`api_key` may be supplied explicitly or through the
provider credential environment (`HSM_AX_API_KEY`, `ANTHROPIC_API_KEY`, or
`OPENAI_API_KEY`), and is never included in receipts.

Additive: `/run` (Claude Code subprocess path) is unchanged. Both paths emit the same `CompletionEvent` contract — the Rust gate
parses them identically.


## History and worktree cleanup

Default history lives in `~/.hsmii/company-os/claude-harness/sessions`, independently of
the checkout. `/health` reports the absolute resolved location and any legacy
JSON sessions in `.hsmii/claude-harness-sessions`. Access to a session found only in that legacy
location fails with recovery guidance rather than silently starting over.

Stop the harness and copy missing legacy files without overwriting existing
history, then verify through the session endpoint before deleting the worktree.
`HSM_CLAUDE_HARNESS_SESSION_DIR` explicitly overrides the directory; relative overrides still
resolve from startup cwd and retain their deletion risk. Files are private and
snapshot writes use atomic replacement. Malformed or mismatched snapshots fail
visibly and are preserved. No history is automatically migrated or deleted.

See [the storage contract](../../docs/company-os/DURABLE_SESSION_HISTORY.md).
