# Bonding-curve launch platforms

Use this for Pons-style and similar launches that sell along a curve and later graduate liquidity into a DEX. The platform contracts are part of the economic system; verify the exact deployed version rather than relying on documentation or another launch.

## Establish facts from chain

1. Find the launch transaction and emitting factory. Record factory runtime hash and version evidence; similar platforms may deploy behaviorally different versions.
2. Identify the curve contract, reserves, buy/sell functions, taxes, fee recipients, and pause, migration, or withdrawal authority.
3. Decode initial supply split, creator/dev buy, platform allocation, airdrops, fee exemptions and whether each is automatic or manually supplied, CREATE2 salt/address derivation, and deployment sequence.
4. Decode direct-buy recipients. The calldata recipient—not necessarily `tx.from`—receives the tokens and tax treatment. Confirm with Transfer logs.
5. Decode graduation: exact pool or PoolKey, supplied assets, recipient and custody of the LP position, locks/burns, and remaining platform authority.

## Cohort accounting

Define inclusion, time bounds, sources, exclusions, and coverage before measurement. Track each wallet’s initial allocation, transfers, proven sales, rebuys, downstream inventory, proceeds, fees, and retained assets.

A zero token balance is not a cash-out. A router transfer is not a sale. Similar funding is not common ownership. Use [attribution.md](attribution.md).

Do not reuse selectors, rates, or allocation constants from memory. Read deployed factory/curve behavior and validate source correspondence. Put platform admins and upgrade chains in scope. If source or curve math cannot be established, keep launch integrity bounded as unknown.

## Observed: Pons V2 on Robinhood Chain (chain 4663, September 2026)

Facts read from a launch receipt and Blockscout-verified sources (corroboration; re-verify the factory version on your target, and treat any address that is *not* verified as runtime-only evidence):

| Role | Contract (verified name) | What it does / who controls it |
|---|---|---|
| Factory | `PonsV2LaunchAndBuy` → `launchAndBuy(params, …, address[] exemptions)` | one tx: mints the whole supply to the curve, grants `SnipeTaxExempted` to a caller-supplied address list, performs the creator's first `CurveBuy` with an explicit recipient, refunds excess quote; `Ownable2Step`, `rescue(address,address)` |
| Token | `PonsV2LauncherToken` (OZ `ERC20` + `ERC20Burnable`) | write surface: `transfer/transferFrom/approve/burn/burnFrom` only; no owner, no mint after constructor, no hooks in `_update` |
| Curve | `PonsV2BondingCurve` | `buy/sell(amount, min, recipient)` — **the recipient, not `msg.sender`, gets the tokens**; `graduate`, `rescueFees`, `setCreatorFeeRecipient`, `setBuybackEnabled`, `exemptFromSnipeTax` are `onlyFactory`; `sweepFees` is permissionless |
| Fee escrow | `PonsV2FeeEscrow` | `CreditedToken` rows per recipient (protocol owner and a second platform address observed); pull-based `claim` |
| Hook | `PonsV2MemeHook` (source in bundle; the deployed hook address may be unverified) | `afterSwap` fee collection; owner-set bps and recipients; address flag bits carried **no** `beforeRemoveLiquidity`/`afterRemoveLiquidity`, so the hook can neither block nor take principal on removal |
| Graduation | `PonsV2GraduationExecutor.mintFullRangePosition` → `PonsV2LaunchLocker.lockPosition(token, tokenId)` | full-range v4 position minted via the PositionManager and sent to the locker, whose source claims no withdrawal or arbitrary-call path — **verify the NFT owner on chain**, do not accept the claim |

Cohort note: `SnipeTaxExempted` at launch is a caller-supplied list — an explicit, decodable insider cohort definition. `CurveCompleted` in the launch tx itself means the creator's first buy filled the curve; cohort accounting then starts at the DEX pool, not the curve.
