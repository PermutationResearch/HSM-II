# Token spec for the Windows 98 verify product — derived from a diligence run

Method: the `evm-token-due-diligence` skill (`skills/evm-token-due-diligence`) was run in **focused mode** against four live Robinhood Chain (4663) comparables, then each risk surface A–H was turned into a design requirement our own token must satisfy so that the same diligence, run by a stranger, comes back bounded-positive. Raw packets and the selector scan are in `RECON/dd-2026-09-05/` (not HTTP-servable).

Evidence grade: packets are RPC reads at a pinned block (provider testimony from one hosted RPC). The selector scan is **inference** (PUSH4 immediates in the runtime matched to a table of known privileged signatures); it is not verified source and can miss or over-match. `owner()` reverting means no Ownable, not "no admin" — the issuer tokens use AccessControl roles.

## Comparables (pinned)

| Token | Proxy | Code scanned | Bytes | owner() | Privileged selectors found (inference) |
|---|---|---|---|---|---|
| ibm-real | beacon 0xe10b6f6b275de231345c20d14ab812db62151b00 | `0xb35490d6…` | 11614 | owner() reverts | hasRole(bytes32,address), mint(address,uint256), oraclePaused(), pause(), uiMultiplier(), unpause() |
| ibm-fake | direct | `0xade76ad1…` | 4724 | owner() reverts | hasRole(bytes32,address) |
| usdg | eip1967 slot | `0x68184c44…` | 18644 | 0xcfa0388f5ddf905fdc08c45c716c15dc10a14c6f | burn(uint256), grantRole(bytes32,address), hasRole(bytes32,address), mint(address,uint256), owner(), proxiableUUID(), upgradeTo(address), upgradeToAndCall(address,bytes) |
| ozzy-meme | direct | `0xd85c0c5f…` | 3248 | owner() reverts | burn(uint256), burnFrom(address,uint256) |

Pins: ibm-real pin:4663:55428052 (0x53f3ac64ea…, 2026-09-05T21:04:51Z); ibm-fake pin:4663:55428060 (0x6f66f9f32d…, 2026-09-05T21:04:52Z); usdg pin:4663:55428063 (0xd76a7a56b0…, 2026-09-05T21:04:52Z); ozzy pin:4663:55428063 (0xd76a7a56b0…, 2026-09-05T21:04:52Z).

What the comparables teach:
- The **legitimate issuer tokens are upgradeable and mintable by design** (IBM behind a beacon; USDG a UUPS proxy with `upgradeTo`, `mint`, roles, an owner). They earn trust from who the issuer is, not from immutability. We are not an issuer; we cannot borrow that model.
- The **memecoin (OZZY)** is the shape a stranger *can* verify: no proxy, no owner, no mint after deploy, no pause/tax selectors in the table, `delegatecall`/`selfdestruct` absent. Its remaining risks are liquidity custody, concentration and the ticker: four contracts claim `OZZY` on this chain today, and "I BUY MEMES" claims `IBM` beside the real issuer token.
- Coverage limitation recorded: the public RPC's edge intermittently returned HTTP 403 to Node `fetch` (curl 200); the official RPC served the same reads. Not a token finding.

## Validated against a full run

A broad diligence run on OZZY (the chain's most-traded memecoin, a Pons V2 launch) is in `RECON/dd-2026-09-05/ozzy/` (validated manifest + report). Its verdict is NO-GO as a model: clean immutable token, canonical LP 100% in a locker with no withdrawal path — and still one EIP-7702 account holding 60.4% of supply, because the launch signer bought 71.4% at launch and sold 11% within 18 minutes. The spec below is what that run says a token must avoid.

## The spec — one requirement per surface

> 2026-09-05: surfaces **B** (burn the position) and **F** (no fees) and **G** (no rewards) are superseded by `TOKEN_MECHANISM.md`: the position is held by an immutable fee-collector vault (principal still unremovable, fees flow to a treasury) and a scored Stock Token distribution program exists. Everything else below stands.


**A. Token controls — make every control check trivially `pass`.**
Plain immutable ERC-20 (OpenZeppelin `ERC20` only): no proxy, no `Ownable`, no roles, no `mint` after the constructor, no pause/blacklist/whitelist, no tax or fee-on-transfer, no max-tx/max-wallet/cooldown, no trading gate, no external call in `transfer`, no `delegatecall`, no `selfdestruct`. Fixed supply minted once in the constructor to a **published distribution contract**, not to a deployer EOA. Publish verified source with a reproducible build so byte correspondence closes.

**Identity (the surface our own product exists for).** Symbol must not collide with any issuer ticker or Chainlink base; name must not contain the issuer marker `• Robinhood Token`; do not end the address in vanity `…1e18`. Candidate tickers not observed in the current registry (coverage: 500 live rows + 326 tracked keys, so re-check at deploy time): `WIN98`, `RH98`, `TAPE`, `VERIFY`, `TRENCH`, `CLIPPY`, `BSOD`. Our `/api/verify` must return **`unverified` for our own token** — it is not an equity and not an allowlisted stablecoin — and the page should say so; inventing a "verified project token" verdict for ourselves would be the conflict of interest the product exists to expose.

**B. Liquidity custody — one canonical pool, principal provably unremovable.**
One Uniswap v4 pool on the chain's PoolManager (`0x8366a39cc670b4001a1121b8f6a443a643e40951` — re-verify), `hooks = 0x0`, fee/tickSpacing published, PoolId computed with `v4PoolId()` and published. A single **full-range** position whose position NFT is sent to `0x…dEaD` (burned) — the only custody arrangement for which "no current executable removal path" is provable at every future block without trusting a locker. Declare that side pools by third parties cannot be prevented and are outside the canonical claim.

**C. Sellability — continuous by construction.** Full-range liquidity means every size has a quote; publish tested sizes at launch (1k / 10k / 100k / largest-holder units) with per-unit degradation, and re-quote in the product.

**D. Supply and concentration — no privileged balances.** Suggested: fixed 98,000,000 units (18 decimals). 100% of supply goes to the pool position except an explicitly published, immutable, linearly-vesting team allocation (if any; ≤ 10%). No airdrop wallets, no "marketing" EOA. Our own analytics already compute holder concentration; publish the denominator.

**E. Launch integrity — one boring, published transaction sequence.** Deploy token → deploy distribution → initialise pool → mint full-range position → burn NFT, all from one signer, all transaction hashes published *before* trading is announced. No dev buy; if a launchpad is used, publish factory address+version and the graduation tx, and note the curve-buy recipient rule.

**F. Fees and treasury — no on-token fees.** The only fee is the pool fee, which accrues to the burned position (i.e. to no one — it stays in the pool as depth). Product revenue, if any, is off-token (API subscription) or through a separate immutable fee-recipient contract with a published reconciliation. Never route fees through the token.

**G. Rewards / backing — none.** No staking, no yield, no "backing vault", no synthetic claims. Example 3 in the skill (immutable token wrapped in an upgradeable reward layer) is exactly the trap; the rating would be `critical` regardless of how clean the token is.

**H. Utility and dependencies — enforceable, read-only, disclosed.** Utility = holder-gated tiers on the verify product (higher `/api/verify` rate limit, badge embedding, priority WS). Enforced by wallet signature + balance read at a pinned block — the server never custodies anything. Disclose the dependency honestly: the utility lives on one server we run; the token cannot compel it. That is a `medium` external-dependency rating by construction and should be stated, not hidden.

## What a stranger's diligence would then say

"No mint, pause, upgrade, tax or transfer-restriction path in the runtime at the pin; verified source matches bytecode; canonical v4 position burned — no current executable removal path; sellable at the tested sizes; no reward layer; utility is server-side and disclosed." Ratings: token_controls **low**, canonical_lp_principal_custody **low**, side_pool_removal_risk *n/a for us / high if third-party pools appear*, external_dependencies **medium**, everything else low or none-found — **conditional on the deploy sequence being executed exactly as published.**

## Not covered / decisions that are yours

- Whether to have a token at all: the product works without one; a token adds regulatory exposure (utility/fee tokens can be securities in some jurisdictions — get counsel; this is not legal advice) and an impersonation target of our own.
- Deployment, keys and the initial liquidity are actions only you can take; nothing here signs or broadcasts.
- Launchpad ABIs (Pons or other) were not fetched; if you go that route the factory must be read from chain first.
