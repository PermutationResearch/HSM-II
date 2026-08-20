# hsm-agent-web

Minimal browser/Node WebAssembly shell over the same provider-neutral HSM
kernel as the native `hsm_agent` binary.

The shell exports:

- `BrowserAgent.openAi(...)`, `.anthropic(...)`, and `.localHttp(...)`;
- `await agent.prompt(instruction)` to receive a `BrowserTurn` after kernel
  acceptance;
- `await agent.nextEvent()` for ordered AgentEvent JSON;
- `await turn.result()` for the final assistant message;
- `turn.cancel()` for idempotent cancellation, including after `result()` has
  started.

It links no Reqwest, Hyper, TLS, OpenSSL, filesystem, workspace, telemetry,
MCP, or Company OS implementation. The JavaScript host supplies Fetch,
AbortController, readable streams, and timers. Direct browser provider keys
remain visible to page code and subject to CORS; untrusted pages should use a
capability-scoped host proxy.

Run the complete Node-hosted acceptance gate:

```text
bash scripts/hsm-agent-browser-gate.sh
```

The gate compiles `wasm32-unknown-unknown`, generates Node and browser glue,
drives a real Node `globalThis.fetch()` against a chunked local HTTP server,
and verifies early streaming, completion before EOF, fail-closed timeout,
cancellation, response bounds, request headers/body, and event ordering.
