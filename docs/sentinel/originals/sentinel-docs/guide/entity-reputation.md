# Entity Reputation

An entity is a persistent identity tracked by Sentinel. Reputation follows the entity, not the API key, not the session, so behavioral history compounds over time.

## Entity types

| Type   | Identifier         | Notes                                         |
| ------ | ------------------ | --------------------------------------------- |
| User   | `user_id`          | Strongest signal, unique per your system      |
| Device | Device fingerprint | Derived from headers; survives session resets |
| IP     | IP address         | Weakest signal; shared among NAT groups       |

Sentinel fuses all three into a single entity graph. When a new `user_id` is seen, it is linked to any matching device or IP entities and inherits a weighted blend of their histories.

## Linking entities

Pass as many identifiers as you have:

```json
{
  "user_id": "user_123",
  "ip": "192.0.2.1",
  "device_id": "dv_abc123",
  "action": "/v1/generate"
}
```

The more identifiers you provide, the richer the entity graph and the more accurate the score.

## Reading entity history

```bash
curl https://api.sentinel.ai/v1/entity/user_123 \
  --header 'Authorization: Bearer YOUR_KEY'
```

```json
{
  "entity_id": "user_123",
  "trust_score": 83,
  "trust_tier": "standard",
  "first_seen": "2026-01-15T09:00:00Z",
  "last_seen": "2026-05-04T16:28:00Z",
  "request_count": 14820,
  "abuse_events": 3,
  "success_events": 14817,
  "linked_entities": ["ip_192.0.2.1", "dv_abc123"]
}
```

## Probation and recovery

An entity enters probation when its trust score drops below 20. Recovery requires:

1. Five consecutive clean passes (`outcome: success`) within 24 hours
2. No new abuse events during the recovery window
3. Score must reach ≥ 25 to exit probation (automatic once conditions are met)

You can query probation status directly:

```bash
curl https://api.sentinel.ai/v1/entity/user_123/probation \
  --header 'Authorization: Bearer YOUR_KEY'
```
