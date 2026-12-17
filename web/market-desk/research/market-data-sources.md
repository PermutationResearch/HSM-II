# CoinGecko and Yahoo ingestion

The private workspace discovers CoinGecko and yfinance through the source manifests. The model calls bounded research tools; the existing collector/evidence journal retains their results. No external tool or Python interpreter is exposed to the model.

## CoinGecko

- `search_coingecko_coins` resolves names/symbols to stable coin IDs.
- `get_coingecko_quotes` batches up to 100 IDs in one HTTP request.
- `get_coingecko_history` reads sampled prices for one coin, up to 365 days. These are not OHLC candles.

The keyless endpoint works where CoinGecko permits it. Configure `COINGECKO_DEMO_API_KEY` or `COINGECKO_PRO_API_KEY` in the service environment for the corresponding plan. Keys travel in headers, never tool arguments or stored URLs. `COINGECKO_API_KEY` is accepted as a Demo-key alias. The adapter does not purchase a plan.

Identical requests share one fetch. The bounded memory cache retains quote requests for 60 seconds on public/Demo or 20 seconds on Pro, history for 60 seconds and search for five minutes. Provider limits can be stricter. The local ceiling is conservative: 10 requests/minute keyless, 30 with a key. A 429 honors Retry-After; failures never become successful empty results, and there is no automatic retry/crawl. Node's default fetch reuses its connection pool.

Each price row carries `source_as_of` from CoinGecko's `last_updated_at`; missing update times remain null. `observed_at`/`fetched_at` describe retrieval. Currency and percent units are explicit. A cache hit keeps all original times. Missing coin IDs are listed as partial coverage.

## Yahoo Finance / yfinance

`get_series` continues using the direct Yahoo chart reader. Identical concurrent reads share one request, with a 15-second memory cache. The workspace shares that reader with factor studies and the V-Lab reference-price lookup. Existing series IDs and price-adjustment conventions stay compatible. Cached retrieval times and source quote times pass through `get_series` unchanged.

`get_yfinance_market_data` uses the actual Python yfinance library for batches of up to eight tickers, explicit start/end dates or a trailing window. It reads four symbols concurrently. Daily history supports explicit older start dates, such as SPY since 2010; hourly reads are limited to the recent 729 days. End dates are exclusive. Prices use each symbol's currency, and `adj_close` is separate from OHLC (`auto_adjust=False`). Current-vintage Yahoo history can be revised; it is not a point-in-time archive.

Set `RESEARCH_YFINANCE_PYTHON` to an existing interpreter with yfinance installed. The host also accepts `THELMA_RESEARCH_PYTHON`, then checks the existing local `~/alloiq-replica/.venv/bin/python3`. This integration was exercised with yfinance 0.2.65; it does not modify that shared environment. Missing interpreters or dependencies produce an explicit failure.

One app-owned Python child imports the library while the workspace starts, without fetching market data. It stays warm until the workspace closes. Its cookie/timezone cache lives in `<research-home>/source-caches/yfinance` with private permissions. This avoids repeated Python imports, cookie negotiation and timezone lookups. Identical batches coalesce; successful complete batches cache for 30 seconds and retain their original timestamps. Partial/error batches are not cached. One distinct batch runs at a time; additional distinct requests report busy, rather than piling up behind it. Import and batch timings accompany successful results. The child accepts only the validated JSON read protocol, not arbitrary code.

Yahoo/yfinance is unofficial personal-research data, subject to availability, delays and Yahoo's terms. Neither this integration nor CoinGecko REST promises exchange-level real-time latency. CoinGecko's paid WebSocket service is a separate transport and is not enabled here.

## Checks

`node web/research/scripts/source.mjs check coingecko` and `check yfinance` exercise source contracts. Focused tests also cover warm-worker reuse, cache isolation, source-time propagation and evidence reopening. Runtime measurements belong in a dated review with actual response times, windows, versions and errors; cache latency must be reported separately from network latency.
