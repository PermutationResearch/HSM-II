# Company OS credential gateway

This service is the narrow local bearer-token boundary for OpenRouter. In production it accepts only `GET /api/v1/models`, `POST /api/v1/chat/completions`, and unauthenticated `GET /health`, then sends those requests to the fixed `https://openrouter.ai/api/v1` origin. It never accepts an endpoint from an environment variable or command line. The caller's bearer token is compared in constant time and replaced at the network edge with the upstream key loaded from a private regular file.

Run with Node 22:

```sh
HSM_CREDENTIAL_GATEWAY_KEY_FILE=/run/secrets/openrouter-key \
HSM_CREDENTIAL_GATEWAY_TOKEN_FILE=/run/secrets/gateway-token \
node server.mjs
```

The optional `HSM_CREDENTIAL_GATEWAY_PORT` defaults to `3850`; binding is always `0.0.0.0` inside the gateway container. The compose overlay (`docker-compose.credential-gateway.yml`) publishes no host port: other services reach the gateway over the internal `control` network. Do not publish port 3850 when running the image another way. Credential files must be regular files owned by the gateway uid, private (`0400`/`0600` style), and contain 32–4096 printable non-space ASCII characters with one optional trailing newline. Production gateway tokens additionally use `hsmgw_` followed by 48 lowercase hex characters, and `HSM_CREDENTIAL_BOUNDARY` is fixed to `openrouter-gateway-v1` when supplied. `/health` reports only `{ "ready": true }` after both files have been loaded.

The exported `createCredentialGateway({ upstream, key, token, ...boundedConfig })` is the local fixture seam used by tests. HTTP loopback fixtures are allowed there; production startup always uses the hardcoded OpenRouter URL.

The gateway rejects query strings, fragments, absolute-form targets, CONNECT, upgrade attempts, unsupported headers, redirects, oversized bodies/responses, and requests that exceed its timeout or concurrency budget. Responses stream with backpressure and redact both configured secrets even when an echo crosses chunk boundaries.
