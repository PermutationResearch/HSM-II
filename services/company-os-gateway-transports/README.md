# Company OS Gateway Transports

This service is the byte-transport layer for the governed Company OS gateway.
It verifies platform-native webhook signatures, normalizes inbound messages,
and submits them to Company OS. Its outbox worker claims policy-approved rows,
sends them through the real platform HTTP APIs, then records delivery or
failure through the gateway receipt lifecycle.

Supported transports:

- Telegram webhook secret token and Bot API `sendMessage`
- Slack Events API HMAC verification and `chat.postMessage`
- Discord Ed25519 interactions and channel message REST delivery
- Discord Gateway-intents `MESSAGE_CREATE` ingress with heartbeat, reconnect,
  and session resume

Create a mode-`0600` bindings file. Secrets are deliberately not accepted on
the command line:

```json
[
  {
    "companyId": "00000000-0000-0000-0000-000000000001",
    "platform": "telegram",
    "workspaceId": "company-bot",
    "botToken": "...",
    "webhookSecret": "..."
  },
  {
    "companyId": "00000000-0000-0000-0000-000000000001",
    "platform": "slack",
    "botToken": "xoxb-...",
    "signingSecret": "..."
  },
  {
    "companyId": "00000000-0000-0000-0000-000000000001",
    "platform": "discord",
    "botToken": "...",
    "publicKey": "64-hex-character-ed25519-public-key"
  }
]
```

Run:

```bash
chmod 600 /path/to/gateway-bindings.json
HSM_GATEWAY_BINDINGS_FILE=/path/to/gateway-bindings.json \
HSM_COMPANY_API_BEARER_TOKEN=... \
HSM_PRINCIPAL_TOKEN=... \
npm --prefix services/company-os-gateway-transports start
```

Webhook URLs are
`/webhooks/<company-id>/telegram`, `/webhooks/<company-id>/slack`, and
`/webhooks/<company-id>/discord`. Expose only those routes through TLS. Outbound
delivery remains disabled until the corresponding Company OS connector policy
contains `{"outbound_enabled": true}`.

Discord bindings start both the signed interactions endpoint and the Gateway
client by default. Set `discordGatewayEnabled` to `false` only when another
governed bridge owns normal message ingress. The Discord application must
enable the Message Content privileged intent to provide message text.
