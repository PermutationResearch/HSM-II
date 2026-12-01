# Advisory review routes

The native Company OS adapter combines score, confidence, and evidence maturity. These are observation recommendations, not customer pricing tiers or an authorization grant. Rules are evaluated in order:

| Condition                                   | Advisory route |
| ------------------------------------------- | -------------- |
| Unavailable or invalid reputation evidence  | `unavailable`  |
| `cold_start` or `thin_file`                 | `review`       |
| Established, score ≤ -60, confidence ≥ 0.80 | `block`        |
| Remaining subjects with score ≤ -25         | `approval`     |
| Established, score ≥ 20, confidence ≥ 0.60  | `normal`       |
| All remaining valid observations            | `review`       |

Observation mode is the starting point. Any approval enforcement must be explicitly enabled after pilot evaluation; existing authorization remains authoritative. Unavailable evidence is visibly unavailable and must not appear as a positive trust decision.
