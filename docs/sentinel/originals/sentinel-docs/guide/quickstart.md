# Quickstart

Get a trust score back in under 5 minutes.

## 1. Get an API key

Sign in at [sentinel.ai](https://sentinel.ai) and create an API key from your dashboard. Keys are scoped; use a `score:read` key for read-only scoring calls.

## 2. Make your first score request

```bash
curl --request POST \
  --url https://api.sentinel.ai/v1/score \
  --header 'Authorization: Bearer YOUR_KEY' \
  --header 'Content-Type: application/json' \
  --data '{
    "user_id": "user_123",
    "ip": "192.0.2.1",
    "action": "/v1/generate"
  }'
```

### Response

```json
{
  "request_id": "req_8f50c3a1",
  "trust_score": 83,
  "trust_tier": "standard",
  "decision": "pass",
  "price_multiplier": 0.92,
  "latency_ms": 21
}
```

## 3. Act on the decision

Use the `decision` field to gate your AI calls:

```typescript
const { decision, price_multiplier, trust_score } = await sentinel.score({
  user_id: session.userId,
  ip: request.ip,
  action: "/v1/generate",
});

if (decision === "block") {
  return res.status(403).json({ error: "Access denied." });
}

if (decision === "throttle") {
  await sleep(2000); // enforce rate limiting
}

// Apply dynamic pricing
const finalPrice = basePrice * price_multiplier;
```

## 4. Report outcomes

Close the feedback loop so Sentinel can update the agent's reputation:

```bash
curl --request POST \
  --url https://api.sentinel.ai/v1/outcome \
  --header 'Authorization: Bearer YOUR_KEY' \
  --header 'Content-Type: application/json' \
  --data '{
    "request_id": "req_8f50c3a1",
    "outcome": "success"
  }'
```

Outcomes accepted: `success`, `abuse`, `chargeback`, `timeout`.

## Next steps

- [Authentication](/guide/authentication): key scopes and rotation
- [Trust scores explained](/guide/trust-scores): how the 0–100 score is computed
- [Score endpoint reference](/guide/reference/score): full parameter list
