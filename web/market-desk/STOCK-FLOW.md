# Money flow dashboard (`/stocks#flow`, `/api/stocks/flow`)

Where dollars are going in official Robinhood stock tokens: every DEX swap leg the indexer decodes for an official token is accumulated for 24 hours (memory only, `STOCK_FLOW_MAX_AGE_SECONDS`, cap `STOCK_FLOW_MAX_FILLS`), plus every mint from and burn to the zero address for those tokens (issuance).

## What it measures

- **Bought / sold / net** per interval, per stock and per wallet, from the observed swap legs' USD estimates (the leg's quote token priced through the stablecoin anchors). Unpriced legs are counted, not valued.
- **Most bought, most sold, net delta** rankings, share of volume, buy share, top-3 concentration.
- **Δ vs prior hour**: net of the last hour against the hour before, per stock.
- **Live flow by stock** (the board at the top): per stock, estimated net over the last 5 minutes, 15 minutes and hour from every observed leg (verified or pending), 15-minute buy pressure, a 2-hour sparkline of net per five minutes, change against the prior 15 minutes, the largest 15-minute print, and a ticking time since the last leg. Sortable; quiet stocks are hidden unless the filter is unticked. Verified net stays its own column. Payload: `stocks[].live` (`m5`, `m15`, `prev_m15`, `h1`, `series`, `largest_m15`) and top-level `live`; both are relative to `generated_at`, not the selected window.
- **Top wallets · inflow / outflow**: ranked by estimated in / out USD over every observed leg, verified or pending, with a "Verified: n of m" column (`top_observed_in`, `top_observed_out`). Verified-only `top_buyers` / `top_sellers` stay in the payload; the page falls back to them when the observed fields are absent. Wallets are transaction senders or inferred counterparties, never authenticated owners.
- **Issuance**: mints and burns priced at the current Robinhood midpoint; "none observed" when the window holds none (a closed market shows none).

## What it is not

Sampled blocks on a free public RPC, so not complete chain volume; observed estimates, never verified spending; not Robinhood app order flow, which does not settle through these pools. `verified_trades` counts legs with a verified pool and wallet settlement; everything else is observed only.

`?hours=` (0 < h <= 24) narrows the view. Payload `stock-flow/v1`: `totals`, `buckets` (five minutes), `stocks`, `most_bought`, `most_sold`, `net_delta`, `top_buyers`, `top_sellers`, `issuance`, `note`.

Charts share `stock-viz.mjs` (inline SVG, one unit per CSS pixel, tooltip on hover and focus, table views). Colors: bought blue `#2a78d6`, sold red `#e34948`, the validated diverging pair. `stock-pulse.js` still carries its own copy of the helpers; folding it onto `stock-viz.mjs` is a follow-up.

Checks: `node tests/stock-flow.test.mjs`, `node tests/stock-flow-live.test.mjs`, `node tests/stock-flow-browser.test.mjs` (without the Playwright browser cache, set `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to an installed Chrome).
