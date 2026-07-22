# Headless Streaming JSON CLI

Bead: `hsm-headless-streaming-json-0vt`

`hsm_agent` is the non-interactive CLI adapter over the shared
`hsm-agent-runtime` session API, canonical `hsm-agent-core` lifecycle, and
`hsm-agent-transport` provider path.

```bash
cargo run -p hsm-agent-cli --bin hsm_agent -- \
  --prompt "Summarize the release evidence" \
  --provider-base-url http://127.0.0.1:11434/v1 \
  --model qwen3 \
  --session-id ci-run-42 \
  --output-format streaming-json
```

Use `--api-key-env OPENROUTER_API_KEY` for authenticated endpoints. Secrets are
read from that environment variable and are never accepted as CLI values.

## Wire contract

Stdout contains only newline-delimited serialized `hsm_agent_core::AgentEvent`
objects. Diagnostics go to stderr. Every event includes:

- `protocol_version` — currently `1`;
- `session_id` — stable for the process turn;
- `seq` — monotonically increasing from `1`;
- `type` — the pinned `AgentEventKind` wire name;
- `payload` — event-specific JSON.

The stable event names are `run.started`, `run.completed`, `run.failed`,
`assistant.delta`, `assistant.message`, `reasoning.summary.delta`, `tool.call`,
`tool.result`, `model.call.started`, `model.call.completed`,
`model.call.failed`, and `model.attempt.retrying`.

Exactly one terminal event is emitted for an accepted turn:
`run.completed` on success or `run.failed` on failure/cancellation. A failure
terminal produces a non-zero process exit. Malformed CLI input, configuration,
or prompt rejection before kernel acceptance emits a synthetic version-1
`run.failed` terminal; silence is never success. `--help` and `--version` are
ordinary informational invocations and do not start a streaming run.

## Runtime and recovery boundary

The CLI does not own an agent loop. It constructs `ProviderTurnExecutor`,
submits one prompt through `hsm_agent_runtime::RuntimeSession`, and writes the
kernel's resulting ordered events verbatim. Arbitrary OpenAI-compatible
endpoints use `RecoveryCapability::ReconcileOnly`: an ambiguous provider
outcome fails closed instead of retrying a request that may already have
succeeded.

The headless CLI is a local/CI embedder, not a second Company OS product path.
It does not provide Company OS tenancy, task/run ledger, memory, governance, or
tool execution. Gate 4 converges supported product and worker callers on the
same runtime API; it must not treat this thin adapter as product authority.
