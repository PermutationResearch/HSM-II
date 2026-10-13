# Verified ingestion and historical accounting

The production server serves observed data. It no longer mixes captured trader P/L fixtures into a live response. `DEMO_MODE=1` explicitly enables the old demonstration dataset; `RPC_DISABLED=1` defaults to demo for the existing offline test harness. Use `RPC_DISABLED=1 DEMO_MODE=0` to inspect retained observations without an RPC connection.

## Pool identity

`pool-registry.mjs` checks the chain, pool factory, token pair and concentrated-liquidity parameters, then asks the allowlisted factory for its canonical pool. Every contract read is pinned to the block being decoded and bracketed by a hash check. The catalog supports seven reviewed V2/V3 factories on chain 4663, with deployment addresses sourced from Robinhood Pools commit `1324f8ba7493ea2fe853581b49de46e076264d69`. V4 uses the canonical manager and the individual pool ID; this is manager provenance, not a safety audit of hooks.

Unsupported pools are excluded from projection. Failed verification remains retryable. Signature recognition alone never admits a V2/V3 pool into production pricing or accounting. Pool snapshots retain their original proof block/hash; restoring metadata does not bypass fresh verification of a new block.

## Durable evidence and recovery

SQLite schema v2 added per-block token metadata, pool proofs, original transaction senders, full-log evidence and projection completeness. Schema v3 adds transactional per-block event/fill counts and covering status queries. Existing v1/v2 databases migrate additively, retaining raw history. Legacy blocks remain partial until a full fetch establishes their coverage. Authoritative full fetches replace earlier partial projections atomically; delayed partial deliveries cannot overwrite full canonical blocks. Orphans retain raw evidence while canonical queries exclude them.

`CAPTURE_DB_PATH` defaults to `runtime/capture.sqlite`. The server default is `CAPTURE_RETENTION_BLOCKS=100000` (~2.8 h of chain, ~4 GB measured); `0` retains history without pruning and must be set explicitly (it grew ~36 GB/day on 2026-09-29). Pruning deletes at most `CAPTURE_PRUNE_SLICE_BLOCKS` heights per write batch, and new files use `auto_vacuum=INCREMENTAL` so pruned pages return to the filesystem. A bound does not turn pruned history into complete history. Writer queues include in-flight memory, report overload, and expose drain/barrier operations for rollback and shutdown. A write failure reports every lost block as a coverage gap and replaces the worker with backoff; reorg orphaning and the capture stats scan run in the writer worker, never on the event loop. `state.json` is written only when no capture database is configured.

`HISTORY_START_BLOCK` sets an explicit historical start. Otherwise, a new capture starts at the selected current snapshot. `HISTORY_RPC_HTTP_URL` selects an archive-capable RPC for old blocks; no credentials are embedded in code. It defaults to the normal RPC. Missing ranges and their failure reasons persist. The worker resumes missing full blocks and incomplete projections in bounded batches (`HISTORY_BATCH_BLOCKS`, default 5).

The public RPC was probed in this implementation session: it serves the `safe` header but refuses logs at that old height with “Archive requests require a personal token.” Without an archive endpoint or an explicitly requested historical start, automatic recovery follows the recent public-node window and leaves older gaps visible. An archive endpoint can subsequently recover those gaps. No software change can recover logs that the configured provider refuses to serve.

The desktop validation uses `runtime/verified-history.sqlite` and `runtime/verified-state.json`, leaving the earlier large `runtime/capture.sqlite` and prior session checkpoint intact. These paths are explicit launch settings, not a silent migration of the old capture.

## Consistent snapshots

Related oracle/treasury reads share one block number and hash, and are published only after a final canonical-hash check. Metadata used for confirmed accounting is read at that trade's block. The provisional stream uses cached observed metadata; it never seeds the confirmed accounting price cache. Verify responses distinguish the identity snapshot from a separately refreshed oracle reference snapshot. A reorg invalidates affected projections and market caches.

On the public node, the default market policy is explicitly named `confirmation-depth-20`; it does not claim finality. Set `SNAPSHOT_PREFER_SAFE=1` to request provider-safe snapshots, or adjust `SNAPSHOT_CONFIRMATIONS`. Archive history prefers safe blocks; `HISTORY_PREFER_SAFE=1` also requests that policy explicitly. Safe/finalized accounting eligibility still comes from provider watermarks, not the confirmation-depth label.

## Live processing and tape scope

The WebSocket path decodes partial observations immediately. Canonical V4 manager events and previously authenticated V2/V3 pool addresses may enter this provisional tape, with `pool_verified: false` and `wallet_settlement_verified: false`. A complete, snapshot-verified fetch can replace those rows with authenticated evidence. This separation preserves a responsive tape without promoting inferred counterparties into confirmed wallet accounting.

`live_activity` counts retained swap legs independently of safe/finalized wallet settlements. Its known USD subtotal excludes unpriced observations, its total stays null if any price is missing, and its 500-row buffer never claims complete five-minute chain coverage. Related routed legs may belong to one transaction. `processing` distinguishes projection age/errors from WebSocket head freshness.

Metadata batches preserve successful decimals when optional token name/symbol methods revert. Pool verification batches share canonical boundaries but never reuse exact-block proof across different blocks. Optional oracle enrichment is bounded so it cannot flood the shared RPC queue. Capture status counters invalidate after commits from either SQLite connection.

A sustained live probe after the throughput fixes observed 3,531 decoded observations and 28,068 logs in 114 seconds, with projection age 0.16–1.54 seconds and no capture drops/errors. Twelve dashboard reads took 50–1,329 ms. These are session measurements, not latency guarantees or evidence of complete history.

## Attributed reference tape

`/api/reference-tape` reads the public rhtrenches.com tape, status and labels endpoints. It is an external provider view of selected trader wallets, not our independently decoded chain observations. The interface offers both sources explicitly; reference rows keep their supplied prices, stock/first-buy claims and risk labels, but never enter local accounting or acquire local verification status. Reference prices can be cash-leg values or price-feed estimates, displayed with the provider's distinction.

The adapter lazily shares one public WebSocket for immediate fills and label changes. It stops an unused stream after 60 seconds, and uses monotonically increasing revisions to reject older HTTP responses after newer streamed updates. It caches HTTP tape/status recovery for 10 seconds and labels for 60 seconds, deduplicates concurrent requests, limits payload size and row count, and reports stale/error state. Failure retains the last snapshot with an error instead of silently switching sources. The latest trade's age is separate from the source refresh age. Demo mode does not access this endpoint.

## Trader accounting

`trader-accounting.mjs` reconstructs FIFO matches from confirmed, verified-pool trades with exact raw-unit wallet payment and receipt evidence. The transaction sender alone is insufficient. Ambiguous routes, native/netted reconstructions, uncertain ownership, missing measurements and unknown opening inventory cannot manufacture profit. Missing costs or proceeds leave totals null; known matched portions and priced volume subsets are separate fields.

“Observed sales” includes partial sales; it does not mean fully closed positions. Matched observed cost is not complete wallet P/L. Gas, unobserved transfers, unsupported venues and opening inventory remain outside the model; unrealized and net wallet P/L remain unavailable. Live projections are bounded to the newest `MAX_ACCOUNTING_FILLS` (default 50,000), independently of raw database retention. The UI displays at most 300 rows and reports the total count.

## Public read endpoints

- `/api/dashboard`: one coherent in-process response for the dashboard; it does not claim every historical row occurred at one block.
- `/api/reference-tape`: attributed public tracked-wallet tape with independent refresh/label freshness.
- `/api/accounting`: accounting rows, FIFO matches and explicit coverage qualifications.
- `/api/pools`: observed pool metadata with original verification provenance and catalog scope.
- `/api/market-snapshot`: the block/hash and policy for related market reads.
- `/api/status`: independent prices, history, catalog, snapshot and accounting coverage dimensions, plus writer and backfill progress.

## Verification

`npm test` includes pool counterfeits, pinned snapshots, wallet settlement checks, store migration/retention, full-versus-partial precedence, replay without prior fills, FIFO nulls, browser coverage reporting, and an isolated RPC-to-SQLite-to-dashboard integration test. The latter checks a buy/sell pair, an unsupported factory, a fork replacement, a forced decoder replay and an offline restart. Focused regressions were demonstrated failing before their fixes, including the restart loss of V2/V3 projections.

LP positions, fee accrual, gas-adjusted LP returns and liquidity simulations remain a separate product expansion. Portfolio scenarios remain unbacktested assumptions.

### Disk reserve

Raw capture checks available disk space every five seconds. It pauses new raw writes and HTTP history sampling below 1 GiB (or when capacity cannot be checked), and resumes only with at least 2 GiB free. Existing databases are preserved. Status and history coverage expose the pause separately from the live feed. Gaps require confirmed backfill; continuing to display streamed rows does not establish durable coverage. Already queued writes can use the reserve; new JSON checkpoints pause with capture. The initial 256 MiB reserve proved insufficient during a second disk exhaustion incident, so the reserve was increased. This protects against this collector's sustained growth, but cannot prevent another process from exhausting the disk between probes. The large synthetic storage benchmarks run separately with `npm run test:storage-performance`; the default suite uses smaller fixtures and removes them even on failure.
