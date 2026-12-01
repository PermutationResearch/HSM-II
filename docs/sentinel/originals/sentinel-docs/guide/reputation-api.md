# Reputation API

The Reputation API is the core scoring interface. Every call ingests a set of behavioral signals, runs them through the Trust Layer, and returns a decision in under 70ms.

## Signal ingestion

The scoring model fuses signals across three categories:

### Request-time signals

- Prompt content (injection, jailbreak, PII patterns via DeBERTa + PromptGuard 2)
- IP geolocation and ASN reputation
- User-agent fingerprint
- Request rate and temporal patterns

### Entity history

- Session-level behavior across the current and past 30 days
- Outcome feedback (abuse reports, chargebacks, successes)
- Trust tier trajectory (improving vs. declining)

### Network consensus

- Cross-customer abuse signal sharing (anonymized)
- On-chain ERC-8004 reputation from the Sentinel network
- Peer reputation of associated entities (linked IPs, device clusters)

## Scoring model

Signals are fused via a two-stage model:

1. **Fast path** (< 10ms): heuristic rules on IP, rate, and fingerprint. Catches the bottom 5% of bad actors immediately.
2. **ML path** (10–70ms): transformer-based risk model over prompt content + entity history. Produces the final 0–100 trust score.

The two scores are merged with a weighted floor: if either path returns a critical risk signal, the final score is capped at 20.

## Trust score semantics

| Score  | Meaning                                                      |
| ------ | ------------------------------------------------------------ |
| 80–100 | Trusted: eligible for price discounts and higher rate limits |
| 50–79  | Standard: default access, no modifications                   |
| 20–49  | Probation: throttled, challenged, price premium applied      |
| 0–19   | Blocked: request rejected, outcome recorded                  |

## Decay model

Trust scores decay over time using two lanes:

- **Slow decay**: score drifts toward 50 at 0.5 points/day when no requests are made
- **Fast decay**: every abuse event immediately drops the score by 15–30 points depending on severity

Recovery from probation requires five consecutive clean passes (`outcome: success`) within a 24-hour window.
