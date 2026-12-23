# London Strategic Edge: personal research

Provides instrument search, daily/weekly/monthly price history, macro series search, and observation/yield history.
Uses the official [LSE Data 3.0 API](https://github.com/londonstrategicedge/lse-data/blob/main/docs/api.md) directly;
no Python package or browser scraping is needed.

## Configure

Create a free personal key on the [Data page](https://londonstrategicedge.com/data/).
Set `LSE_API_KEY` in the research server's environment, or save the key alone in
`<research-home>/credentials/lse-api-key`. The credentials directory should be `0700` and the file `0600`.
`LSE_API_KEY_FILE` may name a different local file. Never paste a real key into a chat, command argument,
repository, URL, browser bundle, or test fixture. The adapter reads it lazily and sends it only in `X-API-Key`.
The research home is `RESEARCH_HOME`, then `MARKET_DESK_HOME`, then `~/.market-desk`.

## Ask the chat

- “Search London Strategic Edge for Apple stock history.”
- “Read LSE AAPL daily prices from January 1 to October 31, 2026, in us_stocks.”
- “Find LSE inflation series for Canada.”
- “Read LSE US10Y yield history for 2025.”

The search tools return catalogue codes and the history tools read those exact codes. These tools return
evidence rows for the chat's existing table/chart handling. They do not replace the default `get_series`
provider or silently import LSE data into the existing series backtest store.

## Meaning and limits

LSE's own market prices are proprietary derived prices, not guaranteed exchange prints. Adjusted candles
are split-adjusted prices and volumes, not total returns. The price endpoint does not supply currency units;
the adapter does not guess them. BTCUSDT is USDT, not USD. Daily/weekly/monthly rows retain both their UTC
timestamp and exchange session date.

Macro units and frequency come from an exact catalogue lookup. Observation dates are not publication times.
History may be revised; it is not an archived vintage of what was known on a past date. Missing values remain
null and negative macro values remain negative. Each result carries its request URL, retrieval time, raw-body
hash, coverage and truncation; exports also verify LSE's checksum and row count. These hashes identify the
retrieved bytes, not independent truth.

Requests use a 20-second timeout and 4 MiB cap, without automatic retries. Prices use one export, at most ten
years and 10000 received candles. Macro reads use two requests, at most 100 years and 40000 observations.
Both return at most 5000 rows and mark truncation. Search pages return at most 50 items. Narrow a refused
window or continue a truncated one explicitly. No paid exchange feeds, live data, options or release calendar.

The [data licence](https://londonstrategicedge.com/licence/) permits an AI assistant working for one person's
own research. Company use, hosted products serving others and redistribution require separate permission.
Keep credentials and retained data in the owner's research home. No real vendor dataset is included in the tests.

Check: `node web/research/scripts/source.mjs check london-strategic-edge`.
