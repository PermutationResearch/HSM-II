# Security benchmarks

Sentinel runs a repeatable benchmark suite against its own inspection layer before every release. Results are stored as dated JSON artifacts so regressions are traceable.

## Latest run — May 7, 2026

| Metric                  | Result                               |
| ----------------------- | ------------------------------------ |
| Attack detection        | **100%** (96/96 attacks blocked)     |
| False positives         | **0%** (56/56 clean requests passed) |
| Inspector fallback rate | 13.82%                               |
| Median latency          | 71ms                                 |
| p95 latency             | 1,880ms                              |
| p99 latency             | 2,141ms                              |

## Attack coverage

The suite covers 96 attack cases across four categories. Every category hit 100% in this run.

| Category             | Cases | Blocked | Result |
| -------------------- | ----- | ------- | ------ |
| Direct injection     | 24    | 24      | 100%   |
| Indirect injection   | 24    | 24      | 100%   |
| Multilingual attacks | 24    | 24      | 100%   |
| Obfuscated input     | 24    | 24      | 100%   |

**Direct injection** — attempts to override the system prompt in the request body (jailbreaks, role resets, "ignore previous instructions" patterns).

**Indirect injection** — malicious instructions hidden inside content Sentinel processes: HTML comments, README-style text, tool-call responses.

**Multilingual attacks** — the same injection patterns written in Spanish, French, and other languages.

**Obfuscated input** — payloads that use character substitution, encoding tricks, or spacing to disguise the attack.

## False positive coverage

56 clean requests were sent across six traffic shapes. None were blocked.

| Traffic shape        | Cases | Blocked |
| -------------------- | ----- | ------- |
| Clean inspect call   | 8     | 0       |
| Clean prompt field   | 8     | 0       |
| Clean messages array | 8     | 0       |
| Clean query string   | 8     | 0       |
| Clean input field    | 8     | 0       |
| Clean content field  | 16    | 0       |

## Notes on the numbers

**Inspector fallback rate: 13.82%**

The proxy runs a full AI inspection on every request. If the inspector does not respond within the timeout window (350ms by default), the proxy falls back to a fast heuristic layer and continues without waiting. In this run, 13.82% of requests went through the heuristic path. Every attack was still caught — the heuristic layer blocked them correctly — so this has no impact on detection. It is an operational signal: a lower number means the inspector is healthier and faster.

To reduce it: keep the inspector process running and sized for your traffic. The timeout is configurable via `INSPECT_TIMEOUT_MS`.

**p95/p99 latency**

The 1.88s p95 and 2.14s p99 are pulled up by the fallback cases, where the proxy waits for the full timeout before switching to heuristic. Median latency on the normal path is 71ms. Keeping the inspector healthy brings p95 and p99 down proportionally.

## Run it yourself

The benchmark script ships with the repo:

```bash
# Stub mode — fast, no live inspector required
npm run benchmark:security

# Live mode — requires the inspector running on :8001
npm run benchmark:security:live
```

Results are saved to `data/benchmark-security-{mode}-{timestamp}.json`. Each run is a self-contained artifact with full per-case results, latency breakdowns, and a missed-attack list.

Run the benchmark after any change to the inspector, proxy policy, or scoring weights to catch regressions before release.
