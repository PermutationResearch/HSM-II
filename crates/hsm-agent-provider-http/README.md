# hsm-agent-provider-http

Host-selectable HTTP model adapters for the provider-neutral HSM agent
transport.

The crate exposes five paths behind the same `Model` contract:

- `OpenAiCompatibleModel` for OpenAI, OpenRouter, and compatible gateways;
- `OpenAiResponsesModel` for OpenAI Responses API models such as GPT-6 Astra;
- `AnthropicModel` for the Anthropic Messages wire format;
- `LocalHttpModel` for keyless llama-server, vLLM, LM Studio, and compatible local servers;
- `GenericHttpModel<C>` for an embedder-supplied bounded JSON codec.

One shared HTTP module owns redirect refusal, request/response limits,
credential headers, idempotency keys, optional evidence journaling, and
fail-closed boundary classification. Codecs only encode and decode wire
formats. Retry authority and ambiguous-outcome reconciliation remain in
`hsm-agent-transport`.

The shared module sits above one small `StreamingHttpTransport` seam:

- `native-http` (default) uses Reqwest and the platform HTTP/TLS stack;
- `js-fetch` on `wasm32-unknown-unknown` uses `globalThis.fetch()` and the
  host's DNS, sockets, pooling, TLS, timeout, and streaming implementation;
- `wasi-http` on `wasm32-wasip2` uses the standard WASI 0.2
  `wasi:http/outgoing-handler` capability supplied by the component host;
- custom embedders may inject another adapter without changing provider
  codecs or recovery policy.

Build the hosted-WASM path with:

```text
cargo check -p hsm-agent-provider-http \
  --target wasm32-unknown-unknown \
  --no-default-features \
  --features js-fetch
```

The Fetch adapter works in browsers and modern Node runtimes that provide
`fetch`, `AbortController`, `ReadableStream`, `setTimeout`, and `clearTimeout`.
It sets `redirect: "error"` and `credentials: "omit"`, streams body chunks,
aborts on timeout or dropped response bodies, and classifies every failure
after invoking Fetch as ambiguous. It never blindly declares a browser CORS,
DNS, or TLS failure pre-dispatch.

Direct browser calls can expose provider credentials to page code and are
subject to provider CORS policy. Untrusted clients should call a
capability-scoped host proxy instead. WASI does not inherently provide
JavaScript; it is a separate profile:

```text
cargo build -p hsm-agent-provider-http \
  --example wasi_http_probe \
  --target wasm32-wasip2 \
  --no-default-features \
  --features wasi-http
```

The WASI adapter imports no socket or TLS library. Its host owns networking
and policy; `RequestOptions` carries connect, first-byte, and between-byte
timeouts. Run `bash scripts/hsm-agent-wasi-http-gate.sh` to exercise a real
chunked request through Wasmtime and verify dependency isolation.

Hosted WASM is intentionally not the canonical standalone distribution: it
requires a JavaScript runtime. The no-runtime native `hsm_agent` artifact keeps
`native-http`; the Fetch profile exists for embeddings that already own a JS
host. The complete Promise shell lives in `hsm-agent-web`; this crate remains
the shared provider/HTTP layer beneath native, browser/Node, and WASI hosts.

Construction performs no network or filesystem I/O. The first socket is
opened only when the accepted turn calls the selected model.

## GPT-6 Astra

GPT-6 Astra uses the Responses API adapter rather than the legacy Chat
Completions adapter. Configure it explicitly so the request includes a
non-`none` reasoning effort and does not send unsupported sampling controls:

```rust
let config = OpenAiResponsesConfig::new(
    "https://api.openai.com/v1",
    "gpt-6-astra",
    Duration::from_secs(120),
)
.with_api_key(Some(api_key))
.with_reasoning_effort("high");
let model = OpenAiResponsesModel::new(config)?;
```

Keep existing `OpenAiCompatibleModel` callers on Chat Completions until their
provider explicitly supports the Responses wire format. The Astra adapter
maps developer/user/assistant history, function tools, function-call output,
streamed text, streamed tool arguments, and token usage into the shared agent
transport types.
