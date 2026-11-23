# Agent API (MCP)

`POST /mcp` is a read-only [Model Context Protocol](https://modelcontextprotocol.io) endpoint for AI agents. It serves the same public Robinhood Chain (chain id 4663) data as the `/api` routes, trimmed per tool so answers stay small. There are no keys, no wallets and no orders.

## What this covers and what it doesn't

- **This server:** on-chain and public-feed data. That means Robinhood stock tokens on Robinhood Chain, every decoded swap, money flow, candles, any wallet's token holdings and observed trading record, token verification, pools, and the Hyperliquid feeds.
- **Robinhood's agentic trading MCP** (`https://agent.robinhood.com/mcp/trading`): the owner's brokerage accounts, positions, orders, watchlists, options and Robinhood Crypto. Agents connect to it directly; this server never calls it. Its tools have no Robinhood Chain data, so the two complement each other.

## Connect

Streamable HTTP, stateless, JSON responses (no SSE stream, so `GET /mcp` returns 405). Supported protocol versions: `2025-11-25`, `2025-06-18` and `2025-03-26`.

```sh
claude mcp add --transport http robinhoodtrenches http://127.0.0.1:8123/mcp
```

For another client, use the same URL with HTTP transport. On a public deployment, replace the host with `PUBLIC_ORIGIN`.

## Limits

- `MCP_RATE_PER_MIN` (default 60) requests per minute per client; 429 with `retry-after` beyond it.
- `get_wallet_holdings` reads the chain for each new address: at most `MCP_WALLET_LOOKUPS_PER_MIN` (default 20) new addresses per minute across all clients. Repeat lookups within 60 s are cached and free.
- Request bodies up to 64 KB. Browser callers must come from this site's own origin (DNS-rebinding protection); non-browser clients send no `Origin` and are unaffected.
- One JSON-RPC message per POST; batches are refused.

## Tools

Every tool is annotated `readOnlyHint: true`. Lists take `limit` and default to a few dozen rows.

| Tool | Returns | Robinhood MCP analog |
|---|---|---|
| `check_research_data` / `find_research_rules` | Coverage and up to 10 already-exported candidate rules; no new search is launched. | — |
| `get_research_heuristics` / `score_research_rule` | Selected rule and forward status, or the stored score of a candidate ID; no arbitrary scoring. | — |
| `get_research_report` | Latest deliberately exported aggregate paper research: rule, coverage, cost model, holdout, forward monitoring and limitations; never reads the private journal. | — |
| `get_chain_status` | Chain head, ingestion lag, capture coverage, finality, source health. Call first. | — |
| `search_stock_tokens` | Official stock tokens by ticker or company name. | `search` |
| `get_stock_token_screener` | Ranked stock tokens: Robinhood quote, Chainlink oracle, last trade, quote moves, volatility, observed flow. | `get_scans` / screeners |
| `get_stock_token_quotes` | Full detail for up to 20 stock tokens. | `get_equity_quotes` (≤20) |
| `get_stock_token_candles` | OHLCV from observed swaps, 1m/5m/15m/1h, up to 24 h. | `get_equity_historicals` |
| `get_stock_token_tape` | Stock-token activity rows with evidence labels (`local` or provider `reference`). | — |
| `get_stock_token_flow` | Observed in/out flow: totals, live 5m/15m/1h, per stock, top wallets, mint/burn issuance. | — |
| `get_stock_token_pulse` | Every stock-token event bucketed by time, stock and mechanism. | — |
| `get_tape` | Latest decoded swaps (all tokens) with canonicality. | — |
| `get_large_trades` | Swaps ≥ $10,000. | — |
| `get_token_candles` | OHLCV for any token from the swaps held in memory (often under an hour). | `get_crypto_quotes` (closest) |
| `get_token_trail` | One token's buyers and sellers in order, with entries, exits and PnL. | — |
| `get_market_view` | `tokens` (most traded), `flow` (lead wallet and followers), `radar` (new tokens). | — |
| `get_tape_observation` | Swap aggregates over 2m/12m/1h/24h from the durable capture. | — |
| `get_wallet_holdings` | Any wallet's stock-token and platform-token balances, valued at Robinhood quote midpoints. | `get_equity_positions` (on-chain) |
| `get_wallet_trading` | One wallet's observed fills, volume, PnL, win rate, open bags and closed trades. | `get_pnl_trade_history` (on-chain) |
| `get_top_traders` | Wallets ranked by volume, PnL, fills or win rate. | — |
| `get_closed_positions` | Recent buy-then-sell round trips with hold time and PnL. | — |
| `verify_tokens` | Real ticker or impersonator? Verdict and evidence for up to 25 addresses. | — |
| `get_pools` | Pools on reviewed Uniswap v2/v3/v4 deployments, with admission proof. | — |
| `get_market_snapshot` | The block that prices and balances refer to. | — |
| `get_reference_feed` | rhtrenches.com tape and per-token risk flags (drained, honeypot, parked), provider-labelled. | — |
| `get_hyperliquid_large_fills` | Hyperliquid fills ≥ $10,000 with position effect. | — |
| `get_hyperliquid_books` | Tracked large-wallet books and events. | — |
| `get_hyperliquid_forecast` | A public bull/bear list (third-party opinion). | — |

Not covered here, because the data is private or not on-chain: brokerage accounts, watchlists, options, orders and alerts. Use Robinhood's MCP for those.

## Reading the numbers

- **Stock tokens** are admitted only by an exact chain-and-address match in Robinhood's `/rhj/assets` directory. Prices are per token, and a token can represent a multiple of a share (see the multiplier fields).
- **Observed values:** USD amounts from swaps are observed estimates. Few legs are settlement-verified, and a missing value is `null`, never zero.
- **Candles** use `usd / amount` of each swap: a DEX trade price, not a Robinhood quote. An interval with no priced swap has no candle.
  - **One pool per series.** A token's pools can trade at very different prices, so mixing them draws wicks nobody could trade. By default a series comes from the pool with the most USD volume in the window. `pools` lists every pool seen; pass `pool` to pick one, or `"all"` to mix them.
  - **Priced swaps only.** Only swaps against USDG or WETH count. Swaps against other tokens take their USD value from that token's own, often thin, pool, so they are counted in `excluded_fills` and not priced.
- **Wallet PnL** is FIFO accounting of the swaps this server observed. Opening inventory, transfers and gas before observation are unknown; see `accounting_basis` and `economics_complete`.
- **Provider data** (`get_reference_feed`, `source: reference`) is the provider's claim, never local evidence.
- **Windows:** the swap capture keeps the last 100,000 blocks (a few hours). Flow, pulse and candle windows are in memory, so they restart empty when the server restarts.

## Example

```sh
curl -s http://127.0.0.1:8123/mcp -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_stock_token_quotes","arguments":{"symbols":["NVDA","TSLA"]}}}'
```
