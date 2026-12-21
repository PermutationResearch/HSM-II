# Native reputation consumer contract

This describes what the Company OS typed adapter consumes. The standalone reputation-api server source and live behavior still need verification.

`GET /api/sentinel/reputation?query=<stable-subject>` with server-side `x-api-key` authentication.

The success body contains:

| Field            | Contract                                                                                         |
| ---------------- | ------------------------------------------------------------------------------------------------ |
| `combinedScore`  | Finite number from -100 to 100; native score, not a probability                                  |
| `confidence`     | Finite number from 0 to 1                                                                        |
| `evidenceStatus` | `cold_start`, `thin_file`, `developing`, or `established`                                        |
| `reasonCodes`    | Array of explanation codes; the adapter currently allows omission and defaults to an empty array |
| `modelVersion`   | String identifying the scoring model                                                             |

Do not substitute `/v1/score`, bearer authentication, `0..100` scores, pricing multipliers, or normalized `0..1` scores.

The adapter adds `available`, `subject`, `source`, `error`, and `wouldRoute` to the internal `company_os.reputation_decision.v1` envelope. These fields are distinct from the external success body.

Stable subject formats include `company:<company-id>:agent:<agent-id>`, `tool:<publisher>:<tool>:<version>`, `connector:<id>`, and `domain:<normalized-domain>`. Avoid prompts, task titles, parameters, or secrets in identities. Version tool identities deliberately so history does not silently transfer to changed implementations.

See [routing](trust-tiers.md) and [errors](errors.md).
