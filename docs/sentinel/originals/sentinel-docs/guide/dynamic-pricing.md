# Dynamic Pricing

Sentinel's dynamic pricing engine translates trust scores into price multipliers. Trusted agents pay less. Risky agents pay more. The model is designed to be revenue-neutral across your user base.

## Price multipliers

| Trust tier | Score range | Multiplier range | Typical effect        |
| ---------- | ----------- | ---------------- | --------------------- |
| Trusted    | 80–100      | 0.40 – 0.85      | Up to 60% discount    |
| Standard   | 50–79       | 0.85 – 1.20      | Near-baseline pricing |
| Probation  | 20–49       | 1.20 – 2.50      | Premium surcharge     |
| Blocked    | 0–19        | —                | Request rejected      |

The exact multiplier within each range is computed by a **multi-armed bandit** (Thompson Sampling) that optimizes for revenue neutrality across your cohort in real time.

## Revenue neutrality

Sentinel guarantees that the weighted average `price_multiplier` across all requests in a rolling 24-hour window stays within ±3% of 1.0. If trusted traffic spikes, the bandit tightens discounts. If risky traffic spikes, it widens them.

This means you never subsidize abuse at the expense of overall revenue.

## Applying the multiplier

The `price_multiplier` is returned on every `/v1/score` response. Apply it to your unit economics:

```typescript
const { price_multiplier } = await sentinel.score({ user_id, ip, action });

const finalCost = baseCostPerToken * price_multiplier;
const finalPrice = basePrice * price_multiplier; // pass-through model
```

You can also use it asymmetrically: apply discounts to trusted users but absorb probation premiums yourself, using `price_multiplier` as a risk signal rather than a direct billing factor.

## Rate limits and throttling

Price multipliers pair with rate-limit adjustments:

| Trust tier | Rate-limit modifier   |
| ---------- | --------------------- |
| Trusted    | +220% (3.2× headroom) |
| Standard   | baseline              |
| Probation  | −60%                  |
| Blocked    | 0 (hard block)        |
