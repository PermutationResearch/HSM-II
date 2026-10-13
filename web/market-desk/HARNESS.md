# Paper-trading harness

A forward test for agent trading rules on Robinhood Stock Tokens. It records every input point-in-time, evaluates three rules, applies hard risk limits, fills orders on paper against real pool state, and keeps a receipt for every decision. **It holds no keys and never builds, signs or sends a transaction.** Evidence for each rule: `claudedocs/AGENT_STRATEGY_RESEARCH_2026-09-23.md`.

```bash
node harness-runner.mjs tick                              # one cycle
node harness-runner.mjs run --until 2026-09-28T02:00:00Z  # loop every 60 s (log: runtime/harness.log)
node harness-runner.mjs report                            # equity, P&L by signal, decisions, data freshness, collector health
```

## Pipeline

collect → the journal, `~/.market-desk/harness.sqlite` by default (point-in-time; see `desk-home.mjs`) → signals → entry gates → risk engine → paper broker → receipts

| Module | Role |
|---|---|
| `harness-store.mjs` | Observations carry `observed_at` (source time) and `fetched_at` (when this process learned them). `asOf`/`history` only return rows fetched at or before the decision time, so no decision can use later data. Decision receipts store the observation ids they used and a SHA-256 of their values. |
| `harness-collect.mjs` | Robinhood `/rhj/assets` and `/rhj/prices`, through the same official-identity gate and multiplier conversion as the screener (`stock-quotes.mjs`). On-chain pool state from the latest block: v3 `slot0`/`liquidity`/`fee`, v4 `PoolManager.extsload`, plus each token's `oraclePaused()`. Yahoo futures (15 m) and daily momentum (unofficial endpoint, labelled). Thelma public model targets. GeckoTerminal pool discovery. |
| `harness-signals.mjs` | `sunday_reopen_futures`, `after_hours_drop_exit`, `momentum_6_1`, and the Thelma veto. `SIGNAL_REGISTRY` records each rule's evidence status (`forward-testing` / `unvalidated`). |
| `harness-risk.mjs` | Deterministic sizing and limits (below). Exits are always allowed when a fresh pool price exists. |
| `harness-paper.mjs` | Simulated fills, cash and position ledger, marks, and realized/unrealized P&L by the signal that opened each position. |
| `harness-config.mjs` | Pools, futures mapping, rule parameters, limits, sources. |

## Cycle timing

Each tick runs in this order:
1. On weekdays after 16:05 ET, the daily refresh (momentum, Thelma, pool discovery).
2. Quotes and pool state, including pools discovered in step 1.
3. Futures.
4. Decisions, as of the moment collection finished. They see this cycle's data and nothing fetched later.

Discovery reads the store as of its own run time, so it sees the momentum rows fetched minutes earlier in the same refresh. The monthly rebalance waits until today's refresh has completed.

Discovery registers a USDG pool only if its GeckoTerminal reserve is at least $250k (`min_pool_reserve_usd`). A name is marked tried only on a definite answer (liquid, illiquid, or no pool). A 429 gets one retry after 60 s; after three rate-limited names the pass stops and resumes at the next refresh. The rebalance walks down the ranked candidates until its slots (`top_n` minus kept momentum positions) are filled.

Regression: `tests/harness-daily.test.mjs`. It reproduces the first two live runs on 2026-09-23:
- **First run:** discovery read as of the tick start and found no pools; the rebalance consumed the month without trading.
- **Second run (restart after 16:10):** discovered pools were priced a tick late; MXL/ABCL/PENG ($1k–$68k pools, 1–5% fees) were vetoed; roughly half the lookups hit 429.

## Rules

- **Sunday reopen (entry and exit):** Sunday 18:05–19:58 ET. The expected jump is the futures move (Friday 17:00 → now) minus the DEX move (Friday 19:00–20:00 → now). Buy 5% if it is ≥ max(0.30%, 2 × pool fee). Exit a held name if it is ≤ −threshold. Positions opened by this rule exit after 20:45 ET. If Friday's prices are not in the store, the rule reports `unavailable`. It does not guess.
- **After-hours drop (exit):** weekdays 16:30–20:00 ET. Sell a held name when its Robinhood quote is ≥ 3% below the 15:55–16:00 quote, both now and at least 30 minutes earlier.
- **6-1 momentum (entry and exit), monthly after 16:10 ET:** rank all single-stock tokens (ETFs excluded) by 6-1 momentum. Buy up to 3 of the top quintile that are above their 200-day average and have a known USDG pool, weighted by volatility. Sell held names that fall below the top 40% or close below their 200-day average.
- **Thelma veto (buys only):** a fresh (≤ 36 h) verdict of `avoid` or a `company_deterioration` constraint blocks a buy. An older snapshot is reported as "not applied", never used.

Entry gates: no halt, no pending multiplier, active asset, fresh quote (skipped on the weekend, when Friday's quote is expected), fresh pool, `oraclePaused() == false`, and the pool within 150 bps of a fresh quote.

## Risk limits (defaults)

20% max position, 80% gross, $10,000 max order, 60 bps max all-in impact (fee included), $250 minimum order. Entries are blocked at a 15% drawdown from peak or a 4% daily loss, and in the 15:58–16:02 and 19:58–20:02 ET session switches (the weekend reopen rule is exempt by design).

## Fill model and its limits

`single-range-constant-L/v1`: the pool's current in-range liquidity is treated as constant-product virtual reserves. This is exact only inside the current tick range. A larger order that crosses ticks would really cost more, which is why the per-order cap and impact cap exist. A v4 pool with `slot0.lpFee = 0` charges its fee through a hook that is not read; such fills use an **assumed** 30 bps and say so (`fee_source`). Paper results are an estimate of executable cost, not proof of it.

## Council desk

The council (`harness-council.mjs`, owner CLI `council-cli.mjs`) sits on top of this store. It turns ideas into recorded calls with a bull, bear and risk debate whose points cite observation ids, then a checklist built from the owner's own tagged mistakes, a required pre-mortem, a scorecard with calibration, a morning brief, and journal export and import. It keeps the same rules: no keys, sizing only from `harness-risk.mjs`, and a missing input is a veto. The journal is private to the owner. Product map: `PRODUCT.md`.

## Checks

```bash
node tests/harness-store.test.mjs && node tests/harness-market.test.mjs && node tests/harness-signals.test.mjs \
  && node tests/harness-risk.test.mjs && node tests/harness-runner.test.mjs && node tests/harness-daily.test.mjs
```

The look-ahead guard (store) and the stale-Thelma rule were each proven by breaking them and watching the tests fail (2026-09-23).
