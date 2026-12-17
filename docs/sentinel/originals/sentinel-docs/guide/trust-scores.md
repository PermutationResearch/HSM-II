# Trust Scores

A trust score is a 0–100 integer that represents the current behavioral reputation of an entity (a user, device, or IP). It is computed fresh on every request and stored on-chain via ERC-8004.

## Dimensions

Trust scores are multi-dimensional. The scalar 0–100 is a weighted composite of three sub-scores:

| Dimension      | Weight | What it measures                                                       |
| -------------- | ------ | ---------------------------------------------------------------------- |
| **Honesty**    | 40%    | Prompt intent, absence of injection/jailbreak patterns, factual claims |
| **Capability** | 30%    | Task success rate, completion quality signals, error rates             |
| **Compliance** | 30%    | PII handling, ToS adherence, regulatory signal compliance              |

Each dimension decays and recovers independently. An entity can have high honesty and low compliance simultaneously.

## On-chain reputation (ERC-8004)

Sentinel publishes reputation hashes to the ERC-8004 contract on a 5-minute cadence. This enables:

- **Portability**: entities carry reputation across providers that support ERC-8004
- **Auditability**: score history is publicly verifiable without exposing raw data
- **Network consensus**: cross-provider abuse signals propagate automatically

The on-chain record stores a Merkle root of `(entity_hash, dimension_scores, timestamp)`. Raw scores are never published.

## Reading the score

The `/v1/score` endpoint returns the current trust score as part of every decision response. You can also fetch the score independently:

```bash
curl https://api.sentinel.ai/v1/entity/user_123/score \
  --header 'Authorization: Bearer YOUR_KEY'
```

```json
{
  "entity_id": "user_123",
  "trust_score": 83,
  "trust_tier": "standard",
  "dimensions": {
    "honesty": 91,
    "capability": 78,
    "compliance": 75
  },
  "updated_at": "2026-05-04T16:30:00Z"
}
```
