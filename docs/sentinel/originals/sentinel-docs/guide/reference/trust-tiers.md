# Trust Tiers

Trust tiers bucket the continuous 0–100 trust score into four enforcement zones.

## Tier definitions

| Tier        | Score range | Decision                  | Price multiplier | Rate-limit modifier |
| ----------- | ----------- | ------------------------- | ---------------- | ------------------- |
| `trusted`   | 80–100      | `pass`                    | 0.40 – 0.85      | +220%               |
| `standard`  | 50–79       | `pass`                    | 0.85 – 1.20      | baseline            |
| `probation` | 20–49       | `throttle` or `challenge` | 1.20 – 2.50      | −60%                |
| `blocked`   | 0–19        | `block`                   | —                | 0                   |

## Decision types

| Decision    | Behavior                                                   |
| ----------- | ---------------------------------------------------------- |
| `pass`      | Allow the request immediately                              |
| `throttle`  | Allow after a 1–5 second delay (returned in `throttle_ms`) |
| `challenge` | Return a CAPTCHA or proof-of-work challenge token          |
| `block`     | Reject: return HTTP 403                                    |

## Transitions

Entities move between tiers automatically as their trust score changes. There is no manual tier assignment: tier is always derived from the current score.

A score change triggers a tier transition if the score crosses a tier boundary. Transitions are applied immediately; the next `/score` call will reflect the new tier.

### Hysteresis

To prevent rapid oscillation at boundaries, a 5-point hysteresis band is applied:

- An entity at score 79 (`standard`) must drop to 74 before entering `probation`
- An entity at score 20 (`probation`) must reach 25 before leaving `probation`
