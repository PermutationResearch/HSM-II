# Robinhood Chain token launches: rug risk, outside sniping, and the speed race

Date: 2026-09-30. Status: research note. It backs the Arb Radar pieces `pool_health` and `lst_venues` in `tools/perps-arb-scanner`. Every number comes from `research/rug-risk-backtest/` (scripts, README, `data/*_report.md`), run on this machine on this date. It is a backtest, not live trading, and not investment advice.

## Questions

1. From a launch's first 10 minutes, can you tell which Uniswap v4 token launches on Robinhood Chain will rug within 24h?
2. Can an outside, fast bot capture the early-launch gains?
3. How crowded is the race to be first, and what is left if other bots land ahead?

## Data (all from public chain logs, no paid provider)

| Item | Value |
|---|---|
| Window | 2026-08-31 to 2026-09-30 (30 days) |
| v4 pools created | 405,699 (PoolManager `Initialize` logs) |
| Token launches | 106,600: first pool for a token against native ETH, WETH or USDG, after a 4-day warm-up |
| Samples | 8,000 uniform, with raw swaps and liquidity changes for the first 10 minutes (502,334 events). 3,061 of these followed for 24h. |
| Block time | 0.101 s average (anchors every 30k blocks) |

**Data access** (probed):
- `https://rpc.mainnet.chain.robinhood.com` serves topic-only `eth_getLogs` back to at least 2026-08-26, for free.
  - Without an address filter, a query may span at most **30,000 blocks** and return at most 10,000 logs. The stocks note reports much longer spans *with* an address filter.
  - It sometimes returns `log query timed out`; halve the range and retry.
  - It rate-limits near 10 req/s. Python's default `Python-urllib` user-agent gets HTTP 403, so send your own.
  - About 17,000 calls covered everything here.
- `robinhood-rpc.publicnode.com` refuses `getLogs` without an address, and refuses any past range without a personal token.

**Swap math** (checked): Uniswap v4 in-range swap math on the pre-swap `(sqrtPriceX96, liquidity)` plus the fee from the `Swap` event reproduces 46,376 real buys and 41,602 real sells. 99.9% land within 0.1%, and the median error is below 1e-10. In v4 `Swap` events the amounts are the swapper's deltas: negative means paid in.

## 1. Rug risk at decision time T = pool creation + 10 minutes

"Bad" means at least 80% of the liquidity was removed after T, or the price at T+24h was at or below 10% of the price at T. Launches already rugged before T are excluded: there's nothing left to buy. Keeping them was a real bug in the first run. It taught the model that "liquidity removed = safe".

| Price at T vs. first swap | Launches | Bad | Median 24h return |
|---|---|---|---|
| < 1.01× | 764 | 3.3% | 0% |
| 1.01–1.5× | 147 | 37% | −39% |
| 1.5–2× | 74 | 60% | −96% |
| 2–5× | 266 | 81% | −100% |
| ≥ 5× | 124 | 88% | −100% |

- **Early pumping is the warning sign.** Among launches with at least $1k bought by T (53% bad), the pump ratio alone scores AUC 0.944. A 40-feature logistic regression scores 0.959, and boosted trees 0.982.
- **One simple rule does most of the work.** Skipping launches that are already up 1.5× or more leaves 10% bad, but the mean 24h return is still −12%. **Buying at T lost money under every rule tested.**
- **Rugs are spread out.** 449 bad launches came from 422 deployers. The model generalises to unseen deployers (AUC 0.976).
- **Launchpad hooks differ a lot.** Hook `0xe5e7…` crashed 28% of its launches. Hook `0x4e34…` had none bad out of 202.

## 2. Outside sniper (can the early gains be captured?)

**Simulation:**
- The universe is every launch in the 8,000 sample, so later traction is never used to pick trades.
- Entry comes a fixed latency after pool creation, at the pool state from earlier blocks.
- Fills use the validated v4 math, with price impact charged on both legs, which is conservative.
- Exit on a take-profit or stop-loss, on a liquidity pull of 50% or more, or at 10 minutes.
- Settings are chosen on the oldest 5,600 launches and reported on the newest 2,400 (7.7 days).

**Chosen strategy:** 0.1 s latency, at least $5k liquidity at entry, take-profit +200%, no stop, exit by 10 minutes. With $100 trades on the test period:

| Latency | Trades | Mean (95% bootstrap) | Median | Win rate |
|---|---|---|---|---|
| 0.1 s | 1,453 | +15.9% (+10.0 to +22.8) | −2.2% | 23% |
| 1 s | 1,468 | +7.4% (+2.3 to +12.3) | −2.2% | 21% |
| 5 s | 1,510 | +11.2% (+5.7 to +16.9) | −2.2% | 22% |
| 30 s | 1,435 | −1.7% | −2.3% | 17% |

- **Size kills it.** At $1,000 per trade the mean is −0.4%, because price impact eats the edge. This is a small-ticket strategy.
- **Holding to 10 minutes without a take-profit loses 25–36%.**
- **All the profit was in pools with no hook** (+31.5%, 776 trades). This split was found on test data, so it is a hypothesis.
- **Selling worked in practice:** 96% of winning trades saw other traders sell after the entry.

## 3. The speed race

Robinhood Chain orders transactions first come, first served, with no priority auction. The sequencer feed leads public RPC by about 650–840 ms. Both facts come from the stocks-lane work; see the stocks note.

**How crowded the early seconds are**, among the 1,453 launches the strategy would enter:

| Window after creation | Median swaps | 90th percentile | Launches with any |
|---|---|---|---|
| Creation block | 0 | 0 | 6% |
| Next ~1 s | 0 | 2 | 39% |
| ~1–5 s | 0 | 3 | 32% |

**Mean return when *q* competing same-direction swaps land ahead of your buy** (and ahead of your sell after a take-profit), within ~1 s:

| Latency | q = 0 | q = 1 | q = 2 | q = 10 |
|---|---|---|---|---|
| 0.1 s | +15.9% | +12.7% | +8.3% | +7.7% |
| 1 s | +7.4% | +6.6% | +6.6% | +6.6% |
| 5 s | +11.2% | +7.8% | +7.0% | +6.9% |

- **Every 95% interval stays above zero.**
- **Winning the race is worth about 8 points over being second or third.** A bot reading public RPC instead of the feed is effectively in the 1 s row.
- **Model fix.** The first queue model let a "queued" entry step past a late liquidity add, which produced a fake 990× trade. It now counts only same-direction swaps and stays put when there are none.

## What this means for Arb Radar

| Finding | Where it goes | Audience |
|---|---|---|
| Liquidity pulls precede most rugs, and the pull is visible in `ModifyLiquidity` logs | `pool_health`: a risk line and status downgrade for strategies on a pool whose liquidity is being withdrawn | Clients (stocks lane, then LST venues) |
| Exact v4 fill math; edges die with size | Capacity is the size where all-in entry plus exit cost eats the yield or edge; `lst_venues` gives venue-by-venue cost at a client's size | Clients (LST carry, the venue finder) |
| 35+ days of free log history | Backfill and replay for the Robinhood Chain lanes | Engineering |

**Why sniping is not an institutional product:**
- It works at about $100 a trade and fails at $1k.
- It depends on winning a latency race.
- Honeypots aren't modelled.
- It trades newly launched tokens.

## Not established

- **Honeypots / whitelist-only sells.** The simulation assumes any wallet can sell.
- **Hook-charged fees.** These are invisible in logs; the profitable pools have no hook.
- **A bigger crowd.** The results reflect the crowd that actually showed up; more or faster bots would change them.
- **Scope.** One month, one chain, Uniswap v4 only.
- **Live trading.** No forward or paper run has happened yet.

## Reproduce

See `research/rug-risk-backtest/README.md`. The scripts are: `enumerate_pools.py`, `select_launches.py`, `sample_early.py`, `fetch_activity.py`, `choose_followup.py`, `enrich.py`, `backtest.py`, `fetch_early_raw.py`, `sniper.py`, `race.py`.
