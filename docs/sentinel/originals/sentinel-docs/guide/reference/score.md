# POST /score

Score a request and receive a trust decision.

## Request

```
POST https://api.sentinel.ai/v1/score
Authorization: Bearer snk_live_...
Content-Type: application/json
```

### Body parameters

| Parameter   | Type   | Required    | Description                                          |
| ----------- | ------ | ----------- | ---------------------------------------------------- |
| `user_id`   | string | Recommended | Your system's user identifier                        |
| `ip`        | string | Recommended | Client IP address (IPv4 or IPv6)                     |
| `device_id` | string | Optional    | Device fingerprint                                   |
| `action`    | string | Required    | The API endpoint or action being requested           |
| `prompt`    | string | Optional    | The raw prompt text; enables prompt-level inspection |
| `metadata`  | object | Optional    | Arbitrary key-value pairs stored with the request    |

### Example

```json
{
  "user_id": "user_123",
  "ip": "192.0.2.1",
  "action": "/v1/generate",
  "prompt": "Summarize this document for me."
}
```

## Response

```json
{
  "request_id": "req_8f50c3a1",
  "trust_score": 83,
  "trust_tier": "standard",
  "decision": "pass",
  "price_multiplier": 0.92,
  "rate_limit_modifier": 1.0,
  "latency_ms": 21,
  "scored_at": "2026-05-04T16:28:05Z"
}
```

### Response fields

| Field                 | Type    | Description                                             |
| --------------------- | ------- | ------------------------------------------------------- |
| `request_id`          | string  | Unique request identifier; use this in `/outcome` calls |
| `trust_score`         | integer | 0–100 trust score for the entity                        |
| `trust_tier`          | string  | `trusted` \| `standard` \| `probation` \| `blocked`     |
| `decision`            | string  | `pass` \| `throttle` \| `challenge` \| `block`          |
| `price_multiplier`    | float   | Apply to your unit cost (1.0 = no change)               |
| `rate_limit_modifier` | float   | Rate-limit headroom relative to your plan baseline      |
| `latency_ms`          | integer | Sentinel processing time in milliseconds                |
| `scored_at`           | string  | ISO 8601 timestamp                                      |
