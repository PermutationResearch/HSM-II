# PoolArbExecutor

Atomic two-pool arbitrage on Robinhood Chain (chain id 4663): buy `tokenAmount` of a stock token on the cheap Uniswap pool and sell it on the expensive one in **one transaction**. A route never needs inventory, because every route runs inside a single `PoolManager.unlock`:

| Buy on | Sell on | Settlement inside `unlockCallback` |
|---|---|---|
| v4 | v4 | Both swaps in the manager. Token deltas cancel, and `take` collects the net quote. |
| v3 | v4 | Sell on v4 (token owed, quote credited), `take` the quote, v3 exact-output buy delivered to the manager, then `settle`. |
| v4 | v3 | Buy on v4 (quote owed, token credited), `take` the token, v3 exact-input sell, then repay the quote and `settle`. |

The call reverts (`Unprofitable` / `InsufficientProfit`) unless the executor's quote balance grows by at least `minProfit`. Routes also carry a `block.timestamp` deadline. `block.number` on Arbitrum chains is an L1 estimate, so it is not used. v3↔v3 and native-ETH pools are rejected. Only `owner` can `execute` or `sweep`.

## Test

```sh
RH_RPC_URL=https://rpc.mainnet.chain.robinhood.com ~/.foundry/bin/forge test -vv
```

The fork tests run against live pools at the latest block; the public RPC keeps only recent state. Each success test:

1. Moves one pool's price with a large swap.
2. Asserts the executor captures the gap with zero starting inventory and leaves no token behind.
3. Asserts the reverse route reverts.

Without `RH_RPC_URL` the tests are skipped.

Measured `execute` gas: 131k (revert) to 269k (success). At the ~0.023 gwei base fee that is a few cents per landed route, plus the L1 data fee on calldata.

## Not included

Deployment scripts, a signer, and live funds. Deploying and funding are the operator's decisions.

## AccessStaking

`src/AccessStaking.sol` is the access token's stake, plus a fee vault for data revenue. It is chain-agnostic EVM (solc 0.8.30, Cancun for the transient reentrancy lock).

- **Stake:** `stake(amount)` adds active stake. `stakeOf(account)` is what the API reads to pick an access tier.
- **Unstake:** `requestUnstake(amount)` removes stake at once: it stops counting for access and stops earning in the same call. `withdraw()` returns the tokens after `cooldown` seconds, and each request restarts the cooldown. `cancelUnstake()` restakes everything pending.
- **Revenue:** `notifyRevenue(amount)` pulls revenue tokens (USDG, say) and streams them, together with anything still streaming, to active stake over `period` seconds. Streaming means staking just before a payment and leaving just after earns only the seconds actually staked. Revenue that streams while nothing is staked is carried into the next payment, not lost. `claimable(account)` and `claim()` pay it out.
- **Accounting:** transfers are measured by balance delta, so fee-on-transfer tokens are credited with what actually arrived. The stake and revenue tokens must differ.
- **No admin:** there is no owner, pause or upgrade path. `stakeToken`, `revenueToken`, `cooldown` and `period` are fixed at deployment.

```sh
~/.foundry/bin/forge test --match-contract AccessStakingTest
```

Nine tests: pro-rata streaming; late stakers earn only from arrival; unstake stops access and earning immediately, with the cooldown boundary checked to the second; cancel; carried revenue; overlapping payments; fee-on-transfer; guards; and a 256-run fuzz that claims never exceed revenue. Mutation-checked: dropping the carry or the per-user accrual fails the suite.

**Not audited.** Have it reviewed before it holds real funds. Deployment, the token itself, cooldown and period values, and the treasury multisig are the operator's decisions.

