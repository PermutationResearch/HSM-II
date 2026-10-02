# Robinhood Chain stock tokens: arbitrage and basis routes

Date: 2026-09-30. Status: research note backing the `stocks` lane of `tools/perps-arb-scanner`. Items marked **probed** were called live from this machine on this date; everything else cites its source. Not legal or investment advice.

## Question

The Backpack ↔ Meteora scanner (Codex thread "Build cross-chain hybrid perps", 2026-09-28) finds cross-venue gaps for crypto. Can the same product cover the tokenized stocks on Robinhood Chain, and which of those routes are real arbitrage?

## Answer

Yes, with one important split:

| Class | Route | Settlement | Status in the scanner |
|---|---|---|---|
| A | The same stock token in two Robinhood Chain pools (Uniswap v4 ↔ v4, v4 ↔ v3) | `atomic`: one transaction, so a profit guard can enforce it | Implemented |
| C | Robinhood token ↔ Hyperliquid HIP-3 perp (`xyz:AAPL`) | `basis_hedge` | Implemented |
| C | Robinhood token ↔ Backpack equity perp (`AAPL.US_USDC_PERP`) | `basis_hedge` | Implemented |
| C | Hyperliquid perp ↔ Backpack perp | `basis_hedge` | Implemented, as a by-product |
| C | Robinhood token ↔ xStocks on Solana (AAPLx via Jupiter/Raydium), Ondo tokens, Lighter/Aster perps | `basis_hedge`, different issuer or venue | Not implemented |
| B | The same Robinhood token on another chain or venue | none exists | The assets API lists chain 4663 deployments only, and the bridging docs do not cover stock tokens |

Only Robinhood's Authorised Participant can mint or redeem the tokens (docs.robinhood.com/chain/stock-tokens). So for anyone else, every token ↔ other-instrument trade is a **basis trade**: nothing forces convergence. Funding, the weekend closure of the underlying, and `currentMultiplier` changes all move the basis. Only class A is arbitrage in the strict sense.

## Verified primitives (Robinhood Chain, chain id 4663)

| Item | Value | Source |
|---|---|---|
| Public RPC | `https://rpc.mainnet.chain.robinhood.com` (rate-limited; `eth_getLogs` spans ≤ 10,000,000 blocks; busy spans time out) | docs.robinhood.com/chain/connecting; **probed** |
| Uniswap v4 PoolManager | `0x8366a39cc670b4001a1121b8f6a443a643e40951` | developers.uniswap.org v4 deployments |
| V4Quoter | `0x8dc178efb8111bb0973dd9d722ebeff267c98f94` | same; **probed** (`eth_getCode`) |
| StateView | `0xf3334192d15450cdd385c8b70e03f9a6bd9e673b` | same |
| Uniswap v3 factory / QuoterV2 | `0x1f7d7550b1b028f7571e69a784071f0205fd2efa` / `0x33e885ed0ec9bf04ecfb19341582aadcb4c8a9e7` | developers.uniswap.org v3 Robinhood Chain deployments |
| UniswapInterfaceMulticall | `0x282a3c4d320cc7f0d5eaf56b8029e4b88338f0a3` | same |
| USDG (6 decimals) | `0x5fc5360D0400a0Fd4f2af552ADD042D716F1d168` | docs.robinhood.com/chain/contracts |
| Token registry | `GET https://api.robinhood.com/rhj/assets`: about 195 assets, 18 decimals, `currentMultiplier`, `pendingMultiplier` | **probed** |
| Reference quotes | `GET https://api.robinhood.com/rhj/prices`: `tokenBid`/`tokenAsk` are multiplier-adjusted | **probed**; reference only |

On 2026-09-30, AAPL/USDG had 80+ v4 pools, mostly empty or spam at absurd fees. The scanner ranks candidates by in-range liquidity and drops pools priced more than 15% away from the reference. For AAPL it selected v4 `0xc748…8fdb` (0.30%), v3 `0xAae0…2d6D` (0.05%), and hooked v4 `0xa234…0147`. These match DexScreener's three largest USDG pools (about $741k, $321k, and $241k).

## Perp venues

- **Hyperliquid HIP-3 `xyz`:** `POST https://api.hyperliquid.xyz/info` with `{"type":"l2Book","coin":"xyz:AAPL"}` for books and `{"type":"metaAndAssetCtxs","dex":"xyz"}` for funding and marks. Funding is hourly. `xyz` lists `SP500`, not `SPY`, so SPY has no Hyperliquid leg. **Probed.**
- **Backpack:** `GET /api/v1/depth?symbol=AAPL.US_USDC_PERP` returns both sides ascending. `/api/v1/markPrices` returns `fundingRate`. Equity perps exist for AAPL, TSLA, NVDA, SPY, QQQ, MSFT, HOOD, AMZN, META, GOOGL, and others. **Probed.**
- **Share conversion:** one token represents `currentMultiplier` shares, so the scanner hedges `size × multiplier` shares. Tokens with a pending multiplier change are excluded from perp routes.

## First live observations (2026-09-30, about 03:00–03:20 ET, overnight session)

- Class C: token ↔ perp gross edges of 0–7 bps at 1 and 10 tokens, before perp taker fees, gas, and funding. Perp taker fees are a few bps per leg, the same order as these edges. Fee tiers were not configured, so `net_edge_quote` stayed `null` and none of these count as profitable signals.
- Class A: no pool ↔ pool edge at 1 or 10 tokens in the sampled window. The v3 and v4 pools stayed inside each other's round-trip fees, which is consistent with others already arbitraging them. The robinhoodtrenches-clone swap decoder already sees cyclic arbitrage transactions on this chain (its `v4_cyclic_routes` counter).
- The sample is too short to generalize. Weekends, when the underlying is closed and the DEX keeps trading, and the Sunday 20:00 ET reopen are the windows worth recording. See the 2026-09-23 session-gap study in `website-clones/robinhoodtrenches-clone/claudedocs/AGENT_STRATEGY_RESEARCH_2026-09-23.md`.

## Eligibility

- Robinhood stock tokens are not offered to US persons. Robinhood's Canadian chain page says sales are subject to restrictions in Canada, the UK, and Switzerland (robinhood.com/ca/en/chain/).
- Kraken does not offer xStocks in Canada (support.kraken.com/ca/articles/xstocks-availability).
- trade.xyz excludes US persons and other restricted jurisdictions (docs.trade.xyz/legal-and-disclaimers). Its position on Canada is unverified.
- Backpack equities in Canada: unverified.

Reading public prices is unaffected. Trading, or selling signals to others, needs counsel first. The 2026-09-23 study already flagged CSA/CIRO 31-369 for signal products.

## Not done

- Execution: no signing, routing, or inventory code, by design.
- xStocks, Lighter, and Aster legs, and WETH, ETH, and cross-stock pools (for example AAPL/SPY).
- Funding-adjusted carry. Funding rates are recorded in each signal's `detail` but are not netted into the edge.
- Real fee tiers and gas. Until an operator configures verified values, `net_edge_quote` stays `null`.
