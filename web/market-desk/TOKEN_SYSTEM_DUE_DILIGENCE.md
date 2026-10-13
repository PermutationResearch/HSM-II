# Community token and portfolio system: pre-deployment diligence

**Prepared:** 2026-09-05  
**Mode:** Prospective broad design gate  
**On-chain target:** None yet — no token contract, deployment transaction, pool, or authoritative token address was found in this project.  
**Evidence boundary:** This report evaluates the local `robinhoodtrenches-clone`, its Robinhood Chain integration, and public statements on [THELMA Finance](https://www.thelmafinance.com/). It does not make live-token findings and cannot be validated as a post-deployment target manifest until an exact chain and address exist.

## Direct verdict

**GO-WITH-CONDITIONS for a community/access token. NO-GO for publicly launching a token represented as a share of, claim on, or return from a managed stock portfolio until the fund, custody, compliance, valuation, subscription, and redemption structure is defined and reviewed by qualified counsel.**

The clean design is two layers:

1. A fixed-supply, non-upgradeable community token that grants narrowly defined governance and product-access rights but no claim on portfolio assets, NAV, profits, dividends, or redemption.
2. A separate regulated investment vehicle and, only if appropriate, a permissioned share token whose enforceable rights match the vehicle's legal documents and custody records.

Do not market community-treasury holdings as token “backing” under layer 1. If token-sale proceeds are pooled and actively managed with an expectation of profit for holders, changing the Solidity vocabulary does not remove the investment-product risk.

## What was established

| ID | Proposition | Evidence | Classification | Boundary |
|---|---|---|---|---|
| F-001 | The clone is a chain-4663 analytics application with read-only token verification, lossless amount handling, finality/canonicality classification, issuer detection, and durable capture components. | [`NOTES.md`](NOTES.md), `server.mjs`, `verify.mjs`, `chain-trust.mjs`, `finality.mjs`, `lossless.mjs`; offline tests run 2026-09-05 | Strongly supported | Establishes application capabilities, not correctness of a future token or completeness of historical chain data. |
| F-002 | Token identity in the clone is address-first: a self-declared ticker is insufficient, and Robinhood equity identity uses contract behavior plus an issuer registry. | `tests/chain-trust.test.mjs`, `tests/verify.test.mjs`, `verify-page.mjs` | Proven from local executable tests | Does not prove an issuer's legal or custodial obligations. |
| F-003 | THELMA publicly describes itself as weights-only research tooling, not a brokerage account, solicitation, personalized advice, or live execution system. | [THELMA About](https://www.thelmafinance.com/about), inspected 2026-09-05 | Proven public statement | A statement is not evidence of how a future fund or treasury operates. |
| F-004 | THELMA's public snapshot describes a concentrated model book: top five weights total 90%, with four displayed risk-limit breaches. | [THELMA Portfolio](https://www.thelmafinance.com/portfolio) and [Risk Model](https://www.thelmafinance.com/risk-model), snapshot dated 2026-09-03 | Proven public statement | These are model weights and displayed analytics, not verified custody, actual holdings, or investor returns. |
| F-005 | The clone retains original branding and captured public data for local reference; its own notes say to rebrand and obtain permission before public deployment. | [`NOTES.md`](NOTES.md), lines 5-11 and 19-26 | Strongly supported | Does not determine who owns the THELMA name or any future community brand. |
| F-006 | No Solidity contract, Foundry/Hardhat project, token address, or community-token configuration exists in the clone. | Repository search on 2026-09-05 | Proven within searched project tree | A contract could exist outside this checkout; none was supplied. |

## Recommended system boundary

```text
THELMA model outputs ──signed snapshot/hash──> public evidence registry
        │                                      │
        │ research signal                      │ visible provenance
        v                                      v
portfolio policy review ──approved orders──> segregated portfolio vehicle
        │                                      │
        │ no automatic execution               └─ custodian/broker/on-chain assets
        │
        └──────── community governance proposals
                         ▲
                         │ defined votes/access only
                 fixed community token

The community token has no automatic claim on the portfolio vehicle.
If economic ownership is intended, use a separate permissioned fund-share layer.
```

The phrase “buying back stocks” is ambiguous. Use these terms consistently:

- **Portfolio acquisition:** treasury or fund cash purchases third-party equities or tokenized equities.
- **Community-token buyback:** disclosed revenue purchases the community token in the market.
- **Issuer share repurchase:** a public company repurchases its own shares; the community is not performing this action.

Never combine these flows in one unlabeled “buyback” metric.

## Layer 1: community/access token

### Enforceable rights

The recommended token grants only:

- proposal and delegated voting rights over community grants, research priorities, dashboard features, and non-binding model-portfolio preferences;
- access or discounts for explicitly named THELMA/clone features;
- participation in transparent community programs with separately published rules.

It does **not** grant:

- ownership of, redemption against, or a lien on treasury/fund assets;
- a promise of dividends, yield, NAV growth, token-price support, or profit;
- authority to direct a broker account through an automatic token vote;
- an entitlement to future buybacks or distributions unless a later, legally reviewed contract explicitly creates one.

### Contract control profile

Use a small, non-upgradeable ERC-20 with permit and vote checkpoints only if on-chain voting is needed.

| Capability | Required design |
|---|---|
| Supply | Fixed at construction; mint once to named genesis recipients. No later mint role. |
| Upgrades | None. Do not deploy the token behind a proxy. |
| Transfers | No pause, blacklist, whitelist, cooldown, anti-bot gate, max-wallet rule, seizure, rebase, reflection, or transfer tax. |
| External calls | None in `transfer`/`transferFrom`. |
| Burning | Holder can burn its own balance; no admin burn from arbitrary accounts. |
| Governance | Delegated voting is optional. Voting controls a timelocked governor, never an unrestricted key. |
| Admin | The token itself has no post-deployment admin. Treasury and product permissions live in separate contracts/accounts. |
| Metadata | Name/symbol/decimals are immutable and published with exact chain ID and address. Avoid ticker-only identity. |

Recommended implementation basis: audited OpenZeppelin `ERC20`, `ERC20Permit`, and optionally `ERC20Votes`, pinned to an exact release. Avoid custom transfer logic.

### Working issuance envelope

Final numbers require explicit operator approval. A defensible default envelope is:

- fixed nominal supply: **1,000,000,000 units** at 18 decimals;
- at least **55%** assigned to community distribution programs whose eligibility and vesting are published before launch;
- no more than **20%** to the operating/community treasury;
- no more than **15%** to canonical liquidity;
- no more than **10%** to contributors, vested linearly for at least 36 months after a 12-month cliff;
- no undisclosed market-maker inventory, fee exemptions, side letters, or launch-wallet allocations;
- no non-treasury recipient above 5% at genesis without a named reason and vesting contract.

These percentages are a reviewable starting point, not an on-chain finding or recommendation to sell tokens. Before deployment, publish every genesis address, role, amount, vest, and denominator.

## Portfolio acquisitions and treasury

The community-token treasury and any investment vehicle must have separate addresses, accounting, and public labels.

### Community treasury

- Revenue and operating assets go to a 3-of-5 or stronger multisig.
- Governance actions wait at least seven days after an on-chain proposal succeeds.
- Emergency authority may stop a treasury executor but may not freeze user token transfers or seize balances.
- Safe modules, delegates, guards, and upgrade paths are part of the authority surface and must be disclosed.
- Every inflow and outflow is categorized as revenue, grant, operating spend, portfolio contribution, community-token buyback, or other adjustment.

### Portfolio vehicle

If the operation acquires real or tokenized equities:

- establish the legal entity, permitted investors, manager, administrator, custodian/broker, auditor, valuation schedule, fees, subscription/redemption terms, and jurisdiction before accepting pooled capital;
- segregate vehicle assets from community and operating treasuries;
- reconcile each asset using `opening + inflows + explained adjustments = outflows + closing + bounded unexplained delta`;
- publish percentage weights and provenance without exposing protected account information;
- treat THELMA targets as research inputs. Require policy review and authorized execution; the current public site expressly describes approval-only, no-live-order behavior;
- use explicit concentration, turnover, liquidity, and factor-risk limits. Do not blindly import the displayed model snapshot while it shows 90% top-five concentration and four risk-limit breaches.

### Robinhood Chain asset identity

Every permitted tokenized equity must be allowlisted by exact contract address and chain ID. The clone's `verify/v1` output can be one evidence input, not the sole legal/custody proof.

For each asset record:

- exact address, observed chain ID, name, symbol, decimals, code hash, issuer-contract probe, and registry provenance;
- oracle/feed address, round, timestamp, heartbeat, phase handling, staleness, and divergence from executable market price;
- custody restrictions, issuer pause authority, redemption terms, trading venue, and realistic exit depth;
- whether the asset is a real issuer obligation, synthetic exposure, pool inventory, or merely a same-symbol token.

## Optional Layer 2: permissioned fund-share token

Build this only after legal/product structure exists. It should be a separate contract and symbol from the community token.

Minimum properties:

- allowlisted subscription, transfer, and redemption eligibility tied to the legal investor register;
- shares minted only for settled contributions and burned only for settled redemptions;
- an independently reproducible NAV calculation with valuation timestamp, stale-price rules, fees, liabilities, and rounding;
- redemption into the legally promised asset, with timing, gates, caps, fees, and failure handling encoded or contractually explicit;
- reconciliation between on-chain supply, administrator register, custodian assets, pending subscriptions/redemptions, and liabilities;
- upgrade/admin authority behind a disclosed multisig and timelock, with narrow emergency powers and an exit path;
- transfer restrictions presented plainly as part of the product, not hidden as a honeypot-like gate.

Do not call a vault balance “backing” unless enforceable holder liabilities, asset availability, and redemption mechanics reconcile.

## Liquidity and sellability plan

For the community token only:

1. Verify Robinhood Chain ID from the deployment RPC immediately before every deployment artifact is signed.
2. Pair against an exact allowlisted quote-token address, not a ticker such as `USDG` alone.
3. Prefer a simple pool with no custom hook. If using Uniswap v4, publish the full ordered PoolKey—currencies, fee, tick spacing, hook—and derived PoolId. Never describe the singleton PoolManager balance as this pool's reserves.
4. Send the canonical LP position to a non-upgradeable locker with no rescue/arbitrary-call path. Publish position ID, range, principal, owner, approvals, unlock time, and every removal path.
5. Treat side pools separately. A locked canonical position never proves all liquidity is locked.
6. Before launch, run read-only or disposable-fork tests for small, median-holder, top-holder, and treasury-sized exits. Record route, input, output, quote asset, fees, per-unit degradation, gas, and failure reason.
7. Never promise continuous price support, guaranteed liquidity, returns, or a floor price.

## Clone integration requirements

The clone is useful as the transparency and verification surface after rebranding and authorization work is complete.

Add these only after a test deployment supplies exact addresses:

- a pinned community-token identity record: chain ID, address, deployment transaction, runtime hash, source correspondence, supply, and genesis allocation;
- a `/community-token` page showing rights and non-rights, current supply, vesting, treasury addresses, governance delay, canonical PoolKey/position, and tested exit-depth table;
- a portfolio-acquisition ledger that distinguishes deposits, acquisitions, disposals, fees, community-token buybacks, and closing inventory;
- THELMA snapshot commitments containing model date, content hash, provenance, approval state, and whether any actual order followed;
- alerts for token code-hash drift, treasury signer/module changes, timelock changes, LP-position transfer or approval, issuer pause, stale oracle, and unreconciled portfolio deltas;
- explicit labels for model weights versus verified vehicle holdings.

Do not publicly launch from the present clone branding. Its own evidence says the copied brand/data is for local study and requires permission or replacement.

## Pre-deployment ratings

These are design-state ratings, not live-contract ratings.

| Surface | Rating | Confidence | Coverage and condition |
|---|---|---|---|
| Token controls | Unknown | High | No contract exists. Becomes low-risk only if the fixed, non-upgradeable, no-transfer-controls profile is implemented and byte-matched. |
| Canonical LP-principal custody | Unknown | High | No pool or position exists. Requires exact PoolKey/address, position owner, locker code, approvals, and removal-path review. |
| Side-pool removal risk | Unknown | High | No discovery range exists; assess after launch across every supported factory/PoolManager. |
| Sellability and exit depth | Unknown | High | No route or quote exists. Test holder-sized exits before public launch and at every material liquidity change. |
| Current concentration | Unknown | High | No distribution exists. Publish genesis recipients and vesting; enforce the allocation envelope before mint. |
| Historical launch integrity | Not applicable yet | High | No launch has occurred. Preserve genesis and launch receipts from block one. |
| Admin, treasury, and reward custody | Critical until designed | High | The intended portfolio/fund use makes custody decisive; entities, accounts, signers, delays, modules, and asset separation are unresolved. |
| Reward accounting and liveness | Unknown | Medium | No reward promise should be made in layer 1. Any later program needs conservation and backlog rules. |
| Utility and redemption rights | Critical ambiguity | High | Community access rights and investment/redemption rights are not yet separated in deployed artifacts. This report proposes the separation. |
| External dependencies | High | High | Potential issuer, broker/custodian, oracle, Robinhood Chain, DEX, THELMA model, and data-provider dependencies need contracts and failure policy. |
| Development and disclosure | High | High | Clone tests are substantial, but the public-brand permission/rebrand gate, token code, audit, deployment, and economic disclosures remain undone. |

## Launch gates

Do not deploy or solicit funds until all applicable gates are closed:

- [ ] Decide whether the token is community/access only or an economic fund share. Never leave this implicit.
- [ ] Confirm jurisdiction, issuing entity, brand authorization, counsel, investor eligibility, and marketing language.
- [ ] Select a non-infringing name and symbol; do not use `ROBINHOOD`, `ROBINHOOD TRENCHES`, or another party's mark without authorization.
- [ ] Approve supply and every genesis address/allocation/vesting schedule.
- [ ] Implement token contracts, property/invariant tests, static analysis, independent audit, reproducible build, and source-bytecode comparison.
- [ ] Establish multisig signers, backup/rotation process, timelock, treasury policy, and public address registry.
- [ ] If portfolio assets will be held, establish vehicle/custodian/admin/auditor, NAV and reconciliation policy, and subscription/redemption rules.
- [ ] Deploy to a disposable test environment; verify exact chain ID and archive raw deployment evidence.
- [ ] Establish the complete canonical pool identity and locked position custody.
- [ ] Run small and holder-sized sell tests without signing or broadcasting from real user wallets during diligence.
- [ ] Generate and validate the post-deployment `evm-token-dd/manifest/v1` packet against the exact token address.
- [ ] Rebrand/replace captured third-party content before public clone deployment.

## Decisions needed before contract implementation

1. Legal issuer and operating jurisdiction.
2. Whether holders receive **no portfolio claim** (recommended first launch) or a legally enforceable fund share.
3. Authorized product/brand name and ticker.
4. Final fixed supply and allocation recipients.
5. Whether voting is on-chain and which decisions are binding.
6. Treasury revenue source: operating revenue, donations, token sale, or fund subscriptions—each must be labeled separately.
7. Whether “buyback” means third-party portfolio acquisition or community-token repurchase.
8. Custodian/broker and eligible asset universe for any actual portfolio.
9. Investor access, fees, NAV schedule, and redemption terms if a share product is intended.
10. Canonical liquidity venue, quote asset, seed amount, range, lock duration, and post-unlock policy.

Once decisions 1-7 are explicit, the layer-1 contract can be implemented without guessing economic rights. A layer-2 share contract should not begin until all ten and the applicable legal documents are settled.
