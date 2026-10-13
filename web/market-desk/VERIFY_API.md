# Verify API (`verify/v1`)

One token address in, one conservative verdict out. Public, read-only, CORS-enabled.

```
GET /api/verify/0x<40 hex>              -> verify/v1
GET /api/verify?addresses=a,b,...       -> verify/v1-batch   (max 25, deduped)
GET /api/verify/0x<40 hex>/badge.svg    -> SVG badge for <img>, cached 60s
```

## Human page

The same verdict, readable: `GET /verify/0x<40 hex>` (and `GET /verify` for a lookup box). Server-rendered, no script, colour-coded, with the evidence in sentences, the badge, and links to dexscreener / blockscout / raw JSON.

## Verdicts

| verdict | means | rule |
| --- | --- | --- |
| `verified-equity` | a Robinhood tokenized stock/ETF | exact address and chain 4663 match in Robinhood’s current official asset directory; interface and pause checks control oracle availability separately |
| `verified-stablecoin` | on the operator's stablecoin allowlist | address matches `TRUSTED_ANCHORS`; a metadata mismatch is reported in `identity.evidence`, not hidden |
| `impersonation-risk` | shares a ticker with an officially listed issuer contract and is not one | e.g. `I BUY MEMES` calling itself `IBM` beside `IBM • Robinhood Token` |
| `unverified` | nothing proven either way | most memecoins. **Not "fake" -- unknown.** Nine contracts named `RUFUS` with no verified peer are all `unverified` |

## What a verdict does and does not prove

- Stock identity comes from exact chain/address membership in [Robinhood’s official directory](https://api.robinhood.com/rhj/assets), documented at [Stock Token APIs](https://docs.robinhood.com/chain/stock-token-apis). Stablecoin identity uses a configured address allowlist. Names, tickers and compatible interfaces are not stock issuer evidence.
- `price.mark_usd` is the median of recent observed trades; `price.oracle` is a Chainlink round with `round_id`, `updated_at`, `stale` against the feed heartbeat. Both are observations from one hosted RPC -- **provider testimony, not proofs**. `trust_note` says so on every response.
- `canonicality_of_last_trade` is `unconfirmed` / `safe` / `finalized` per the chain's served tags, and `null` if the token has not been seen trading.
- `probe` tells you how the verdict was produced: `live` (contract probed now), `cached` (within 60 s), `skipped-budget` (the global probe budget was spent; held facts only, not cached), `disabled` (indexer running offline).

## Response shape

```json
{
  "schema": "verify/v1",
  "token": "0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619",
  "symbol": "IBM", "name": "IBM • Robinhood Token", "decimals": 18,
  "verdict": "verified-equity",
  "identity": { "kind": "robinhood-equity", "evidence": ["contract answered uiMultiplier()=1 and oraclePaused()=false", "..."] },
  "ticker": { "symbol": "IBM", "shared_by": 2, "dominant": true, "tag": "9619" },
  "price": { "mark_usd": 236.06, "mark_kind": "trade_median", "oracle": null, "execution_vs_oracle_pct": null },
  "canonicality_of_last_trade": "unconfirmed",
  "seen_trading": true,
  "trust_note": "stock identity from the official Robinhood directory; stablecoins from a configured allowlist; prices are observations from one hosted RPC (provider testimony), not proofs",
  "generated_at": 1788600000, "cache_ttl_seconds": 60, "probe": "live"
}
```

The top-level key set is frozen by test; a change is a schema bump.

## Limits

- Per client: `VERIFY_RATE_PER_MIN` (default 60) -> `429` with `retry-after`.
- Global live probes: `VERIFY_PROBES_PER_MIN` (default 20). Each never-seen address costs 2-4 RPC calls from the indexer's own budget; past the cap you get `probe: "skipped-budget"` rather than a starved indexer.
- Batch: `VERIFY_BATCH_MAX` (default 25).
- Behind a reverse proxy set `TRUST_PROXY=1` so limits key on `x-forwarded-for`.

## Badge

```html
<img src="https://<host>/api/verify/0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619/badge.svg" alt="IBM: verified equity">
```

Green = verified, red = impersonation risk, grey = unverified. Symbol text is clamped and XML-escaped; the badge never carries script.

## `pools` (added 2026-09-05, additive)

Where the token traded in this indexer's window, from decoded swap legs. Sits
beside the verdict; the verdict's own keys are unchanged.

```json
"pools": {
  "count": 5,
  "window_usd": 4110.52,
  "dominant_share_pct": 71.3,
  "price_spread_pct": 0.84,
  "listed": [
    { "pool_id": "0x57d7dea3…", "venue": "v4", "hops": 1, "trades": 12, "usd": 2930.11, "share_pct": 71.3, "last_price": 0.002824, "last_ts": 1788637413 }
  ],
  "note": "pools observed in this indexer's window from decoded swap legs; a route lists every pool it crossed"
}
```

- `pool_id` is a v4 PoolId or a v3 pool address; a route joins every pool it
  crossed with `+` and reports `hops`.
- `price_spread_pct` is the spread between the pools' last observed prices
  (null with fewer than two priced pools). A split market is a reason to
  distrust any single "market price".
- Empty (`count: 0`) when the token has not traded in the window.

## Official stock catalog

The server loads a captured primary-source snapshot from `data/official-stocks.json`, persists successful refreshes atomically to `runtime/official-stocks.json`, and refreshes the fixed official HTTPS endpoint on startup and every four minutes after success, retrying failed refreshes after one minute. Failed, empty or malformed responses preserve the last successful snapshot and its original timestamp. Snapshots older than 24 hours suspend verified admission until a successful refresh. This freshness limit is an application policy, not a Robinhood guarantee.

`identity.issuer` contains the source URL, chain, exact address, canonical symbol, decimals, asset status and fetch timestamp, or null. `/api/stocks` returns officially authenticated `rows` separately from unauthenticated `candidates`, and includes catalog source, age and refresh errors in `coverage.catalog.official`. Only authenticated rows enter new portfolio selections, stock-specific sizing and stock-buyer qualification. Legacy `runtime/issuers.json` records remain candidates. Published membership does not guarantee tradability or fresh prices; `asset_status`, observed executions and oracle status are independent.

Tests can isolate the seed/cache using `OFFICIAL_STOCK_SEED_PATH` and `OFFICIAL_STOCK_CACHE_PATH`; an empty value disables that file. The remote source is deliberately fixed.
