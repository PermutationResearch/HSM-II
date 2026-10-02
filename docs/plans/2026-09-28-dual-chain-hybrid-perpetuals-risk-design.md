# Dual-Chain Hybrid Perpetuals: Economic and Risk Design

**Status:** Research design draft. Not ready for testnet or trader use. No contracts, oracle adapters, collateral custody, liquidation executors, or market parameters are implemented.

## Objective

Design a perpetual market that uses a signed-order CLOB as the primary execution venue and a pool-backed AMM for residual flow. The economic core should reduce persistent long/short skew, pay LPs for residual directional risk, and stop accepting risk when collateral or oracle conditions deteriorate.

The venue research recommends Solana/Anchor as the first launch target for an independent crypto-linear perpetual. A chain-neutral reference model should define the economics first; a Foundry prototype can be used for math parity, but choosing EVM for a quick prototype does not choose the launch venue. Robinhood Chain is a separate later target for a product specifically tied to its tokenized-equity/RWA ecosystem. See the [venue and liquidity research note](../research/2026-09-28-perps-venue-and-liquidity-path.md).

Circular.fi is outside this design: the supplied description identifies it as an arbitrage, MEV, transaction-landing, and market-data platform, not a perpetual market implementation.

## Venue and liquidity decision

**Recommended v1 venue:** Solana, for one independent crypto-linear market at a time. This is a launch-target recommendation, not a claim that this project already has liquidity. The contract should own its position, margin, funding, skew-fee, oracle, and risk accounting; the order-book and AMM backstop must settle into that accounting. Do not assume Drift, Velocity, Jupiter, Phoenix, or another venue exposes its order book or LP assets as generic liquidity for this contract.

**Liquidity path:**

1. Obtain committed two-sided quotes from independent market makers for the project's own CLOB/JIT order interface. Record maker limits, quoting hours, hedge venue and failure behavior.
2. Obtain a separately committed, capped LP reserve for the project's own AMM backstop. Keep its amount unset until market-specific stress modeling establishes a risk budget; do not treat another protocol's TVL, open interest, rewards program, or recent volume as available capital.
3. Before opening user risk, measure time-stamped bid/ask spreads and executable depth at defined trade sizes, including oracle-failure, volatility, and maker-withdrawal scenarios. Opening risk stays disabled if either maker coverage or the pool's real-asset reserve falls below its approved gate.
4. Start with one market and isolated margin. Add markets only after the first market's order-book depth, pool coverage, funding behavior, and liquidation path meet the evaluation gates in this document.

Robinhood Chain is live and permissionless, but requires a Solidity/EVM port and its own oracle, collateral, and liquidity qualification. The documented Lighter maker program and public pools serve Lighter's own venue; they do not fund or quote this contract. Consider Robinhood Chain later for tokenized-equity/RWA perps only after feed coverage, asset/collateral access, partner eligibility, and project-specific market-maker depth are confirmed. Do not share margin or assume bridged liquidity across the two deployments. Current source-backed details and evidence limits are in the linked research note.

## Design boundaries

- The CLOB matches opposing orders first. Only unmatched residual quantity reaches the AMM backstop.
- The AMM trades against LP capital and therefore needs explicit net-exposure and loss-coverage limits. Virtual reserves alone do not provide solvency.
- Funding, skew impact, and borrow/utilization fees are separate accounting streams. Their sign conventions and recipients must not be conflated.
- Net open-interest skew, accrued trader fee debt, and the LP risk reserve are different quantities. The AMM pricing potential is not any of those balances.
- The PvpAMM paper is a research reference, not a formula copied by this draft. The supplied material does not include its equations, so the proposed quadratic skew potential below is an original candidate to evaluate.
- All market parameters are per-market governance configuration with hard bounds. This document does not select launch values.
- Senior/junior LP tranches, external hedging, protocol-owned liquidity, and automatic deleveraging are later risk-transfer mechanisms. They are not assumptions that make the first pool solvent.

## Shared economic state and units

For one market, define:

| Symbol | Meaning |
|---|---|
| `L` | Aggregate open long notional, marked in the collateral quote currency |
| `S` | Aggregate open short notional, marked in the same currency |
| `D = L - S` | Signed net open-interest skew; positive means long-heavy |
| `T = L + S` | Total open interest |
| `rho = abs(D) / T` | Normalized skew in `[0, 1]`, defined as zero when `T = 0` |
| `C` | LP risk capital available to support this market, after protocol reserves |
| `P` | Current robust oracle/index price |
| `q` | Trade notional at the oracle price |

Use a single fixed-point scale and explicit rounding rules in the reference implementation. Round charges against the trader and in favor of the pool; round payouts down. Reject zero denominators, out-of-range parameters, overflow, and timestamps older than the last accrual point.

Open interest must be updated on position increases and decreases, not inferred from collateral deposits or order count. A matched opening long/short CLOB fill raises `L` and `S` by the same amount and leaves `D` unchanged; a residual AMM fill changes one side and therefore changes `D`.

## Futures instrument abstraction

The first supported instrument should be a **linear, quote-collateralized perpetual**. “Perpetual” means it has no expiry or automatic roll; funding and oracle/index convergence replace expiry settlement. Do not imply that the same accounting is already valid for inverse, quanto, dated, or cross-margined futures.

Define one chain-neutral `InstrumentSpec` per market:

| Field | Meaning |
|---|---|
| `instrument_id` | Stable market identity shared by clients and indexers |
| `kind` | `LinearPerpetual` for v1 |
| `underlying_id` | Canonical underlying/market identifier |
| `base_asset`, `quote_asset`, `collateral_asset` | Asset identities; v1 requires quote-denominated PnL and collateral |
| `contract_multiplier` | Base units per contract, with an explicit fixed-point scale |
| `price_decimals`, `size_decimals`, `collateral_decimals` | Conversion scales for the instrument and chain token |
| `tick_size`, `min_order_size`, `max_leverage` | Validated market constraints; values are unset until risk review |
| `margin_mode` | `Isolated` for v1; cross margin is deferred |

For signed side `s` (`+1` long, `-1` short), contract quantity `q_contracts`, multiplier `m` in base units per contract, entry `P_entry`, and mark `P_mark`, the linear unrealized PnL is:

```text
notional = abs(q_contracts) * m * P_mark
unrealized_pnl = s * abs(q_contracts) * m * (P_mark - P_entry)
```

The position ledger owns quantity, average entry, collateral, realized PnL, funding checkpoint/debt, skew-fee checkpoint/debt, and liquidation state. The instrument adapter owns unit conversion and the PnL rule. Market risk code consumes normalized notionals and must not embed EVM token decimals or Solana account layouts.

## Oracle abstraction

Keep the external index observation distinct from the internal execution mark. A normalized `OracleSnapshot` should carry:

| Field | Meaning |
|---|---|
| `instrument_id` | Market identity the observation is valid for |
| `index_price` and `price_scale` | Quote currency per base unit, normalized to the instrument scale |
| `confidence` and `confidence_scale` | Provider uncertainty in a declared unit |
| `publish_time` | Source time, normalized to UTC seconds |
| `source_id` and `source_sequence` | Provenance and replay/ordering check |
| `status` | `Healthy`, `Stale`, `Divergent`, or `Invalid` |

The internal `MarkSnapshot` combines the accepted index with a bounded CLOB/impact TWAP according to an explicit mark policy. Funding premium and liquidation checks consume named snapshots; they must not silently use an arbitrary last trade as the index.

The chain-specific adapter validates feed ownership, market mapping, source timestamp/slot, confidence format, and monotonic update rules, then emits the common snapshot. A separate policy applies per-market maximum age, confidence, source quorum, and cross-source deviation bounds. For v1, use a configured primary plus an independent deviation guard when available; do not average feeds with incompatible update semantics. Thresholds and source identities are not selected in this design.

`lastGood` may be retained for display and recovery diagnostics. It is not an executable fallback for opening, marking a liquidation, or settling a trade. Invalid or divergent data moves the market to `OracleGuarded`; recovery requires fresh valid observations and an explicit transition back to `Active` or `ReduceOnly`.

## Skew exposure, debt, and reserve accounting

“Skew debt” is ambiguous, so this design uses **`SkewFeeDebt`** only for an accrued, nonnegative fee owed by a trader whose position increases or carries dominant-side exposure. It is not net open-interest skew, not a funding credit, and not the LP pool's contingent loss. The economic model must keep three separate records:

1. **`NetSkewExposure`** is `D = L - S`; it is a risk input, not a debt or a collectible asset.
2. **`SkewFeeDebt`** is a position-level liability for the dominant-side utilization fee. Maintain cumulative per-side `skewFeeIndex` values, advancing only the currently charged side's index. At settlement, add `position_notional * (current_side_index - position_checkpoint)` to the position's debt, then advance its checkpoint. Accrue old debt before changing size, closing, liquidating, or transferring a position. Collect it from collateral/realized proceeds into the configured LP risk reserve. If collateral cannot cover it, apply margin and liquidation rules; record any residual as bad debt and trigger recovery controls. Never erase the unpaid amount or count it as pool equity.
3. **`SkewRiskRequirement`** is the pool's required real-asset reserve under configured stress scenarios. It is computed from open interest, volatility, oracle stress, and liquidity assumptions. It is not the candidate `Phi(D, C)` price impact and is not reduced by uncollected fee receivables.

Signed funding debits and credits remain in a separate funding index/vault. Rebalancing discounts remain bounded by a funded rebate balance. A market can increase exposure only when actual available pool assets cover its reserve requirement and pending withdrawals. The required stress model and reserve ratios remain open configuration and must be established through backtesting and review.

## Funding

### Baseline comparator

Keep the supplied common CEX formula as a benchmark, with all terms expressed per the same funding interval:

```text
F_interval = P_premium + clamp(I - P_premium, -c, +c)
```

`P_premium` is a robust premium estimate from impact mid or a time-weighted perp price against the index. `I` is the interval interest component. The supplied brief gives `c = 0.05%` and an example `I ≈ 0.01% per 8 hours`; those are comparator values, not launch settings. Funding charged to a position is based on its notional and position side. This baseline is useful for backtests but is not the proposed adaptive policy by itself.

### Candidate continuous skew policy

Let `tau` be the imbalance threshold (`0 <= tau < 1`) and `p >= 1` the bounded market imbalance exponent. Define the excess-skew signal:

```text
g(rho) = 0                                      if rho <= tau
       = ((rho - tau) / (1 - tau))^p           if rho > tau
```

Maintain a nonnegative adaptive funding amplitude `a`, capped by `a_max`. Rates are piecewise constant during a configured funding epoch. At each epoch boundary, after settling the completed epoch, update the amplitude for the next epoch:

```text
a_next = clamp(a + (k_up * g(rho) - k_down * 1[rho <= tau]) * dt,
               0, a_max)
r_skew = sign(D) * a_next * rho^p
```

`k_up` and `k_down` control how quickly the rate responds and decays. `a` is a per-second rate amplitude; all coefficients and caps must use the same fixed-point time and rate units. At `D = 0`, set `r_skew = 0`. Since the rate magnitude also scales with `rho`, it approaches zero as skew approaches zero, including after a side flip. The dominant side pays when the configured skew policy is active. Store the epoch and snapshot needed for deterministic accrual; process missed epochs in bounded, idempotent steps before any risk-changing action so callers cannot choose the update cadence.

Funding for a position with side `s` (`+1` long, `-1` short) and notional `N` over `dt` is:

```text
funding_charge = s * r_skew * N * dt
position_cash_change = -funding_charge
```

Positive `funding_charge` is paid by the position into the funding pool; negative is a credit. Settle all debits and credits from the same epoch through the funding vault. The net remainder after minority-side credits is assigned to the LP risk reserve; when the minority side has no open interest, all collected funding goes to that reserve. Never record an unfunded credit. Accrue using the old rate and old open-interest snapshot through the epoch boundary, then update open interest and the rate for the next epoch. This ordering prevents a trade from retroactively changing its own accrued funding.

The premium comparator and skew policy must not be combined in a way that silently reverses the stated dominant-side-pays rule. If a premium correction is later added, specify whether it is a separate transfer or a bounded modifier, and prove the resulting sign and cap behavior before implementation.

## AMM residual price impact

For a candidate state-aware curve, define a risk potential over net skew:

```text
Phi(D, C) = kappa * D^2 / (2 * C)       when C > 0
```

`kappa` is dimensionless and may be multiplied by a bounded volatility factor. For a residual trade, let `s = +1` for a long-increasing trade and `s = -1` for a short-increasing trade, then:

```text
D_next = D + s * q
impact_cost = Phi(D_next, C) - Phi(D, C)
impact_bps = 10_000 * impact_cost / q
```

Positive `impact_cost` worsens the fill; negative `impact_cost` is a candidate rebalancing discount. For trade direction `s`, the candidate quote is `P_exec = P * (1 + s * impact_cost / q)`. Enforce the trader's maximum impact and reject if the required impact exceeds the market cap. A reducing trade must never receive a rebate larger than the smaller of the configured per-trade rebate limit and funded rebate reserve. No trade executes if `C <= 0`.

This potential makes impact depend on the pre- and post-trade inventory state. It is a proposal to backtest, not a PvpAMM equation and not a proof of profitability or solvency. Test it under split fills, reversals, large orders, and changing `C`; include rounding and rebate-reserve effects in the accounting model.

The CLOB should execute first at its available prices. The AMM prices only residual quantity. For a true off-chain CLOB, the chain adapter must validate maker/taker signatures, expiry, nonce/replay protection, market identity, and fill accounting before applying a fill.

## Borrow and utilization fee

Let market utilization be:

```text
u = max(L, S) / C
```

Use a bounded kinked rate curve:

```text
b(u) = b0 + m1 * min(u, u_kink) + m2 * max(0, u - u_kink)
b(u) = min(b(u), b_max)
```

Charge the dominant side continuously on its notional-time and route the proceeds to the LP risk reserve or an explicitly configured pool recipient. The exact curve, whether fees apply to all dominant-side positions or only incremental exposure, and treatment at `D = 0` are market parameters that require backtesting. The first version should choose one rule explicitly and hold it constant within an accrual interval.

## Oracle and execution guards

The oracle adapter supplies price, timestamp, confidence or validity metadata, and source identity. A market is healthy only when:

- the primary source is fresh and within configured confidence bounds;
- the redundant source agrees within a configured deviation bound when redundancy is available;
- the internal CLOB/impact TWAP does not breach its divergence circuit breaker;
- the price cannot be advanced or replayed by an old update.

Use Chainlink on the EVM side and Pyth on Solana as the candidate primary feeds from the supplied brief; use a second independent source where supported. Feed availability and exact integration mechanics must be verified for each deployment. Oracle pause must stop new risk-taking instead of falling back silently to an unbounded last price.

## LP solvency and position risk

Before accepting a risk-increasing trade, require all of the following:

- `max(L, S) <= side_oi_cap` and `abs(D) <= net_oi_cap`;
- projected pool equity after conservative unrealized-PnL and execution-cost stress remains above the reserve floor;
- locked collateral, insurance balance, and pending withdrawals satisfy the market's coverage rule;
- oracle and market state are healthy;
- price impact, borrow rate, funding rate, and maximum position leverage remain within configured bounds.

Keep LP withdrawals subject to the post-withdrawal coverage check. If a cap or coverage check fails, switch the market to reduce-only before accepting more exposure. Liquidation should try available CLOB liquidity, then the AMM backstop within its caps, then draw on the insurance reserve. ADL is the final recovery mechanism after ordinary liquidation and insurance are insufficient; its trigger, ranking, and price must be explicit and observable. It is not a routine balancing tool.

The first prototype should model pool equity, pending PnL, fees owed, withdrawal requests, and insurance as separate balances. A single `TVL` number is not a solvency proof.

## Market state machine

| State | Permitted actions | Entry conditions |
|---|---|---|
| `Active` | Match orders, fill AMM residuals, update collateral, accrue funding and fees | Oracle healthy; all risk and coverage checks pass |
| `ReduceOnly` | Cancel orders, add collateral, close/reduce positions, liquidate | OI cap reached, coverage floor threatened, or risk parameter breach |
| `OracleGuarded` | Cancel orders, add collateral, publish valid oracle updates; no new fills | Stale, missing, replayed, or divergent oracle data |
| `Paused` | Cancel orders and perform explicitly allowed recovery actions | Governance pause or severe market circuit breaker |
| `InsolvencyRecovery` | Apply documented liquidation/insurance/ADL waterfall | Account obligations exceed available collateral after ordinary liquidation |

For each trade, the transition sequence is:

1. Validate market state, oracle, order signature/nonce, expiry, user slippage bound, and collateral.
2. Accrue prior funding and borrow fees to the transaction timestamp using the pre-trade state.
3. Match the CLOB. Verify both sides and update positions/open interest for matched quantity.
4. Price and fill only unmatched quantity through the AMM; apply skew impact, rebate reserve, and projected risk checks.
5. Recheck post-trade OI caps, pool coverage, and margin. Commit positions, fees, funding state, and events atomically or revert.
6. Recompute the adaptive funding state from the new open-interest snapshot for future accrual.

Liquidation uses a conservative valid mark, checks maintenance margin, attempts bounded partial close first, and records each step of the insurance/ADL waterfall. Oracle faults must not create arbitrary liquidation prices.

## Chain-specific execution

### Later EVM / Robinhood Chain candidate

- Solidity contracts with Foundry as the first executable prototype.
- Separate market/risk configuration, position accounting, oracle adapter, CLOB settlement, AMM quote, and liquidation/insurance modules.
- Use checked fixed-point math and explicit access controls. Upgradeability is a governance and audit decision, not a default.
- Confirm official chain documentation, chain ID, RPC/finality behavior, oracle feed identities, and deployment support before network-specific integration.

### Solana candidate

- Anchor program with PDAs for market, trader positions, vaults, funding state, and insurance state.
- Keep account ownership, writable-account contention, instruction size, and compute budgets explicit. A high-frequency funding update should be permissionless or safely crankable and idempotent.
- Pyth is the candidate primary oracle; define source validation and Switchboard redundancy only after checking the selected feeds and update model.
- Use a CLOB settlement adapter plus the same residual AMM economics. Keeper services may submit funding, liquidation, and oracle-crank instructions, but protocol correctness cannot rely on one trusted keeper.

Both implementations must use the same economic parameter schema and reference vectors while keeping signature checks, oracle accounts, transaction ordering, fee markets, and storage chain-specific.

## Evaluation gates

Compare against a standard funding plus oracle-price baseline over identical market data and order flow. Report at least:

- cumulative funding paid by balanced and imbalanced cohorts;
- time for normalized skew to return below each threshold after one-sided shocks;
- maximum LP drawdown and worst stressed pool coverage;
- realized slippage and AMM share of total volume;
- liquidation volume, failed liquidation rate, and insurance usage;
- capital efficiency (`OI / risk capital`) subject to the same drawdown and coverage constraints.

Scenarios must include balanced flow, long-only and short-only ramps, abrupt skew reversals, price gaps, high volatility, stale/divergent oracles, thin CLOB liquidity, large residual trades, LP withdrawal attempts during stress, and liquidation cascades. A model is not superior merely because it reports higher `OI / TVL`; it must improve that metric without worsening the agreed solvency and drawdown limits.

## Implementation sequence

1. Freeze sign conventions, units, parameter schema, and accounting order in a deterministic reference model.
2. Implement the deterministic reference model and a non-deployable Solana/Anchor state-machine prototype. A Solidity/Foundry math implementation may serve as a cross-check; keep all market configuration unset until backtests select it.
3. Compare the candidate funding, skew potential, and borrow curves with the baseline across historical and adversarial scenarios; revise or reject curves based on the evaluation gates.
4. Add Solana oracle, CLOB/JIT settlement, margin, liquidation, and insurance adapters only after the math model passes its economic review.
5. Add a separate EVM/RH Chain adapter only after its product, oracle feeds, collateral route, and project-specific liquidity are qualified; compare it with the accepted reference vectors for identical inputs and rounding bounds.
6. Perform independent contract, economic, oracle, and liquidation reviews before any testnet or production deployment.

## Research pointers from the supplied brief

- Angeris, Chitra, Evans, and Lorig, *A Primer on Perpetuals*, arXiv:2209.03307.
- *Fundamentals of Perpetual Futures*, arXiv:2212.06888.
- Shang, Zhao, and Chen, *PvpAMM: A Perpetual Market for Unbalanced Long-Short Positions*, AFT 2025, LIPIcs Vol. 354: <https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.AFT.2025.34>.
- GMX v2 adaptive funding documentation, identified in the supplied brief; exact equation/version should be pinned before implementation.
- BitMEX's 2016 perpetual funding mechanism, identified in the supplied brief; exact historical specification should be pinned before using it as a benchmark.

The research pointers above were carried from the supplied mathematical brief and were not independently re-reviewed in this design pass. Current venue, deployment, oracle, and liquidity evidence is cited in the linked research note.
