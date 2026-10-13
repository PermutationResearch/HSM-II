# Meme Board: data and visual evidence

Inspected 2026-09-28. The user identified AlloIQReplica as [THELMA Trade OS](https://www.thelmafinance.com/trade-os). The public route is `/trade-os`; `/tradeos` returns 404.

## What THELMA actually exposes

- The [public model-targets snapshot](https://www.thelmafinance.com/data/model-targets.json) contains 64 public-equity rows, dated **2026-09-17**. It includes `verdict`, `constraints`, `constraint_severity`, `company_score`, `evidence_score`, `score_components`, `flow_context`, and source-freshness information. The snapshot is 11 days old on inspection, and its equity verdicts do not apply to meme tokens.
- The public Trade OS shows a decision stack, a signal map whose bubble size represents independent signal families, and an Audit view with per-source status, freshness impact, and blocking state. Its Flow Intelligence view is Pro-gated. The gated view was not inspected or used.
- The transferable pattern is **explainable ranking plus a separate eligibility gate**: show what moved, why it ranked, what data is missing, and what makes it unsafe to rank. Do not copy THELMA equity scores, portfolio targets, forecast returns, or inaccessible Pro data into the meme board.

## What this app can measure now

| Question | Available input | Display rule |
| --- | --- | --- |
| Up in 24h | `change24`, `liquidity`, `flags` from the public rhtrenches token list | Reported price move only, with provider attribution; require a recently fetched list, at least $50k reported liquidity, and no warning for the clean movers lane. Fetch freshness does not establish the quote's own timestamp. |
| Most bought / sold | Timestamped tape rows with `side`, `usd`, `token`, and wallet identity | Aggregate a retained 30-minute sample, exclude rows the source labels as non-trades, and show unique actors and priced-row coverage. |
| Flow potential | Net observed buy flow, unique buyers, buy activity, provider liquidity and warnings | Relative **heuristic**, never a probability or return forecast. Require two buyers, complete USD pricing, at least $50k reported liquidity, and no warning. |
| Check first | Provider warning labels and reported pool liquidity | Show the exact reason. These are source assessments, not independently verified contract-risk findings. |

The live `/api/reference-tape` response carries up to 500 retained rows and a 60-token provider list. The local chain feed is sampled rather than exhaustive; this session's history database is disabled because its load timed out. The interface therefore distinguishes retained activity from complete chain flow and leaves unavailable metrics blank.

## Next measurements worth adding

1. **Flow acceleration:** compare unique buyers and net flow in 5m versus the previous 25m. Persist point-in-time observations first; the current 500-row window cannot establish a complete baseline.
2. **Tradability:** estimate price impact at $100 and $1,000 from verified pool state, pool fee, and route. Display unavailable if the pool or fee cannot be verified. Reported liquidity alone is a coarse gate.
3. **Exit pressure:** show unique sellers, sell-to-buy USD ratio, and repeat-wallet concentration. Separate verified swaps from provider classifications.
4. **Risk evidence:** verify pool drain, token transfer restrictions, owner privileges, holder concentration, and liquidity changes from chain evidence. Keep provider honeypot labels attributed until independently checked.
5. **Outcome calibration:** save each point-in-time candidate set and later price path to measure how often a rank was followed by a gain, loss, or liquidity collapse. Until then, “potential” remains a flow heuristic.

The board uses four headline measures, a token research queue, and five short ranked lanes. The queue puts recent clean tracked buying beside the provider's 24h price move and pool liquidity, with buyer breadth and a plain-language screen status. Price movers with no observed recent buying are labeled as such. This avoids treating a trade's timestamp as a token discovery signal. Each rank has its own time window, source, eligibility rule, and explicit empty state.
