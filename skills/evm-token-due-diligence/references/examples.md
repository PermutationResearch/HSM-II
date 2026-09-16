# Synthetic behavioral examples

These examples define reasoning behavior, not live findings.

## Locked canonical liquidity, removable side liquidity

The canonical v3 position is held by a non-upgradeable time-locker with no rescue path, but a side pool holding 22% of tested depth has an EOA-owned position. Rate canonical custody and side-pool risk separately. Say no executable canonical removal path was found at the pin while the side pool remains removable; never collapse this to “liquidity is locked.”

## Fixed supply, severe holder-sized degradation

An immutable, ownerless token has no mint path. Small quotes degrade 0.4%, a median top-holder exit degrades 38%, and the largest tested balance reverts for insufficient liquidity. Token controls may be low risk while sellability/depth is high risk. Fixed supply does not imply exit capacity.

## Upgradeable reward layer around an immutable token

The token has no admin path, but a reward vault holding 40% of supply is an EIP-1967 proxy controlled by one EOA. Rate token control separately from admin/reward custody. If staked funds matter to the decision, the critical vault authority controls the verdict.

## Launch wallets sell and rebuy for new recipients

A defined early-buyer cohort contains wallets with proven curve sales followed by buys whose calldata names fresh recipients. Describe market-mediated redistribution by cohort wallets. Do not infer common ownership, identity, or profit without independent evidence and cost-basis reconciliation.

## Vault holds synthetic claims without a proven exit

A backing-labeled vault holds a synthetic asset whose redeem function requires an allowlisted caller; no eligible caller or successful redemption appears in the covered range. Call it synthetic inventory, not proven backing, and keep the redemption statement scoped to the pin and searched blocks.

## RPC failure remains a coverage limitation

The only archive provider times out for all calls before block N-150. Current quotes succeed, but historical concentration cannot be computed. Rate historical launch integrity unknown, keep the check out of passed summaries, record attempts and provider limitations, and name an archive node or full log replay as the resolving evidence.
