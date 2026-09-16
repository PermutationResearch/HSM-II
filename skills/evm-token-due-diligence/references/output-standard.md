# Output standard

## Lead with the verdict

Answer the decision question directly and conditionally, with its time basis. Examples:

- “No current executable removal path found for the canonical position at block N; two side pools representing 18% of tested depth remain removable.”
- “Sellable at 1k/10k/100k units under the quoted state with 0.3%/2.1%/34% per-unit degradation; larger sizes not tested.”
- “Unknown because historical state before block N was unavailable from the providers used.”
- “NO-GO under the stated rug-resistance requirement; GO-WITH-CONDITIONS only under the narrower fixed-supply requirement.”

Never issue an unconditional safe, pass, or clean verdict. Do not imply a favorable review predicts returns.

## Rate surfaces separately

Rate `token_controls`, `canonical_lp_principal_custody`, `side_pool_removal_risk`, `sellability_exit_depth`, `current_concentration`, `historical_launch_integrity`, `admin_treasury_reward_custody`, `reward_accounting_liveness`, `utility_redemption_rights`, `external_dependencies`, and `development_disclosure`.

Each rating carries rating, severity, likelihood, confidence, coverage, time basis, and evidence IDs. Do not average a critical finding away with unrelated positive checks. The verdict inherits the worst material surface touched by the user’s requirement.

Then provide main reasons, strongest contrary evidence, unresolved questions and how to resolve them, evidence that would change the conclusion, and recommendations tied to observed deficiencies.

## Finding-to-evidence ledger

| Field | Required content |
|---|---|
| `id` | Stable `F-###` identifier |
| `proposition` | One exact, falsifiable sentence |
| `chain_id`, `address` | Exact subject |
| `pin_or_tx` | `pin:<chain>:<block>` for state or transaction hash for execution |
| `artifact` | Raw receipt, log, call, storage, quote, or other evidence path |
| `decoding_basis` | ABI/source and correspondence basis |
| `evidence_type` | proven, strongly-supported, inference, or unknown |
| `confidence` | high, medium, or low |
| `alternatives` | Other explanations considered |
| `coverage` | What the row does not establish |
| `stale_when` | Condition that invalidates it |

For discovery claims also record search universe, block ranges or pagination, inclusion rules, and materiality thresholds.

Every check gets `pass`, `finding`, `fail`, `unknown`, `skipped`, or `not-applicable`. A pass/finding/fail cites evidence; an unknown/skipped check explains why and what remains unknown. Only actual passes appear in `summary.passed`.

Formal reports render from the reconciled ledger. Visuals such as custody maps or depth curves cite finding IDs and do not introduce uncaptured research.
