# Perpetuals venue and liquidity path

**Research date:** 2026-09-28  
**Question:** For a new hybrid perpetuals project, where should the first contract go, and how can it obtain usable liquidity?  
**Scope:** Solana versus Robinhood Chain; primary-source deployment, oracle, and protocol integration evidence. No venue was contacted, no funds were committed, and no live order-book or pool-depth measurements were made.

## Recommendation

For an **independent crypto-linear perpetual v1**, target **Solana first** and keep Robinhood Chain as a separately gated port. Solana has an established onchain perps and market-maker pattern (DLOB, just-in-time quoting, and AMM backstop) and a documented Pyth integration path. Robinhood Chain is also now a live, permissionless EVM target; its ecosystem has a more specific documented Lighter quoting/rewards path, but that path provides liquidity to Lighter's own order book. Neither ecosystem establishes depth available to a new market. [1][2][3][5][8][9]

Build the project's own market and liquidity surface: own margin/position program, oracle adapter, capped LP backstop, and either an onchain resting-order path plus maker SDK or a defined JIT execution interface. Source initial quotes from independent market makers and voluntary LPs under explicit position/exposure caps; market makers may hedge elsewhere only after verifying the hedge venue's executable access and asset compatibility. Do not count Drift/Velocity/Jupiter pools, or Robinhood Chain's listed perps, as liquidity for this contract. Their documentation describes protocol-specific programs, accounts, and pools, not a generic cross-protocol liquidity router. [3][4][5]

Robinhood Chain's mainnet launched on 2026-07-01 and it may be the better target if the product is specifically built around its tokenized equities/RWA ecosystem. A Solana/Anchor program cannot deploy there unchanged; the documented route is a Solidity/Vyper EVM contract. Lighter has an order-book Liquidity Partner Program and public pools, but its docs say pool operators are whitelisted and both routes serve Lighter's own venue. Treat this as a market-maker/hedging route to evaluate, not as liquidity for the proposed contract. Arcus's maker API and direct integration requirements remain unverified. [5][6][8][9]

## Comparison

| Question | Solana | Robinhood Chain |
|---|---|---|
| **Can a third party deploy?** | Solana's official guide documents mainnet-beta deployment with `solana program deploy`; SOL is required for deployment, and the deployer is the default upgrade authority unless changed or removed. Devnet/testnet are documented for pre-production. [1] | Robinhood's official docs call the chain live, permissionless, and EVM-compatible; anyone can deploy with standard Foundry/Hardhat tooling. Mainnet chain ID is `4663`, testnet is `46630`; public RPC is rate-limited and explicitly not recommended for production. [5][6] |
| **Oracle path** | Pyth documents Solana feed accounts and pull updates. Pyth-sponsored continuous updates cover a subset of common feeds; other feeds can be updated permissionlessly. Pull updates are posted to Solana with the consuming instruction, and Pyth's current Hermes endpoint requires an API key since 2026-08-26. Confirm feed coverage, heartbeat, confidence, and update-cost behavior per market. [2] | Robinhood documents Chainlink feeds for crypto and Stock Tokens, `AggregatorV3Interface`, and recommends stale-price checks plus an L2 sequencer-uptime check. Current feed addresses and heartbeats are maintained by Chainlink. Confirm each intended perp index exists with suitable update cadence and market-hours behavior. [7] |
| **Existing perp / maker surfaces** | Velocity's current Solana docs describe DLOB, external JIT makers, and its own AMM, including resting quotes and maker rebates. Jupiter's official Perps API is labeled work in progress and its JLP pool account is protocol-specific. These document operating patterns, not shared liquidity. [3][4] | Robinhood's ecosystem page lists Lighter and Arcus perps. Lighter documents price-time book matching, a Liquidity Partner Program for Lighter quotes, and public pools whose operators are currently whitelisted. The reviewed sources provide no interface that routes these books or pools into a new contract. [5][8][9] |
| **Liquidity that is actually established for this project** | None yet. Existing Solana pools and books are not fungible with the proposed venue by default. | None yet. The ecosystem listing does not prove accessible depth for this project. |

## Practical path

1. **Prototype Solana first.** Use devnet/local tests for program and liquidation mechanics; select and pin the production Pyth feed(s), prove staleness/deviation guards, and make the oracle-update transaction path explicit. Preserve a mutable upgrade authority through controlled testing, then separately review upgrade and admin-key policy before a production release. [1][2]
2. **Make liquidity a launch gate.** Implement the capped AMM reserve and exposure accounting from the risk design; define the maker SDK/order interface, keeper responsibilities, incentives, and hedge/failure behavior. Obtain evidence of actual two-sided quotes and stress depth for each market before enabling user opening risk. The amount of LP capital and maker commitments remains unset. [3]
3. **Treat Robinhood as a distinct EVM integration.** First deploy a testnet port, then verify Chainlink feed addresses/heartbeats, collateral availability/bridging, and the Lighter/Arcus integration and eligibility terms. Lighter's liquidity rewards and book are venue-specific; they are not a committed MM arrangement for this project. No cross-chain shared margin or liquidity should be assumed. [5][6][7][8][9]

## Evidence limits and open questions

- **Chain-wide TVL, bid/ask depth, slippage, maker counts, and withdrawable LP capacity were not independently measured** for either chain or any named protocol. A Lighter LIT-perp UI snapshot showed $9.12M 24-hour volume and $9.26M open interest on 2026-09-25; these are one market's activity/open-interest figures, not executable depth or liquidity promised to this contract. [10]
- Protocol presence does not mean permission to route into, reuse, or advertise another protocol's liquidity. The reviewed Robinhood pages do not specify such an interface for Lighter or Arcus; Jupiter's public Perps API is still marked work in progress. [4][5]
- This is a technical venue assessment, not authorization to offer futures. User jurisdiction, product classification, customer eligibility, and required registrations remain unassessed.

## Sources

All sources below were accessed on **2026-09-28**.

1. Solana, [Deploying Programs](https://solana.com/docs/programs/deploying) — clusters, SOL deployment funding, program authority and deploy/update commands.
2. Pyth, [Price Feeds](https://docs.pyth.network/price-feeds/core/price-feeds) and [Solana pull integration](https://docs.pyth.network/price-feeds/core/use-real-time-data/pull-integration/solana) — feed accounts, update paths, freshness checks, sponsored updates, and Hermes API-key notice.
3. Velocity Protocol, [Protocol overview](https://docs.velocity.exchange/protocol) and [Market makers](https://docs.velocity.exchange/protocol/market-makers) — Solana perps, DLOB/JIT/AMM fill routes, and maker integration. The protocol overview says its code is based on Drift Protocol v2; it also says Velocity source is not yet open. `docs.drift.trade` resolved to this documentation during research.
4. Jupiter Developers, [Perps API overview](https://developers.jup.ag/docs/perps) and [Pool account](https://developers.jup.ag/docs/perps/pool-account) — API status and JLP pool-specific account model.
5. Robinhood, [Mainnet and Stock Tokens announcement](https://robinhood.com/us/en/newsroom/robinhood-accelerates-global-expansion-robinhood-chain-mainnet-stock-tokens-agentic-trading/) and Robinhood Chain, [About](https://docs.robinhood.com/chain/) — 2026-07-01 mainnet launch, permissionless/live claim, and ecosystem list. The Chain page states that third-party listings are not endorsements or warranties.
6. Robinhood Chain, [Connecting](https://docs.robinhood.com/chain/connecting/) and [Deploy a Contract](https://docs.robinhood.com/chain/deploy-smart-contracts/) — network IDs, RPC guidance, and Foundry/Hardhat deployment prerequisites.
7. Robinhood Chain, [Oracles & Price Feeds](https://docs.robinhood.com/chain/oracles-and-price-feeds/) — Chainlink integration, sequencer checks, and current feed-list source.
8. Lighter, [Order types and matching](https://docs.lighter.xyz/trading/order-types-and-matching) and [Liquidity Partner Program](https://docs.lighter.xyz/liquidity-partner-program) — own-book matching and maker incentive route.
9. Lighter, [Public pools](https://docs.lighter.xyz/trading/public-pools) — current public-pool operator access conditions.
10. Lighter, [LIT perpetual market](https://robinhoodchain.lighter.xyz/trade/LIT) — first-party UI snapshot accessed 2026-09-28, showing per-market activity/OI last updated 2026-09-25; not a depth measurement.

This note complements the [hybrid perpetuals risk design](../plans/2026-09-28-dual-chain-hybrid-perpetuals-risk-design.md); it does not amend that design or select launch parameters.
