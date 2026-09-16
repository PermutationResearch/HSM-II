# Uniswap v3 and v4 specifics

## Identify each pool exactly

- V2-style: derive the pair from `Factory.getPair(tokenA, tokenB)` or `PairCreated`; read pinned reserves. The pair is the LP token, so custody means pair-token holders and executable `burn` paths.
- V3: derive the pool from `Factory.getPool(token0, token1, fee)` or `PoolCreated`. Liquidity is in NFT-manager or direct positions, not fungible LP tokens.
- V4: record `PoolKey {currency0, currency1, fee, tickSpacing, hooks}`, where currencies are ordered and native currency is the zero address. Compute `PoolId = keccak256(abi.encode(PoolKey))` with `v4PoolId()` and retain every field. Discover from `Initialize` logs on the correct PoolManager.

Never treat the v4 singleton PoolManager’s token balance as one pool’s reserves; it combines all pools and flash-accounting deltas. Obtain per-pool state through verified state-view/lens logic or verified `extsload` slot derivation.

Record discovery source, search range, and whether each candidate is canonical or a side pool.

## Resolve position custody

| Fact | Evidence |
|---|---|
| Owner | `ownerOf(tokenId)` on the position manager, or the owner in a direct-position key |
| Range, liquidity, fees | V3 `positions(tokenId)`; verified v4 position/state-view reads |
| Approvals/operators | `getApproved`, `isApprovedForAll`, and relevant Permit2/subscriber authority |
| Locker | Runtime, unlock state, owner, withdrawal/release/rescue/arbitrary-call paths, and upgradeability |
| V4 hook | Enabled address-bit callbacks, swap or liquidity deltas, gates, ownership, external calls, and upgradeability |

Enumerate decrease-liquidity, collect, burn, NFT transfer, emergency/rescue/arbitrary-call, locker upgrade, and hook gating paths. Phrase absence narrowly: “No current executable removal path found for position #N at pin P.”

## Quotes and executable depth

- Quote through the real router/quoter and hook at the pin; record route, amount, quote asset, output, fee tier, state movement, and revert reason.
- Test small and holder-sized inputs. Compare per-unit output with the small-size price, not a dashboard price.
- Dynamic-fee or gating hooks can change quote semantics.
- Out-of-range liquidity supplies no current depth; a locked out-of-range position is not price support.
