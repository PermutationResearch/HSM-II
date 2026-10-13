# Agent strategies on Robinhood Stock Tokens: evidence, 2026-09-23

Research only. No trades were placed or simulated with real funds. Nothing here is investment advice. Small samples are called out where they occur.

## Market structure that decides every strategy

- The primary market runs 24/5. `/rhj/assets` `tradingCapabilities` lists `market`, `extended` and `overnight` sessions for 192 of 195 tokens. The primary tokenization window is Sun 20:00 to Fri 20:00 ET (docs.robinhood.com/chain/stock-tokens).
- Only the Authorised Participant (BBVI) can mint or redeem. Everyone else can trade only on the DEX, so for a non-AP any DEX-vs-quote gap is a convergence bet, not riskless arbitrage.
- The DEX trades 24/7. The only window with no live reference price is the weekend, Fri 20:00 to Sun 20:00 ET, when Chainlink "may hold the last published price" (docs.chain.link/data-feeds/tokenized-equity-feeds/robinhood).
- Eligibility: "Stock Tokens are not available everywhere, including residents of the United States, Canada, the United Kingdom, or Switzerland" (robinhood.com/rhj/stocktokens).

## Test 1: buy after-hours drops, average in until the open (rejected)

Yahoo hourly extended-hours bars cover 27 tokenized tickers, 2023-10-25 to 2026-09-22, 19,432 nights. Signal: price still below the 4pm close for two hourly bars. Entry: equal-dollar buys at every post-market (16–20h) and pre-market (04–09h) bar. Exit: next 9:30 open. Costs: 0.30% round trip. 98 isolated bad prints were masked first; an unmasked run falsely showed +2%.

| After-hours drop | n | Mean net | Win | Gap filled by open | Kept falling | Outcome ≤ −3% |
|---|---|---|---|---|---|---|
| none (all nights) | 19,432 | −0.28% | 32% | 55% | 45% | 1.1% |
| ≥ 1% | 362 | −0.60% | 36% | 19% | 53% | 6.9% |
| ≥ 2% | 167 | −1.05% | 28% | 10% | 62% | 10.8% |
| ≥ 3% | 107 | −1.27% | 23% | 5% | 71% | 13.1% |
| ≥ 5% | 53 | −1.64% | 21% | 2% | 75% | 20.8% |

**Data provenance: this test uses the underlying stocks, not the tokens.** Robinhood Chain pools only exist from 2026-07-21 (NVDA) onward. The 2023–2026 series is the real stocks' Nasdaq/NYSE extended-hours prices, used as a proxy for the token on the assumption that the token tracks the stock in the 24/5 sessions. Check of that assumption over Jul–Sep 2026: DEX 15m close vs the Yahoo hourly close at the same instant, times the current multiplier. Median |token − stock| after hours: NVDA 10 bp, PLTR 21 bp, META 28 bp, SPY 11 bp, QQQ 9 bp. That is about the same as regular hours, so the proxy holds for medians. The tails are wider, and the early market was not efficient: NVDA's weekly median gap was 36 / 90 / 262 bp in ISO weeks 30–32 (late Jul – early Aug), then 9–17 bp from week 33 on. On tokens, the result would be the stock result minus pool fees and this tracking noise.

Moves as well as levels, weekday nights, 7 tokens (NVDA, PLTR, META, SPY, QQQ, USO, AMZN), token move vs stock move:

| Window | Jul 21 – Aug 14 (28 nights): corr / median diff / p90 diff | Aug 17 – Sep 22 (91 nights): corr / median diff / p90 diff / same direction |
|---|---|---|
| 4pm → 8pm after-hours | 0.89 / 28 bp / 257 bp | 0.91 / 11 bp / 43 bp / 30 of 35 |
| 8pm → 4am overnight | 0.11 / 30 bp / 316 bp | 0.88 / 16 bp / 50 bp / 45 of 50 |
| 4pm close → 9:30 open | 0.89 / 22 bp / 278 bp | 0.98 / 14 bp / 37 bp / 71 of 73 |

In the stock data, "overnight" is the last post-market print to the first pre-market print, because Yahoo has no 20:00–04:00 data. The token trades in that window. At 4pm the token sat a median 8 bp below the stock.

After-hours drops continue into the open. This fits after-hours trading being informed (Barclay & Hendershott 2003, RFS 16(4); Jiang, Likitapiwat & McInish 2012, JFQA). Limits: there is no data for 20:00–04:00, the ticker list is today's survivors (which flatters buy-the-dip), and the fee is a flat estimate.

### Test 1b: trade with the after-hours move instead (same data, weekday nights)

Entry at 18:00 (drop or rise confirmed over two after-hours bars), exit at the next 9:30 open.

| Rule | n | Mean gross | Median | Wins after 0.30% cost | 5th pct |
|---|---|---|---|---|---|
| Buy after rise ≥ 2% | 187 | +0.63% | +0.39% | 51% | −4.89% |
| Buy after rise ≥ 3% | 122 | +0.32% | +0.88% | 57% | −4.83% |
| Sell (exit) after drop ≥ 2% | 165 | +0.54% saved | +0.86% | 59% | −5.79% |
| Sell (exit) after drop ≥ 3% | 105 | +0.96% saved | +1.52% | 66% | −4.20% |
| Sell (exit) after drop ≥ 5% | 52 | +1.52% saved | +1.86% | 71% | −3.20% |

Rises continue weakly and noisily, which is not worth trading after costs and tail risk. Big after-hours drops continue more consistently. That is usable as an **exit rule for holders**, not as arbitrage, because DEX tokens cannot generally be shorted. Several variants were tried on the same sample, so this needs out-of-sample confirmation before it is trusted.

## Test 2: weekend DEX pricing vs the Sunday 20:00 reopen

GeckoTerminal 15m candles for the dominant pools, Sep 18–20:
- Weekend DEX drift was ≤ 0.25% on most names.
- The reopen jump landed in the first 15 minutes: META +0.66% (the 20:00 bar traded $200k), PLTR +0.80%, HIMS +0.69%, USO −0.43%.
- Moves from Friday 20:00 to Monday 10:00 were large (META +5.6%, AMZN +5.0%, USO −3.0%), and the weekend DEX price captured almost none of them.

## Test 3: futures-led reopen (supported, small sample)

Hypothesis: CME equity and crude futures reopen Sunday 18:00 ET, two hours before the primary market. The expected jump is the futures move (Fri 17:00 → Sun 20:00) minus the DEX move (Fri 20:00 → Sun 20:00). Mapping: NQ for NVDA, META, AMZN, PLTR and QQQ; ES for SPY; CL for USO.

- 32 token-weekends across 8 weekends (Jul 24 – Sep 18). Correlation of expected vs actual 60-minute jump: **0.74**, slope 0.69.
- Excluding two NVDA outliers where |expected| ≥ 2%: n = 30, correlation 0.70 (60 min) and 0.73 (30 min).
- When |expected| ≥ 0.30%, the direction was right in 13 of 16 cases. Mean gross capture was +0.60% (median +0.52%, worst −0.69%) at 60 minutes, and +0.49% at 30 minutes.
- Tokens within one weekend share the same futures move, so the effective sample is about 7–8 weekends. The two NVDA outliers (Jul 24, Aug 7) fall in the pool's first three weeks, when it traded far from the stock (see Test 1 provenance). Treat this as a hypothesis to forward-test, not a proven edge.
- Costs: pool fees are 5 bps (NVDA v3, SPY/QQQ 0.05% pools) up to 30 bps (PLTR v3, META v4). Price impact at size and competition at 20:00 were not measured.
- No published paper tests this Sunday-reopen mechanism for tokenized stocks (literature gap). Futures leading cash is established (Kawaller, Koch & Koch 1987; Stoll & Whaley 1990), but those papers predate modern competition.

## Test 4: weekday DEX vs quote basis (recording)

`scripts/research/gap-recorder.mjs` logs, once a minute, the Robinhood bid/ask (× `currentMultiplier`), the DEX mid (v3 `slot0`, v4 `PoolManager.extsload(keccak(poolId . 6))`), the pool fee and Chainlink for NVDA, PLTR, META, USO and AMZN. It runs until 2026-09-24 10:00 ET. The first 8 regular-hours minutes: NVDA, META and PLTR stayed inside their fee bands; USO was about 14 bps off on a 12 bps fee; AMZN was about 29 bps off, but its slot0 lpFee reads 0 (a hook fee is likely), so that gap is not trusted yet.

## Test 5: momentum on the token universe, plus the Thelma overlay

Universe: underlyings of the 195 Robinhood tokens (184 with enough history), Yahoo daily, Sep 2021 – Sep 2026. Monthly rebalance, equal-weight top quintile, 0.30% cost per unit of turnover. **Absolute returns are inflated.** The list is today's token catalogue, heavy with past winners (the equal-weight universe shows 65% CAGR), so read only the relative columns.

| Rule (stocks) | Top quintile CAGR / Sharpe | Universe CAGR / Sharpe | Top beat universe |
|---|---|---|---|
| 12-1 momentum | 97.5% / 1.66 | 65.1% / 1.74 | 31/48 months |
| 6-1 momentum | 71.3% / 1.42 | 46.2% / 1.29 | 36/54 months |
| 3-1 momentum | 40.3% / 0.97 | 39.7% / 1.16 | 30/57 months |
| 12-1 + SPY > 200-day filter | 50.6% / 1.15 | (7 of 48 months in cash, missed rebounds) | |
| ETFs, 12-1, top third | 32.6% / 1.39 | 27.9% / 1.99 | |

- Momentum adds return mostly through extra volatility. Only 6-1 improved the Sharpe ratio. The regime filter hurt.
- Consistent with Lou, Polk & Skouras (2019), the top quintile's excess over the universe came **overnight**: +217 vs +133 log points overnight, −20 vs −13 intraday. Execute rebalances at or after the close, not at the open.
- Tradability: of today's top 15 momentum names above their 200-day average, only MU ($2.8M reserve), INTC ($0.9M), AMD ($0.7M), SNDK ($0.5M) and MRNA ($0.3M) have meaningful DEX liquidity (GeckoTerminal total reserve, 2026-09-23). SLS, AEHR, WDC, SIMO, ABCL and MXL are near $0.
- Thelma (thelmafinance.com public `/data/model-targets.json`, as of 2026-09-17): 64 targets, of which only 11 have Robinhood tokens (MSFT, ANET, NVDA, AAPL, CRWD, META, GOOG/GOOGL, ASML, MRVL, SHOP, PR). Its own engine rates 63 of 64 "hard stop" with `quant_sizing_allowed: false`. Use it as a veto and tilt (verdict, `company_deterioration`, flow headwind/tailwind), not as a buy list. The richer views (`quant`, `flow`, `managers`, `research-alpha`) are locked behind Pro. There is no public history of Thelma scores, so the overlay can only be forward-tested.

## Literature map (details and URLs in the session research notes)

| Area | Key papers | Verdict for us |
|---|---|---|
| Overnight vs intraday returns | Cliff, Cooper & Gulen 2008; Berkman et al. 2012 JFQA; Lou, Polk & Skouras 2019 JFE; NY Fed "Disappearing Overnight Drift" | Drift was near zero in 2021–25; the NightShares ETFs closed. Do not build on it. |
| After-hours price discovery | Barclay & Hendershott 2003/2004; Jiang et al. 2012 | Informed trading and wider spreads. Consistent with Test 1. |
| Tokenized and closed-market pricing | Cong et al. 2025 SSRN 5937314; FTX tokenized-stock study; Mourey et al. 2025 FRL (weekend crypto → Monday equities) | Modest deviations, mostly arbitraged. The crypto-weekend signal is untested on these tokens. |
| AMM arbitrage and LVR | Milionis et al. 2022 (LVR); Heimbach et al. 2024 IEEE S&P (CEX-DEX arbitrage is >25% of top-DEX volume, 11 searchers take >80%) | Real, but concentrated among professionals. A frozen reference that then reopens is unstudied. |
| ETF closed-market premiums | Engle & Sarkar 2006; Jares & Lavin 2004; Haddad, Moreira & Muir 2020 | The closest analogy. Dislocations are driven by frictions and can persist. |
| Order-flow imbalance | Chordia & Subrahmanyam 2004; Cont, Kukanov & Stoikov 2014 | Documented for equities. Unvalidated for AMM wallet flow. |
| PEAD and attention | Da, Engelberg & Gao 2011; Barber & Odean 2008; Martineau 2022 | PEAD in large caps has been gone since about 2006. Deprioritize. |

## Candidate agent strategies, ranked by evidence × data fit

1. **Sunday reopen convergence (Test 3).** Between 18:00 and 20:00 ET Sunday, position on the DEX in the direction of the futures-implied gap, and exit after 20:00 once the pool converges. Main risks: 7–8 weekend sample, single-stock basis vs index futures, 20:00 competition, and pool depth.
2. **Weekday basis band trading (Test 4, pending).** Trade only when |DEX − quote| exceeds pool fee + impact + a margin; convergence comes from the AP within minutes. Main risk: the AP and a few searchers already hold this band (Heimbach et al.).
3. **LP protection.** Warn or auto-withdraw LP ranges before the Sunday 20:00 reopen, where the jump is adverse selection (LVR) for LPs. Defensive: it saves money rather than predicting direction.
4. **After-hours drop guardrail (Test 1).** Never buy after-hours drops ≥ 2% before the open; treat them as information.
5. Research-only: on-chain wallet flow and OFI, crypto-weekend → Monday, and mint/burn volume (`mintBurnUsdVolume`) as AP demand.

## Offering it to agents

- **Data SKU first.** Session state (primary open or closed, halts, `oraclePaused`, `pendingMultiplier`); live basis (quote, DEX mid, Chainlink, fee band, edge after fee); a reopen board (futures-implied expected jump per token); flow; verify. Existing routes to build on: `/api/stocks`, `/api/verify`, `/api/stocks/flow`, `/api/pools`, `/api/status`.
- **Delivery.** An MCP server plus HTTP. Payments: x402, whose Coinbase facilitator covers Base, Solana, Stellar and Polygon; chain 4663 would need a self-hosted facilitator, which is unproven. Add Stripe or API keys for everyone else. Price references: Nansen $0.01 per query; CoinGecko $35–999/month.
- **Token-gated access.** SIWE (EIP-4361) plus a balance check at a **snapshot block**. Live balance checks can be defeated with flash loans (the Beanstalk exploit).
- **Signals SKU only after counsel review.** CSA/CIRO Staff Notice 31-369 (Dec 2025) treats paid buy/sell signals as advising unless they qualify for the general-advice exemption (NI 31-103 s.8.25). Purely factual data is excluded from advising.

### Questions for counsel

1. Does a non-personalized, paid or token-gated signals feed need AMF/CSA adviser registration, and does gating defeat the general-advice exemption?
2. Could an access-gating token be a security under *Pacific Coast Coin Exchange* / CSA 46-307, 46-308 and 21-327?
3. Does serving Stock Token data or signals to people in jurisdictions Robinhood excludes (US, Canada, UK, Switzerland) create exposure for a Québec-based third party? Is geofencing or KYC needed?

## Reproduce

```bash
D=$(mktemp -d)
bash scripts/research/fetch_yahoo.sh "$D"                 # equities 1h/730d + ES/NQ/CL 15m/60d (unofficial Yahoo endpoint)
python3 scripts/research/gt_history.py "$D"                # GeckoTerminal 15m pool history (30 req/min; send a curl UA)
python3 scripts/research/gap_dca_backtest.py "$D"          # Test 1
python3 scripts/research/weekend.py "$D"                   # Test 2 (weekend list is hard-coded)
python3 scripts/research/reopen_lead.py "$D"               # Test 3
# Test 5 needs daily data in $D/yfd/<SYM>.json (interval=1d&range=5y), $D/assets.json (/rhj/assets), $D/thelma/model-targets.json
python3 scripts/research/momentum_backtest.py "$D"; python3 scripts/research/screen.py "$D"
node scripts/research/gap-recorder.mjs out.jsonl <end-ISO> # Test 4 (read-only public quote API + eth_call at latest)
```

Data gotchas: the publicnode RPC rejects historical-state eth_call without a token. GeckoTerminal 403s Python's default User-Agent. Yahoo hourly after-hours bars contain isolated bad prints. GOOGL, HIMS and SPY's main pools are stock/stock and AAPL's is stock/WETH, so their USD candles are cross rates.
