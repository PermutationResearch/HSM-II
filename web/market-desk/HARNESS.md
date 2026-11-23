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

## Public paper research

`research-cli.mjs` reads only recorded public quote and pool observations from an existing journal opened read-only. It evaluates 98 fixed one- and two-condition rules combining pool/quote gap with virtual USD reserve or estimated 15-minute net flow on independent hypothetical one-hour trades. Entry uses the harness entry gates and sizing limits; both sides use its pool fill model. Drawdown is a fixed-$100k cumulative-P&L proxy from independent paper trades, not a portfolio replay. Flow is available only for recorded, fully priced 15-minute snapshots; it describes estimated sampled-chain swap legs, not verified buying. Missing flow never becomes zero. Concentration remains unavailable. The first 80% of the requested time interval selects a rule and the final 20% is reported separately; trades crossing that boundary are excluded. It requires 10 matching training trades before showing a candidate. This is exploratory, not a validated strategy or a portfolio replay. THELMA's private-context veto is not applied. Gas, latency, tick crossings and real execution are not modeled; a repeatedly inspected holdout is not untouched. Forward monitoring starts only when a running harness observes a published candidate, as described below.

Export an aggregate only when it is intended for public access (the store path is an explicit local input, never an MCP parameter):

```sh
node research-cli.mjs "$HOME/.market-desk/harness.sqlite" NVDA FROM_UNIX TO_UNIX > runtime/research-public.json
```

`get_research_report`, `check_research_data`, `find_research_rules`, `get_research_heuristics` and `score_research_rule` read the exported aggregate through MCP. The latter tools list and retrieve already scored candidates; they do not launch searches or score arbitrary new rules. The server never opens the journal for this tool. An absent or invalid export returns `unavailable`; fields outside the fixed aggregate schema are discarded. `MARKET_DESK_PUBLIC_RESEARCH` can point the server at another deliberately published report. Regenerate the file to refresh it; research does not change paper positions or decisions.

The Stock Screener's **Signal evidence** card reads `/api/research-report`, the same aggregate exposed by MCP. The harness runner checks the exported report after each collection tick. If the report has saved candidates, it freezes a fingerprint for each rule and begins monitoring each from the first tick that observes it; observations from before that time are never forward evidence. A changed report starts separate records. Each hour the monitor checks fresh, source-labelled quote/pool data, and each firing rule receives an independent hypothetical round trip through the same paper risk and fill model. It closes at one hour only when a fresh matching pool is available within two minutes; otherwise it records a skip. Collector interruptions longer than five minutes are counted as gaps. No historical data is backfilled, and the monitor does not place orders or alter the harness's paper positions.

The runner stores its checkpoint in the private harness state and publishes only aggregate counters beside the exported report. A stopped runner is shown as stale after five minutes; insufficient-data reports cannot start monitoring. The monitor runs only while `node harness-runner.mjs run` (or another caller configured with the report path) is collecting. Restart the harness and market-desk server after updating their code. Historical and forward results remain hypothetical, with the execution limitations above.

The CLI harness also collects stock-flow snapshots from the local market-desk API when available (override with `MARKET_DESK_STOCK_FLOW_URL`; set it to an empty string to disable). It records a snapshot only after the live board has warmed up for 15 minutes, requires at least one fully priced observed leg and an exact tracked-token match, and retains the same 60-day window as quote/pool observations. Collector restarts, sampled blocks and missing prices limit coverage; this does not reconstruct earlier flow history or prove complete chain coverage.

## Local research jobs and catalog

### Point-in-time observation archive

The ordinary harness journal retains observations for 60 days. To collect a separate, durable research history from future ticks, set `MARKET_DESK_PIT_DB` to an absolute SQLite path when starting `harness-runner.mjs run` (or `tick`). The path must differ from the harness journal. Stop an existing runner before starting a replacement. The archive is opt-in, private, and has no automatic retention limit: choose storage with sufficient capacity and monitor disk use. It only receives data while that runner is collecting; it does not reconstruct missing history.

The archive accepts the public Robinhood price, chain pool and market-desk stock-flow sources. It preserves source-event time and local learned time, retains changed versions, and records publication time only when supplied. Invalid timing or storage failures appear in harness health; they do not stop paper collection. Available stock-flow history is still constrained by collector warmup, sampling and pricing. Point `MARKET_DESK_RESEARCH_STORE` at the same absolute archive path when starting the local research MCP to run research jobs on it; `research-cli.mjs --help` documents direct use. Historical observations with missing or unreliable availability cannot be manufactured from this archive.

For an owner-controlled agent, run `node research-mcp.mjs` as a **stdio MCP server**. This separate local process is not the public `/mcp` HTTP endpoint. It uses the existing `MARKET_DESK_HOME` / `MARKET_DESK_STORE` journal resolution and keeps jobs and the catalog in `MARKET_DESK_HOME/research.sqlite` (0600). It reads only the quote, pool and flow observation sources used by `research-cli.mjs`; it does not use private decisions, positions or paper account state. No orders are placed.

A client first sees 11 starter tools, `load_tools`, which lists one of the research chat's tool groups at a time and sends `notifications/tools/list_changed`, and `call_tool`, which runs a read-only tool by name for a client that never refreshes its list (Codex 0.163). Tools that save or change research state are not run through `call_tool`; set `RESEARCH_MCP_TOOLS=all` to list everything (`research/mcp-starter.mjs`).

`optimize_research` starts an asynchronous search of the 98 existing fixed candidate rules; `get_research_job` returns its status and aggregate result. `score_custom_research_rule` accepts `symbol`, `from`, `to` and `rule_json`, for example `{"conditions":[{"feature":"pool_quote_gap_bps","op":"<=","value":-12.5},{"feature":"virtual_usd_reserve","op":">","value":500000}]}`. One or two distinct supported features are allowed, with arbitrary finite thresholds and `<=` or `>` operators. It uses the same time split, paper sizing and fill assumptions as discovery. Zero or few observations are returned as insufficient evidence, not a validated strategy. One job runs at a time per process; an interrupted process leaves the job marked interrupted on the next read. Results persist.

Both job tools accept an optional fixed `split` (holdout start, Unix seconds) and `embargo_seconds`. A training trade is excluded when its one-hour outcome ends at or after `split - embargo_seconds`; holdout begins at `split`. The default remains an 80% time split with no additional embargo beyond excluding trades crossing the split. The chosen split and embargo are saved with the job and returned in its report; embargo is not a substitute for a truly untouched later evaluation.

`run_research_sensitivity` starts a training-only threshold sweep using `sensitivity_json`: for example `{"x":{"feature":"pool_quote_gap_bps","op":"<=","thresholds":[-50,-20,0]},"y":{"feature":"virtual_usd_reserve","op":">","thresholds":[100000,1000000]}}`. `y` is optional; each axis permits at most 11 thresholds, and missing features do not match. Rows correspond to y thresholds, columns to x thresholds. Every cell reports its trade count, mean modeled return, win rate and fixed-$100k drawdown proxy; low counts are not evidence of an edge. Retrieve the result with `get_research_job`. The grid uses training data only and does not implement Alpha Lab's transforms, Sharpe grid, or random-forest search.

`get_research_label_stats` returns the base rate of positive net modeled one-hour round trips for a completed job, separately for training and holdout. It describes the existing hypothetical fills; it is not Alpha Lab's triple-barrier label, not a live return, and not a standalone prediction.

`save_research_signal` saves a completed candidate under a name; `list_research_catalog` reads saved evidence and `set_research_signal_retired` retires or restores it. Catalog entries preserve the job and original period, including low-sample candidates. While the CLI harness is collecting, each active catalog signal starts an independent forward paper monitor on the first tick after saving. Only observations strictly newer than that start are eligible. The catalog returns firing and skip counts, closed hypothetical trades, win count, mean modeled return, gaps, pending status and stale status. Restoring a retired signal starts a fresh monitoring period; no retired-period observations or previous results are included in the new period. A stopped harness becomes stale after five minutes. The harness must already collect the signal's symbol and pool for observations to be available. No orders or existing paper positions are changed by research monitoring. Fees and impact are modeled, while gas, tick crossings and latency are not; results do not establish live profitability. The separate public-report monitor continues as described above. No claim is made of Alpha Lab MCP schema compatibility.
