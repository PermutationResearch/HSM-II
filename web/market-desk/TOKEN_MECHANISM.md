# Token mechanism spec — staking, treasury, distribution, redemption

Status: design, no contract exists. Written 2026-09-05 after the tape's swap decoder reached v7 (per-Swap-log pairing for v3/v4, routes, native ETH, netted settlement, per-pool distribution on verify). This document is the engineering spec for the contracts and for how the product proves them. It sits beside `TOKEN_SPEC.md` (contract hygiene, identity, launch integrity) and `TOKEN_SYSTEM_DUE_DILIGENCE.md` (system boundary, ratings, gates).

## Decisions taken by the founder, recorded

These are founder decisions, not findings. Where they depart from the earlier documents, the departure is named so a stranger's diligence reads it from us first.

| Decision | Choice | Departs from |
|---|---|---|
| Economic rights | Holders may **burn to redeem** a pro-rata slice of treasury Stock Token holdings, and stakers receive Stock Token **distributions** by published score. | DD Layer 1 "no redemption against treasury assets"; DD decision 2 answered as *economic claim: yes*. |
| Legal review | Declined by founder for this phase. | DD gates "counsel", "investor eligibility", "marketing language" remain **open** and are the founder's risk. |
| Income | Canonical pool swap fee via a fee-collector vault; staking entry/exit fees; USDG from API tiers and paid audits; slashed stakes from the analyst desk. | `TOKEN_SPEC` F ("no fees", fees accrue to a burned position). |
| LP custody | Position held by an immutable fee vault that can collect fees and **never** decrease liquidity. | `TOKEN_SPEC` B ("burn the position NFT"). Principal remains provably unremovable; fees now have a recipient. |
| Rewards | A distribution program exists (Stock Tokens, earned by score). No draw in version one. | `TOKEN_SPEC` G ("no rewards"). |
| On-token controls | Unchanged: immutable ERC-20, no mint, pause, blacklist, tax, proxy or owner. | — |
| Brand | Unchanged: the clone's copied brand is for study; public launch needs the rebrand gate closed. | — |

Vocabulary follows the diligence file: **portfolio acquisition** (treasury buys third-party Stock Tokens), **community-token buyback** (never planned here), **issuer share repurchase** (not us). No unlabeled "buyback".

## Parameters (defaults agreed 2026-09-05)

| Parameter | Value |
|---|---|
| Supply | 98,000,000 units, 18 decimals, minted once to the distribution contract |
| Team allocation | 5%, 12-month linear vest, immutable vesting contract, addresses published |
| Canonical pool | Uniswap v4 on PoolManager `0x8366a39cc670b4001a1121b8f6a443a643e40951` (re-verify at deploy); currency pair TOKEN/USDG `0x5fc5360d0400a0fd4f2af552add042d716f1d168`; fee 10000 (1%); tickSpacing per fee tier; hooks `0x0`; full range; PoolKey and PoolId published |
| Staking locks | 7 / 30 / 90 days at weights 1 / 3 / 6 |
| Staking fees | Entry 0.5%, early exit 5%, both to treasury; no fee on natural expiry |
| Epoch | 7 days: vote days 1–5, acquisition days 6–7 in tranches |
| Treasury split per epoch | 70% of new income to the distribution pool, 30% to the redemption reserve |
| Distribution | Merkle claims by published analyst score; unclaimed after 4 epochs returns to the redemption reserve |
| Shopping list | Holders vote one Stock Token per epoch from the five with the deepest dominant pool on the tape that week |

Quote asset note: USDG is an issuer-controlled UUPS proxy (owner, `upgradeTo`, `mint`, roles — see `TOKEN_SPEC` comparables). That is a disclosed counterparty dependency of the pool and the treasury, not a property of our token.

## Contracts

Every contract: verified source on Blockscout, reproducible build, no proxy, no owner, no `selfdestruct`, no `delegatecall`, no arbitrary external call. Powers are listed exhaustively; anything not listed does not exist.

### 1. Token
- OpenZeppelin `ERC20` + `ERC20Permit` + `ERC20Votes`, pinned release. Constructor mints the full supply to the Distribution contract. No other function beyond the standard.
- Can never: mint, burn by admin, pause, blacklist, tax, restrict transfers, upgrade.
- Identity: symbol must not collide with any issuer ticker or Chainlink base in the registry at deploy time; name must not contain `• Robinhood Token`. Our `/api/verify` returns **unverified** for it, by design.

### 2. Distribution (genesis)
- Receives the whole supply at mint. Single `distribute()` callable once by anyone after deploy that sends: pool seed amount to the Fee Vault path (see runbook), team allocation to the Vesting contract, remainder to the Treasury as unallocated inventory. All amounts constants in code. Emits one event per recipient.
- Can never: hold tokens after `distribute()`, be called twice.

### 3. Fee Vault (LP custody)
- Owns the canonical position NFT from mint onward.
- Powers: `collect()` — calls the PositionManager with liquidity delta zero to sweep accrued fees to the Treasury; callable by anyone. Nothing else.
- Can never: decrease liquidity, transfer or approve the NFT, receive a second position, call any address other than the PositionManager with the position id it holds.
- Invariant published as a script: position liquidity at block N ≥ liquidity at mint, for every N.
- Side pools are outside this claim and are reported by the tape's per-pool view, not hidden.

### 4. Staking
- Lock TOKEN for 7/30/90 days; weight = amount × (1 | 3 | 6); entry fee 0.5% to Treasury.
- Withdraw at expiry without fee; early exit pays 5% to Treasury.
- Snapshot of weights at epoch close is what the Distributor and the vote read.
- Can never: move stakes elsewhere, change fees or weights, pause, be upgraded. Constants only.

### 5. Treasury
- Holds USDG and Stock Tokens. Income arrives from Fee Vault, Staking, Redeemer, the Desk (slashed stakes) and off-chain revenue (API tiers, audits) transferred in as USDG.
- Powers: `acquire(stockToken, poolKey, maxIn, minOut, deadline)` callable by the keeper role **only** for the token that won the epoch vote, within the epoch's acquisition window, in tranches bounded by a published fraction of the dominant pool's observed depth; `fund(epoch)` moves 70% of the epoch's new income to the Distributor's pool and books 30% to the redemption reserve.
- Keeper: an address that can only call `acquire`/`fund` with the parameters above; it cannot withdraw, cannot pick a token the vote did not pick, cannot exceed `maxIn` derived from the epoch budget. Keeper rotation is a constant-time timelocked change published 7 days ahead. Keeper liveness failure = acquisition skipped that epoch, income stays in the treasury; nothing is lost, and the status endpoint shows the missed epoch.
- Can never: send USDG or Stock Tokens to any address other than a pool (through `acquire`), the Distributor (`fund`) or the Redeemer (`redeem` settlement).

### 6. Vote
- One proposal per epoch: the shopping list of five, from the tape's "deepest dominant pool" ranking at epoch open, published as a signed snapshot. Voting power = staking weight snapshot. Winner is the single Stock Token the keeper may acquire. Ties resolve to the lower address. Fully on-chain, `ERC20Votes` checkpoints.

### 7. Distributor
- Per epoch, receives 70% of new income as Stock Tokens after acquisition. Publishes a Merkle root of (wallet, amount) computed from the analyst score, with the score inputs (resolved calls) published alongside so anyone can recompute the root.
- Claims open for 4 epochs; leftovers return to the Treasury's redemption reserve.
- Randomness: none in version one. If a draw is ever added: commit-reveal with the seed hash published before the epoch and a published fallback if unrevealed; this chain has one sequencer and no randomness beacon, so a block hash is not a fair source.

### 8. Redeemer
- Burn TOKEN, receive the pro-rata share of the **redemption reserve** across every Stock Token it holds, computed against the burning token's share of circulating supply (total minus vesting-locked minus treasury inventory).
- Settlement is a transfer from the Treasury to the redeemer in every reserve asset; partial fills are not allowed (all assets or revert), so no asset can be cherry-picked.
- Can never: redeem from the distribution pool, redeem unvested tokens, be paused. If an issuer pauses a Stock Token, redemption in that asset reverts and the whole redemption waits; the status endpoint shows which asset is paused and since when.

### 9. Vesting
- Team 5%, linear over 12 months, one beneficiary address, revocation impossible.

## Epoch timeline

```text
day 1   epoch opens; tape publishes the five-token shopping list snapshot (signed)
day 1–5 vote (weights = staking snapshot at open)
day 5   vote closes; winner fixed on-chain
day 6–7 keeper acquires the winner in tranches; every fill is a tape row with pool_id and provenance
day 7   fund(): 70% to Distributor pool, 30% to redemption reserve; Merkle root published with inputs
day 8   claims open (4 epochs); redemption reserve updated; next epoch opens
```

## Dependencies and failure modes (disclosed, not hidden)

| Dependency | Evidence | Failure mode | Response |
|---|---|---|---|
| Stock Tokens transfer to arbitrary wallets | `eth_call` simulation 2026-09-05, latest block: NVDA `0xd0601ce1…`, AAPL `0xaf3d76f1…`, TSLA `0x322f0929…`, AMC `0x05a3d1cd…` all transfer to a never-seen address from contract and EOA holders | Issuer pauses or restricts (`pause()`, `oraclePaused()`, roles exist on these contracts) | Distribution/redemption in that asset waits; status shows paused asset; treasury stops acquiring it |
| USDG | Upgradeable proxy with mint/upgrade/owner | Issuer action changes the quote asset | Disclosed; treasury may hold acquisitions in Stock Tokens rather than USDG between epochs |
| Robinhood Chain sequencer | Single sequencer (Arbitrum Orbit) | Ordering control; no fair on-chain randomness | No draw in v1; acquisitions use bounded slippage |
| Keeper | One address, timelocked rotation | Offline | Epoch skipped, income retained, publicly visible |
| The tape (our server) | Shopping list and scores come from our indexer | Our outage or error | Snapshots are signed and archived; vote inputs are recomputable from the capture DB replay (`reprice.mjs`) |
| Pool depth | Tape per-pool view | Thin pool at acquisition | Tranche cap from observed depth; unfilled budget rolls to next epoch |

## Product integration (the proof surface)

- Treasury, Fee Vault, Staking, Distributor, Redeemer and Vesting are **tracked wallets** on the tape with fixed handles; every acquisition and settlement is a row with `pool_id`, provenance and decoder version.
- `/api/treasury`: holdings per contract per asset, staked share of supply, current epoch state, missed epochs, paused assets, last acquisition rows. Configured by address; reports `probe: disabled` offline.
- Treasury tab in the app: holdings, acquisitions, distributions, redemptions, staked share.
- `/verify/<TOKEN>` shows **unverified** and the per-pool section; the canonical pool should carry ~100% of volume, and any side pool is shown, not hidden.
- Alerts (from the diligence file): token code-hash drift, position transfer/approval, keeper change, issuer pause on a held asset, stale oracle, unreconciled treasury delta.

## Runbook (Surface A only)

Order is fixed. Every step records tx hash, block, and a Blockscout link in `RECON/launch/<network>/evidence.json` before the next step starts. Testnet (chain 46630) first, mainnet (4663) only after the testnet file is complete.

1. Re-read chain id from the RPC; verify PoolManager and PositionManager addresses by code hash.
2. Deploy Vesting, Treasury, Staking, Distributor, Redeemer, Fee Vault (in dependency order; each takes the others' addresses as constructor constants).
3. Deploy Token (mints to Distribution). Deploy Distribution with the constants. Verify all sources.
4. Initialise the pool with the published PoolKey; compute and publish PoolId.
5. `distribute()`: seed goes to the Fee Vault path; the Fee Vault mints the single full-range position and takes custody of the NFT in the same transaction sequence.
6. Prove: position liquidity, NFT owner = Fee Vault, Fee Vault has no removal path (publish the invariant script output), team vest, treasury inventory.
7. Run read-only exit tests at 1k / 10k / 100k / largest-holder units; publish per-unit degradation.
8. Only then: launch page (our verify page for the token + first blocks of its tape), socials, aggregator packets. Never before step 6.

Nothing here signs or broadcasts; keys, gas and the deploy are actions only the founder takes.

## What we never claim in public copy

- That the token is a stock, is backed by stock, or is a tokenized stock.
- That the token is on Robinhood, listed by Robinhood, or endorsed by Robinhood. Deploying on chain 4663 is not a listing.
- Guaranteed liquidity, a floor price, yield, or returns. "Redemption reserve" is a description of a contract, not a promise of value.
- That side pools cannot exist, or that the singleton PoolManager balance is our pool's reserves.

## Open items

- Ticker and name (re-check the registry at deploy time; brand gate).
- Analyst score definition and the desk's call-resolution rules (separate spec).
- Keeper address, timelock length, and who holds it.
- Testnet gas and bridge plan for 46630.
- Legal review: declined for this phase, recorded above.
