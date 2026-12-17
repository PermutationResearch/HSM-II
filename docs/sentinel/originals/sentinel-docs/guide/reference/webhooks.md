# Webhooks

Sentinel can push real-time events to your infrastructure via webhooks.

## Registering an endpoint

```bash
curl --request POST \
  --url https://api.sentinel.ai/v1/webhooks \
  --header 'Authorization: Bearer YOUR_KEY' \
  --data '{
    "url": "https://your-app.com/hooks/sentinel",
    "events": ["entity.tier_changed", "entity.blocked", "score.high_risk"]
  }'
```

## Events

| Event                 | When it fires                       |
| --------------------- | ----------------------------------- |
| `score.high_risk`     | A request scores below 30           |
| `entity.tier_changed` | An entity moves between trust tiers |
| `entity.blocked`      | An entity enters the `blocked` tier |
| `entity.recovered`    | An entity exits probation           |
| `outcome.abuse`       | An abuse outcome is reported        |

## Payload

```json
{
  "event": "entity.tier_changed",
  "entity_id": "user_123",
  "previous_tier": "standard",
  "current_tier": "probation",
  "trust_score": 44,
  "occurred_at": "2026-05-04T16:30:00Z"
}
```

## Verification

Every webhook delivery includes a `Sentinel-Signature` header:

```
Sentinel-Signature: t=1746400000,v1=abc123...
```

Verify it using your webhook secret:

```typescript
import crypto from "crypto";

function verify(payload: string, header: string, secret: string): boolean {
  const [ts, sig] = header.split(",");
  const timestamp = ts.replace("t=", "");
  const expected = crypto
    .createHmac("sha256", secret)
    .update(`${timestamp}.${payload}`)
    .digest("hex");
  return `v1=${expected}` === sig;
}
```

## Retry policy

Failed deliveries (non-2xx or timeout) are retried with exponential backoff: 10s, 30s, 2m, 10m, 1h. After 5 failures the endpoint is marked `degraded` and you receive a dashboard alert.
