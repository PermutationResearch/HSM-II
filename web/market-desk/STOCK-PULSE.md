# Live stock dashboard (`/stocks#pulse`, `/api/stocks/pulse`)

A rolling view of what moves official Robinhood stock tokens on chain 4663, beside Robinhood's own quotes. It is built from rows the stock tape already admitted and quotes the quote client already validated; it never fetches on its own, never turns a quote into a trade and never asserts a purpose.

## Data

- `stock-pulse.mjs` keeps every admitted stock tape row by id for `STOCK_PULSE_MAX_AGE_SECONDS` (default 24 h, cap `STOCK_PULSE_MAX_ROWS`, default 5000). Re-ingesting a row replaces it, so receipt evidence upgrades "Unverified" to Claimed / Airdrop / Received in place.
- Rows arrive from every `/api/stocks/tape` composition and from a collector that reads the reference feed every `STOCK_PULSE_COLLECT_MS` (default 20 s) even when no page is open. The feed caches upstream reads and the receipt client checks at most eight receipts per tick, so the collector adds no new upstream load class.
- Quotes: each refresh appends `(generated_at, underlying mid)` per verified stock to a bounded ring (480 points). Midpoints are Robinhood bid/ask, not on-chain trades.
- Memory only. Both histories reset when the server restarts; `window.collecting_since` says when collection began.

## Payload (`stock-pulse/v1`)

`?hours=` (0 < h <= 24) narrows the view without pruning. `totals` (event counts and USD estimates by label, wallets, batches, mechanisms), `activity` (five-minute buckets), `stocks` (per token), `batches` (per transaction, strongest receipt evidence among its rows), `flows` (mechanism -> stock, events and wallets) and `quotes` (`gainers`, `losers` with their point series).

Labels fold as: `claimed`, `airdrop`, `received`, `sent`, `distributed`, `swap` (verified buy/sell), `other` (mixed, mint, burn, unknown). Mechanisms: `claim`, `airdrop`, `distribution`, `swap`, `transfer`, `unverified`.

## Charts (`stock-pulse.js`)

Inline SVG only; the page's CSP allows same-origin scripts and no library. Series colors are the validated reference palette in fixed order (claimed blue, airdrop orange, received aqua, sent yellow, distributed magenta, swap green; gray is the neutral fold for Other); text never wears a series color. Every chart has a legend, a tooltip on hover and keyboard focus, and a table view, which is also the contrast relief for the lighter hues. The window buttons (1h / 6h / 24h) refetch and re-bucket (5, 15 and 60 minutes). A failed refresh keeps the last render and says so.

The money-flow companion (bought / sold / net by stock and wallet) is `STOCK-FLOW.md`. The screener reads the same state through `quoteSeries(token)` and `activityCount(token, seconds)`; see `STOCK-QUOTES.md` for the quote momentum rules.

Checks: `node tests/stock-pulse.test.mjs`, `node tests/stock-pulse-browser.test.mjs`.
