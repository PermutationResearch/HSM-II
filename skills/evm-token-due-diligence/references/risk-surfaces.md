# Core risk surfaces A-H

Discovery of mint, upgrade, seizure, transfer restriction, arbitrary-call, or LP-removal authority has no monetary materiality threshold.

## A. Token code and control

Inspect minting, burning, rebasing, balance rewrites, seizure, pause, blacklist, whitelist, taxes and exemptions, cooldowns, limits, trading gates, external calls in transfer paths, `delegatecall`, and upgrade or metamorphic paths.

Resolve current owners and roles, multisig signers and thresholds, timelock delays and roles, and who can change them. Separate what current code permits from what an administrator could introduce through replacement. “No owner” and “renounced” are claims to test across every privileged path, including implementation, proxy admin, factory, locker, and hook authority.

Minimum evidence: deployed selector/runtime analysis, source correspondence before citing source, pinned storage for roles and flags, and the upgrade chain to its root authority. Phrase conclusions at the pin: “No mint path found in the runtime at the pin.”

## B. Liquidity custody

Identify each material pool by exact address or complete v4 PoolKey and PoolId. Record discovery sources, search ranges, materiality rules, canonical/side classification, and coverage limits.

Resolve position manager, position or NFT ID, tick range, liquidity, owner, approvals, operators, locker, hook, withdrawal paths, rescue or arbitrary calls, transfer paths, and upgradeability. A locked canonical position does not establish that all liquidity is locked, price is supported, or liquidity stays in range. See [uniswap-v3-v4.md](uniswap-v3-v4.md).

## C. Sellability and executable depth

Find a successful historical sell when available using its receipt, decoded swap, and intended asset delta. Obtain pinned read-only quotes at a small size and at relevant holder-sized amounts.

Record route, input, quote asset, output, fees, per-unit degradation relative to the small-size price, and failure reasons. Distinguish price impact, slippage tolerance, gas, spot price, and executable depth. Historical execution proves only historical execution; a quote is not a realized exit. A decisive simulated exit needs a successful counterfactual receipt plus the intended underlying-asset balance delta and explained costs.

## D. Supply and concentration

Reconcile supply and material balances using the accounting model actually implemented. Classify pool custody, protocol custody, lockers, treasuries, burn addresses, creator allocations, and investor-like balances separately. State every denominator and exclusion. Keep raw assets, rebasing shares/units, synthetic claims, NFT/bond shares, LP shares, total supply, custody, and circulating float distinct.

Trigger full Transfer replay for unexplained discrepancies or historical questions. Account for rebases, reflections, fee-on-transfer behavior, or direct balance changes that do not emit ordinary Transfers.

## E. Launch integrity

Decode launch parameters, allocations, fee exemptions, direct-buy recipients, funding, deterministic addresses, deployment sequence, and early transfers or sales. Distinguish automatic platform behavior from user-supplied exceptions and verify the exact deployed factory version. See [launch-platforms.md](launch-platforms.md).

Define a cohort before measuring it: inclusion rule, time bounds, sources, exclusions, and coverage. Track allocation, transfers, sales proven by execution and pool/curve mechanics, rebuys, downstream inventory, proceeds, fees, and retained assets. Zero balance does not prove a cash-out; a router transfer does not prove a sale.

## F. Fees, treasury, and proceeds

Map fee basis, denomination, splits, escrow, claim authority, recipients, configurable routes, and subsequent use. Separate percentages of gross trade value from percentages of a fee bucket, and current configuration from historically realized rates.

For every relevant asset reconcile `opening + inflows + explained adjustments = outflows + closing + explicitly bounded unexplained delta`. Handle wraps, burns, bridge legs, gas, and reverted transactions without double counting. Match bridge source execution, identifiers, destination chain, recipient, delivered amount, and destination evidence. Stop exact attribution at commingling; an exchange deposit is not a sale, fiat withdrawal, or final beneficiary.

## G. Rewards, vaults, backing, and redemption

Separate inventory from holder liabilities and promises from enforceable rights. Identify eligibility, actual claim asset, conversion units, fees, timing, caps, approvals, admin dependencies, and exit path. Vault inventory is not necessarily backing; a synthetic reward is not necessarily redeemable.

For fee-origin questions, reconcile balances and transfers to receipt-level fee collection and forwarding, distinguishing vault holdings, pool inventory, and unclaimed fees. For distributions, test conservation, entitlement rules, cumulative caps, duplicate payments, unpaid amounts, retained inventory, and processing liveness. Do not assume distributions must be no more than purchases when prefunding, donations, carryover, or minting may exist.

## H. Utility, dependencies, and development

Determine whether advertised utility is live, token-linked, and enforceable. Inspect material external assets, oracles, bridges, APIs, keepers, lending systems, collateral, custody, and redemption dependencies. Assess source correspondence, reproducible builds, tests, audit scope and dates versus deployed code, release controls, governance, disclosure accuracy, and observed operation.

Polished marketing, copied templates, and awkward code do not establish safety, fraud, or AI authorship.
