# hsm-agent-provider-http

Host-selectable HTTP model adapters for the provider-neutral HSM agent
transport.

The crate exposes four paths behind the same `Model` contract:

- `OpenAiCompatibleModel` for OpenAI, OpenRouter, and compatible gateways;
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
JavaScript; a future `wasi:http` or explicit host-import adapter is a separate
profile.

Hosted WASM is intentionally not the canonical standalone distribution: it
requires a JavaScript runtime. The no-runtime native `hsm_agent` artifact keeps
`native-http`; the Fetch profile exists for embeddings that already own a JS
host. A full browser agent shell still requires the kernel's runtime/spawn seam
to support browser-local execution; this crate only removes HTTP/TLS from the
WASM provider path.

Construction performs no network or filesystem I/O. The first socket is
opened only when the accepted turn calls the selected model.
