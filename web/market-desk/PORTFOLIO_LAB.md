# Portfolio Lab

Open `/portfolio` on the running clone, or choose **Add to portfolio** beside a stock in `/stocks`. This is a local allocation model, not an account connection or order-entry system.

## Workflow

The top tabs separate **Choose portfolio**, **My portfolio**, and **Saved portfolios**. Selecting an approach or opening a saved version goes directly to **My portfolio** in the same browser tab. Each view has a URL fragment; Back/Forward and arrow-key tab navigation work without discarding edits.

1. Enter the total portfolio value, including cash.
2. Choose **Investing** or **Intraday trading**, then use an approach. Only the two relevant approaches are shown. **How it works** exposes each rule, its limitations, data timestamp and exclusions.
3. Review the planned holdings in dollars and percentages, cash, largest holding, and the dollar impact of a market shock. Save a version when ready.

The detailed worksheet is optional. **Edit holdings** opens starting and target weights, sector tags and individual shocks. **Change stress test** opens market/sector shocks and concentration limits. Position sizing and detailed calculations have labeled expandable sections. Saved versions and JSON import/export live in **Saved portfolios**. The screener handoff opens the appropriate editing or sizing tool automatically.

**Adjust model limits & compare approaches** controls candidate previews only; choose an approach again to apply these settings. Editing the current portfolio's stress assumptions updates its preview immediately. Existing calculation and save formats are unchanged. No model is automatically selected on a fresh visit.

## Allocation-rule library

The library replaces fixed demo baskets with four distinct rules inspired by [THELMA's public portfolio workflow](https://www.thelmafinance.com/portfolio). These are original, unbacktested allocation rules, not copied THELMA holdings or return forecasts.

| Model | Objective / horizon | Allocation rule |
| --- | --- | --- |
| Market benchmark | Investor reference, months to years | Put the requested investment budget in the unique verified SPY token, keeping the rest in cash. Explicitly exempt from single-stock/sector caps. |
| AI value chain | Investor thesis, months to years | Budget equal thirds to chips, cloud and software; divide each sleeve equally among its available verified candidates. Apply single-stock and economic-sector caps. Require a candidate in every sleeve. |
| Momentum leaders | Tactical intraday | Require positive 5m/15m returns, volume ratio ≥1, positive fresh minute volatility and at least three stocks sharing an endpoint. Choose the newest qualifying cohort, rank by 15m return, and equally budget up to five. |
| Inverse-volatility basket | Tactical intraday | From the same fixed single-stock universe, choose a fresh aligned cohort of at least three and budget proportional to 1/volatility. This is not covariance-based risk parity. |

The UI lets users set maximum investment, single-stock and sector caps, and a common market shock. All previews use the current entered portfolio value, not a forced $10,000 reset. The comparison shows holding count, residual cash, largest holding/sector and hypothetical P/L under the same market shock. Caps reduce allocations proportionally without redistributing the remainder; cash may exceed the initially requested minimum.

Tactical models require positive measured 1m volatility and observations no older than 180 seconds, without a manual fallback. They additionally cap planned losses at 0.5% of capital per holding and 3% aggregate using max(2%, 2 × minute volatility × √15) as an explicit stop assumption. Holdings at other timestamps are excluded rather than mixed. The investor models do not use intraday volatility as a long-term risk estimate.

Every card exposes its objective, rule, tradeoff, review guideline, eligibility and exclusions. Load recomputes eligibility before replacing the draft. Valid existing work is saved as a version first; invalid drafts or failed backups prevent replacement. New models start from cash (current weights 0) so the deployment preview does not pretend to know actual holdings. Older saved model schemas remain supported.

The exported `exampleOrigin` retains the rule, inputs, generated timestamp, evidence and measured observations used to build the allocation. Those observations are historical provenance, not an ongoing live recommendation. Rebuild to refresh selections.

## Calculation contract

- Position amounts use the entered capital and weights. No market price is needed to model dollar allocation changes, and no executable token quantity is implied.
- Position change = capital × (target weight − current weight) / 100.
- Current and target cash = 100% minus their respective stock weights.
- Turnover = half the absolute weight changes across stocks **and cash**. Moving from all cash to 60% stock therefore gives 60% turnover.
- Scenario shocks are additive: market + matching sector + individual stock. A combined shock below −100% is rejected. Cash remains unchanged.
- Scenario contribution in percentage points = target weight × combined shock / 100. Portfolio scenario change is the sum of those contributions.
- Largest/top-five weights and sector exposure use total portfolio capital. HHI and effective holding count normalize over invested stocks and exclude cash; they describe concentration, not historical covariance or diversification benefits.
- Invalid input blocks calculations and saving. The math core is `portfolio-model.mjs`, shared by browser calculations and deterministic tests.

## Persistence and provenance

Models use schema `portfolio/v1`. Contract addresses identify holdings; tickers are display labels. Saved models and the valid draft live in this browser's local storage under `rh-portfolio-models/v1` and `rh-portfolio-draft/v1`. They are specific to the browser and origin (including the port). JSON export provides a portable backup. Import is validated before replacing the current model.

The stock catalog comes from `/api/stocks`; it is the indexer's known contract-checked universe, not a complete equity listing. Models remain editable when the catalog is unavailable. Model inputs are not sent to a portfolio server.

The screener now computes short-window momentum and one-minute realized volatility from retained observed fills. Long-horizon historical performance, daily/annual volatility, correlation, factor attribution, forecast returns, trading fees, taxes, and execution slippage are not calculated. They require separate historical evidence or explicit cost assumptions.

## Intraday discovery and risk budgeting

The useful workflow is to find a moving stock in `/stocks`, calculate a position ceiling from explicit assumptions, then use **Size in Portfolio Lab** to evaluate the holding alongside the rest of the model. The handoff adds/selects a holding without applying an allocation. Portfolio Lab uses the model's own capital and risk settings, which must be reviewed before applying a suggestion.

The screener provides sortable 5m/15m/60m price changes, a 5m volume ratio, one-minute realized volatility, and independent dollar position ceilings. Filters select rising or falling 5m + 15m momentum, or volume at least 1.5 times the preceding five minutes. Missing/stale metrics do not enter those filters. Every row's ceiling is independent: adding all ceilings together does not form a portfolio.

Screener sizing defaults to **Require measured volatility**. Without fresh sufficient volatility it shows no dollar ceiling. **Manual what-if** is an explicit alternative that ignores measured volatility and uses the entered stop; identical assumptions naturally produce identical ceilings. Missing metrics show their consecutive-minute requirement or a stale-data explanation. Even measured mode can produce equal ceilings when the manual stop floor, position cap, or cash cap is binding; the binding limit is displayed.

`stock-intraday.mjs` uses completed event-time minute buckets, each with up to 11 recent price observations whose median is the minute price. Only contract-checked equities allocate these buckets in production; each token retains at most 120 minutes. Eviction and analytics rebuilds also clear this history. History is not a separate durable daily-price database, so after restart the series must warm up beyond any retained replay observations.

- N-minute momentum = (latest completed-minute median / median N minutes earlier − 1) × 100, requiring all N+1 consecutive priced minutes.
- A last actual price more than 180 seconds old invalidates numeric intraday signals. The endpoint and observed consecutive-minute coverage are exposed. Estimated or unknown timestamp provenance is disclosed.
- Volume ratio = USD observed in latest five completed buckets / USD in preceding five. All ten buckets must exist with complete USD economics and a positive denominator. This is not time-of-day relative volume or complete exchange volume.
- Volatility = sample standard deviation of up to 60 consecutive one-minute log returns × 100, requiring at least 15 returns. No gaps are interpolated. It is not annualized volatility.
- Intraday sizing uses stop distance = max(user floor, 2 × one-minute volatility × √15). This assumed 15-minute scaling is not a calibrated confidence interval.
- Independent size % = min(100 × risk % / effective stop %, position cap %, available cash %). Planned loss in USD = capital × size % × stop % / 10,000.
- Portfolio suggestions additionally respect remaining sector capacity and the combined planned-risk budget after accounting for all other target holdings. Applying changes only the selected holding. Aggregate planned stop exposure is the sum of target weight × effective stop / 100; it is not covariance risk or VaR. Stops can be exceeded by gaps and slippage.

Portfolio intraday sizing requires fresh sufficient volatility for the selected holding and every other invested holding. Missing or stale data disables Apply and leaves combined risk unavailable when any invested exposure is unknown. Zero-weight holdings do not consume the combined risk budget; they still require measurements before intraday sizing. Choose **Investor / manual downside** explicitly to calculate from an assumed stop. Missing-data blocks do not invalidate the portfolio draft or its shock scenarios.

Risk assumptions are saved in optional `riskBudget`; older models use defaults of 0.5% risk per holding, 2% stop floor and 3% total planned risk. Measured volatility is transient and must be refreshed from the catalog rather than saved as a perpetual live value. The investor/manual method uses the entered downside assumption without scaling intraday volatility into a long-term forecast.

## THELMA evidence boundary

Public `/data/model-targets.json`, `/data/market.json` and `/data/brief.json` inspected September 7, 2026 identify their snapshot as **September 3 premarket**, built at `2026-09-03T12:08:57+00:00`. They describe volatility-targeted sizing, target deltas and buffers, plus daily/longer-horizon market context. Those are useful product ideas, but that dated snapshot is not an intraday feed for this screener. This implementation uses original risk-budget formulas and local observed trades; it does not copy THELMA recommendations or reinterpret its daily metrics as current minute data.

## Visual system

Portfolio Lab retains the shared Windows 98 desktop, title bar, beveled frame, menus and taskbar. Its content area uses Geist and Geist Mono with a restrained industrial layout: fine grid lines, square controls, compact typography and monochrome surfaces. Page-specific fonts and color tokens are scoped to `.portfolio-content`. Top-level views, keyboard navigation, portfolio calculations and saved model schemas are preserved.
