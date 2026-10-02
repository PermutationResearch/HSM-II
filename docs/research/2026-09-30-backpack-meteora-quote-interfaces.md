# Backpack and Meteora quote interfaces for an arbitrage scanner

**Research/access date:** 2026-09-30  
**Scope:** Public market data and first-party quote/state interfaces for a read-only Rust scanner. No credentials, venue contact, order submission, or live depth measurement was used.

## Recommendation

Start the shadow scanner with Backpack's full depth feed and Meteora DLMM. Both have a usable size-aware local quote path: walk Backpack's current book levels and call Meteora's first-party Rust DLMM quote function over decoded on-chain state. Keep the pool list allowlisted and reject stale or sequence-gapped inputs. This supports opportunity identification; it does not make a Backpack hedge atomic with a Solana swap.

Meteora DAMM V2 (CP AMM) also has exact-input quote math in Meteora's TypeScript SDK, but I did not find an official Rust quote crate or a first-party public HTTP quote endpoint in the sources reviewed. Defer that adapter until the Rust port is checked against the official SDK or program simulation. Do not approximate DAMM V2 with a plain constant-product formula: the SDK quote also uses activation point, fee mode/configuration, referral state, and optional Token-2022 transfer-fee inputs.

## Backpack Exchange

The current public REST endpoint is `GET https://api.backpack.exchange/api/v1/depth?symbol=...`; `symbol` is required. It returns `bids`, `asks`, `lastUpdateId`, and a timestamp. A caller may set a documented depth limit (5, 10, 20, 50, 100, 500, or 1000); omitting it returns up to 5000 levels per side. For a requested trade size, consume levels in price order and stop or reject when visible size is insufficient. The REST book is a snapshot, not a firm fill guarantee. [1]

For updates, connect to `wss://ws.backpack.exchange` and subscribe with `{"method":"SUBSCRIBE","params":["depth.SOL_USDC"]}` (replace the market symbol). The public `depth.<symbol>` stream is real time; `depth.200ms.<symbol>`, `.600ms.`, and `.1000ms.` are aggregated alternatives and are unsuitable when minimizing update delay. Events contain absolute quantities for changed levels; a zero quantity removes that level. `U` and `u` bound the first and last update IDs in an event. The documented continuity rule is `next U = previous u + 1`; on a gap, invalidate the local book and refetch REST depth. Event and engine times (`E` and `T`) are in microseconds. [2][3]

The simpler `bookTicker.<symbol>` stream reports only best bid/ask and sizes, so it is not sufficient for size-aware quotes beyond top of book. The depth payload does not include the trader's fee tier or taker fee. Include a verified fee schedule in scanner configuration and refresh it through an authorized account/venue process; do not infer fee from the market-data stream. [4]

The docs specify snapshot seeding and sequence-gap recovery but do not spell out an atomic snapshot/subscribe race protocol. A client should buffer stream events while establishing its snapshot baseline, replay only a continuous sequence, and withhold quotes until continuity is proven; verify this bootstrap behavior against the live public feed before relying on it.

## Meteora DLMM

Meteora's first-party [`dlmm-sdk`](https://github.com/MeteoraAg/dlmm-sdk) has an official Rust workspace. The relevant package is workspace crate **`commons` v0.3.3**, defined in `commons/Cargo.toml`; it exports `quote_exact_in` and `quote_exact_out` from `commons/src/quote.rs`. Pin the Git source to commit [`576919e3e4368e542c402f000b4264724f7f23ec`](https://github.com/MeteoraAg/dlmm-sdk/tree/576919e3e4368e542c402f000b4264724f7f23ec) rather than assuming a stand-alone crates.io release or a stable cross-version API. [5]

The exact-input function consumes the LB pair address/state, input amount and direction, decoded bin-array map, optional bitmap extension, Solana `Clock`, and both mint accounts. It walks active bins, applies pool fee logic (including the current volatility accumulator), handles supported limit-order liquidity, and applies Token-2022 transfer fees using the clock epoch. It returns output amount, trading fee, and protocol fee. Thus public Solana account reads plus a current Clock/epoch are enough to calculate an exact-size *model quote locally* when every required account is fresh and the decoder/math version matches the deployed program. This is not a one-call Meteora quote API. [5][6]

The DLMM program ID in Meteora's SDK/IDL is `LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo`. Discover candidate pools separately, validate owner/program and token mints, then subscribe/read each pool's LB pair, required bin arrays/bitmap extension, and token mint accounts. Refresh the required bin arrays as the active bin and amount range change. Do not treat pool reserves alone as executable depth. [6]

## Meteora DAMM V2 / CP AMM

Meteora's [`damm-v2-sdk`](https://github.com/MeteoraAg/damm-v2-sdk), published as `@meteora-ag/cp-amm-sdk`, is explicitly a TypeScript SDK; its README lists mainnet program ID `cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG`. `CpAmm.getQuote` and `getQuote2` call Meteora's exact-input/exact-output math and return expected output, minimum output, fees, and price impact. Inputs include decoded pool state and the current slot or time selected by the pool activation type; optional mint/epoch information accounts for Token-2022 transfer fees, and `hasReferral` affects fee mode. Pool state can be fetched from public Solana RPC with `fetchPoolState`/`fetchPoolStatesByTokenMint`, then quoted locally. [7][8]

For this Rust-first scanner, either port the pinned official math and differential-check it against the TS SDK and transaction simulation, or keep DAMM V2 out of the live candidate set until that work is complete. The reviewed official sources establish quote math, not a public endpoint that accepts pool plus size and returns a quote. A spot-price/constant-product shortcut would miss dynamic fee and activation details.

## Adapter boundary and MVP data path

Use a normalized adapter interface that returns a quote with input/output raw units, fee components, source slot/update ID, observed time, and a stale/validity flag. Backpack's adapter consumes versioned order-book snapshots/updates; each AMM adapter consumes that pool type's account state and exact quote function. Compare sizes after token decimals and transfer fees are applied. A candidate is reportable only if all source states are fresh, the size fits available levels/bins, and net edge exceeds venue fees, network/priority fees, and a configurable safety buffer.

For the first read-only milestone, compare Backpack executable depth with allowlisted Meteora DLMM pools using `commons` pinned above. Keep DAMM V2 and any additional AMM types disabled until their fee and state models have been verified. Do not submit transactions in this milestone; record quote inputs, freshness, and estimated costs so the scanner can be replayed and checked.

## Sources

All sources below were accessed on **2026-09-30**.

1. Backpack Exchange API reference, [Get depth](https://docs.backpack.exchange/#tag/Markets/operation/get_depth) — endpoint, snapshot fields, market symbol and depth limit.
2. Backpack Exchange API reference, [Depth stream](https://docs.backpack.exchange/#tag/Streams/Public/Depth) — update shape, `U`/`u` continuity, aggregation, resnapshot on gap.
3. Backpack Exchange API reference, [WebSocket subscription](https://docs.backpack.exchange/#tag/Streams/Usage/Subscribing) and [timestamp semantics](https://docs.backpack.exchange/#tag/Streams/Usage/Timing) — endpoint, subscribe message, wrapper, timestamps.
4. Backpack Exchange API reference, [Book ticker](https://docs.backpack.exchange/#tag/Streams/Public/Book-ticker) — top-of-book-only stream.
5. Meteora, [`commons/Cargo.toml` at pinned revision](https://github.com/MeteoraAg/dlmm-sdk/blob/576919e3e4368e542c402f000b4264724f7f23ec/commons/Cargo.toml) and [Rust quote implementation](https://github.com/MeteoraAg/dlmm-sdk/blob/576919e3e4368e542c402f000b4264724f7f23ec/commons/src/quote.rs) — package/version, exact quote inputs, fee and bin traversal logic.
6. Meteora, [DLMM program ID constants](https://github.com/MeteoraAg/dlmm-sdk/blob/576919e3e4368e542c402f000b4264724f7f23ec/ts-client/src/dlmm/constants/index.ts), [IDL](https://github.com/MeteoraAg/dlmm-sdk/blob/576919e3e4368e542c402f000b4264724f7f23ec/ts-client/src/dlmm/idl/idl.json), and [SDK swap example](https://github.com/MeteoraAg/dlmm-sdk/blob/576919e3e4368e542c402f000b4264724f7f23ec/ts-client/README.md) — program ID, account interface, bin-array quote usage.
7. Meteora, [DAMM V2 SDK README](https://github.com/MeteoraAg/damm-v2-sdk/blob/45009e04539b48b0a8e05fede83d5b5f76c8d286/README.md) — SDK/package description and program deployment ID.
8. Meteora, [`CpAmm.getQuote` and `getQuote2`](https://github.com/MeteoraAg/damm-v2-sdk/blob/45009e04539b48b0a8e05fede83d5b5f76c8d286/src/CpAmm.ts) and [exact-input math](https://github.com/MeteoraAg/damm-v2-sdk/blob/45009e04539b48b0a8e05fede83d5b5f76c8d286/src/math/swapQuote.ts) — state/time/slot/mint inputs, fee and transfer-fee handling.
