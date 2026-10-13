# Robinhood clone vs Robinhood Pools

Compared on 2026-09-07 against [wock9000/robinhoodpools](https://github.com/wock9000/robinhoodpools/tree/1324f8ba7493ea2fe853581b49de46e076264d69), commit `1324f8ba7493ea2fe853581b49de46e076264d69`.

Our application combines a trader tape, token verification, a sortable stock screener and a local Portfolio Lab. The reference is a liquidity-provider observatory. They share chain 4663, direct RPC ingestion, a local SQLite evidence store, and a framework-free browser UI, but answer different questions. The Windows 98 desktop and window frame are preserved. Portfolio Lab uses a restrained industrial layout with Geist and Geist Mono inside that window.

| Capability | Our clone after this comparison | Robinhood Pools source |
| --- | --- | --- |
| Primary view | Trader swaps, token flow, verification, configured treasury balances, stock screening and local portfolio modeling | LP activity, wallets, positions, pool catalog, research and workbench |
| Swap formats | V2, V3, extended concentrated V3, canonical V4 manager; routes paired with settlement transfers | Reviewed V2, V3-style, Slipstream and V4 deployments, plus liquidity lifecycle events |
| Pool identity | V2/V3 address; V4 pool ID; a routed fill lists its crossed pools | Protocol-specific catalog and manager/pool identity, including pool state |
| History | Bounded raw capture, decoder replay, observed analytics; closed trades and trader P/L remain captured 24h fixtures | Historical backfill, position/episode accounting, separate recent/history/enrichment backlogs |
| Economics | Swap execution estimates; configured stablecoin anchors assumed $1, raw units retained; incomplete analytics totals null | Explicit USDG quote units, partial-history qualification, position fees and gas accounting |
| Freshness | Chain head, stream lag, sampling and decoder-loss counters; retained-row time filters; intraday timestamps and consecutive-minute coverage; unavailable measurements block intraday sizing | Independent catalog, history, current state, research and flow coverage; block-pinned public responses |
| Token checks | Issuer memory, symbol collision warnings, oracle reference provenance, verification API/pages/badges | Asset/pool coverage and valuation evidence in versioned public API |
| Interaction | Tape search/filter, trader fixture details, observed-flow tabs, verification lookup; sortable stock metrics; portfolio tabs, allocation previews, stress tests, saved versions and JSON import/export | Pool/token/wallet search, LP details, allocation previews, simulations, optional unsigned preparation |
| API | Local tape/status/analytics, stocks/v1, verify/v1 and treasury/v1; portfolio models are local browser data | Versioned pools/assets/research/flow API and OpenAPI, plus browser routes |
| Stock signals | Observed 5m/15m/60m momentum, 5m volume ratio and minute volatility; bounded chain-trade observations rather than complete exchange-market coverage | Pool/asset state, LP activity, coverage-qualified research and publisher flow |
| Portfolio models | Benchmark, AI value chain, measured momentum and inverse-volatility allocation rules; concentration caps, residual cash and hypothetical shocks; original unbacktested assumptions | LP allocation previews, position research and pool workbench simulations; qualified by indexed history and valuation coverage |

## Corrections implemented

1. **Routed V2 swaps:** decode the Swap amounts and match settlement transfers even when the payer and recipient differ. Pool IDs now survive these fills; pool-to-pool routes collapse into their terminal exchange.
2. **Extended concentrated swaps:** subscribe to and decode the seven-word `0x19b472…` event format. It previously produced no indexed rows.
3. **V4 provenance:** reject Swap events from addresses other than the reviewed chain-4663 PoolManager, before pool discovery and in the decoder. Copied events cannot teach the native-pool cache a forged identity.
4. **Small amounts:** remove the eight-decimal truncation that discarded positive amounts below `0.00000001`. Numeric calculations remain approximations; original base units and decimal text remain available.
5. **Observed accounting:** count a wallet once when it both buys and sells; retain null for unpriced observations and affected totals, including pool distributions; use the earliest evidenced buy despite delayed arrival/backfill.
6. **Observation labels:** radar time uses the first buy instead of the first arbitrary trade; unknown creation time produces `fresh: null`; the tab is now “RECENTLY OBSERVED.” Positive observed net is no longer labeled a current holding.
7. **Actual tape windows:** 1h/24h/7d/30d filter timestamps as well as applying the existing display caps. Frozen snapshots use capture time; live tape uses the current clock. “All” means all retained rows. The UI explicitly discloses incomplete retained history.
8. **Fixed snapshot scope:** changing tape windows no longer relabels unchanged overview or trader P/L totals. Closed trades and trader results visibly retain their captured 24h scope. Status and pricing copy expose the stablecoin-to-dollar assumption.

Analytics moved into `live-analytics.mjs` so aggregation can be tested through its exported views. `server.mjs` connects the new aggregation, subscription signature, V2 counters, and null-safe pool summaries. Decoder version is now `swap-legs/v8`, allowing the existing startup mechanism to rebuild projections from retained raw events. Events never captured under the old subscription cannot be recovered by that replay. Replay also requires resolved token decimals: `reprice.mjs` recovers metadata from previous decoded fills, so a token that never produced a usable fill cannot necessarily be recovered from raw events alone. Retaining logs does not establish complete historical recovery.

## Portfolio sizing correction

Default and legacy intraday sizing now require fresh, sufficient measured volatility. Missing or stale data produces no target-dollar suggestion and disables Apply. Choosing **Investor / manual downside** explicitly permits the assumed-stop calculation. The combined planned-risk budget is unavailable when an invested holding lacks volatility; an unallocated holding contributes zero exposure but still needs measurements before it can be sized in intraday mode. Draft editing, scenario calculations and saving remain available.

## Verification of the sizing correction

- The missing-measurement regression failed before the fix in both `tests/position-sizing.test.mjs` and `tests/portfolio-browser.test.mjs`.
- `node --test tests/position-sizing.test.mjs tests/portfolio-model.test.mjs tests/portfolio-examples.test.mjs tests/stock-intraday.test.mjs`: passed (22 reported tests).
- `node tests/portfolio-browser.test.mjs`: passed, including missing/stale data, explicit manual selection, saved models and mobile checks.
- The full application suite and upstream deployed service were not rerun for this correction. No live-server restart, capture database change, or historical backfill was performed.

## Verification from the original comparison

- `npm test`: passed, including all existing deterministic suites, the new accounting/protocol regressions, and API/WebSocket/desktop/mobile browser checks; unexpected browser console errors: 0.
- `node --check server.mjs` and `node --check app.js`: passed.
- New protocol and accounting cases were demonstrated failing against their original behavior, then passing with the fixes. The browser window regression failed with “1h snapshot must include the boundary and exclude trades older than one hour,” then passed after correction.
- Initial sandboxed browser execution failed with `listen EPERM 127.0.0.1:8124`; rerunning with local-server access passed. Public reference download similarly required network access after sandbox DNS failure.
- Shared-tree doctor: exit 0, no fatal condition; five unrelated warnings about existing untracked migrations and a workflow absent from the default branch. Repository drift guard: exit 0 with an unrelated generated-file warning.
- Reference findings come from its README, public API documentation, deployment registry, event decoders and UI/routes. Its Python tests and deployed service were not run. This session did not run the network-dependent live or resubscription smoke tests, restart an existing live server, or modify its capture database.

## September 2026 data-integrity upgrade

The five previously identified integration priorities are now implemented in the application: factory-authenticated V2/V3 ingestion, independent durable metadata and resumable block recovery, separate coverage dimensions, block-consistent related market reads, and confirmed observed FIFO trader accounting. The full implementation and its operational boundaries are documented in [DATA_INTEGRITY.md](DATA_INTEGRITY.md).

Production mode no longer publishes trader P/L fixtures. Replay retains raw evidence and original senders; complete fetched blocks and complete projections are separate flags. The live public provider requires archive access for older logs, so missing history remains visible until an archive-capable endpoint is configured. Observed FIFO matches deliberately do not claim full wallet economics or historical performance. The default deployment catalog is limited to seven reviewed V2/V3 factories and the canonical V4 manager.

The comparison and verification sections above describe the earlier review baseline; they are not a claim that these capabilities were already present then.

## Remaining product differences (updated)

Full LP position ownership, deposit/withdrawal episodes, earned fees, gas-adjusted LP returns, pool-state research and LP simulation remain separate product work. Our supported pool registry authenticates observed candidates but is not full catalog discovery. Historical trader accounting now uses confirmed observed wallet settlements; missing inventory, transfers, gas and venues prevent a complete wallet P/L claim. Portfolio rules and scenarios remain unbacktested assumptions.

The software now supports durable metadata and resumable coverage-aware backfill. Actual recovery is bounded by configured retention and provider archive access. The upgraded local launch preserves the earlier capture separately; it does not silently claim to have recovered every missing historical observation.
