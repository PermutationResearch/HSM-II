# hsm-agent-provider-http

Native HTTP model adapters for the provider-neutral HSM agent transport.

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

Construction performs no network or filesystem I/O. The first socket is
opened only when the accepted turn calls the selected model.
