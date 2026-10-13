# Durable EVM log ingestion for Robinhood Trenches

Research date: 2026-09-05  
Scope: a single-host Node.js service ingesting EVM logs and serving live plus derived analytics  
Method: primary system papers, Ethereum/EIP specifications, and official stream-processing, database, and oracle documentation

## Executive verdict

The present `server.mjs` is a useful low-latency demo, but it is not yet a durable or replayable analytics system. Its WebSocket path, bounded in-memory buffers, HTTP gap recovery, and explicit estimate flags are good instincts. The missing foundation is an immutable disk-backed event log tied to block hashes, an atomic checkpoint, and deterministic replay of every derived view.

The production-sized design for this app is not Kafka or Flink. It is one Node.js process with a dedicated SQLite writer worker, SQLite in WAL mode, a bounded handoff queue, and two stages:

```text
WebSocket (latency) ─┐
                     ├─> validate + durably append raw observations ─> derive/version ─> API/UI
eth_getLogs (replay) ┘                  │                              │
                                       └─ checkpoints + gaps          └─ rebuildable views
```

Use the subscription to reduce latency. Use a historical `eth_getLogs` scan from the last durable checkpoint to a captured high-water mark to establish coverage after every start or disconnect. Delivery is **at least once**; deterministic keys and one local transaction make repeat processing harmless. The service may describe local database effects as idempotent, but must not describe the upstream subscription as exactly once.

This design is the small-system translation of three established results:

- Kafka's official system design models event ingestion as a persistent ordered log and gets high throughput from batching and sequential I/O [S1].
- MillWheel couples persistent state, logical event time, and fault-tolerant continuous processing [S2].
- Flink restores consistent computation by restoring state and replaying input from a checkpoint; its asynchronous snapshot paper shows why capture should not stop while snapshots are taken [S3, S4].
- BlockSci, a research system for high-performance blockchain analytics, likewise exploits append-only blockchain data, serializes parser state for incremental updates, and separates cold/raw structures from hot analysis state [S15].

## What the current implementation actually guarantees

The following assessment is based on the current `server.mjs`, not on UI appearance.

| Area | Current behavior | Consequence |
| --- | --- | --- |
| Raw source of truth | No durable raw logs. `schedulePersist()` overwrites one JSON file containing the head hash and short tapes. | Lost rows, decoder bugs, price changes, and analytics cannot be audited or replayed. A torn/crashed write can also lose the checkpoint file. |
| Deduplication | `processedBlocks` is keyed only by block number; fill IDs omit block hash. | A replacement block at the same height can be incorrectly suppressed. Geth explicitly warns that the same transaction can be emitted multiple times across reorganizations [S5]. |
| Reorg handling | `removed:true` deletes recent tape rows, but derived token/wallet analytics, `priceBook`, symbol totals, `largeTape`, and processed-block state are not reversed. | The UI can retain orphan-chain effects after the visible row disappears. |
| Checkpoint/replay | The snapshot stores `lastBlock`/`lastHash`, but startup does not replay from that cursor. Reconnect backfill is capped by the public endpoint's short history. | A restart or sufficiently long outage creates an unrepairable hole. |
| Completeness | `exhaustive` becomes true when the log subscription is active and no recorded disconnect gap remains. | This proves neither history before startup nor that the provider delivered every matching event. Geth says subscriptions are current-only and connection-scoped [S5]. |
| Memory | Tape, price, metadata, analytics, wallet, gap, and block buffers have caps. | Runtime memory is substantially bounded, which is good. Several eviction policies silently reduce analytic scope and need explicit coverage metadata. |
| Backpressure | Fills are batched to clients, but raw subscription messages are parsed and accumulated in process memory before durable storage. | The process has no durable shock absorber. Geth closes a connection when a lagging subscriber reaches its internal notification-buffer limit [S5]. |
| Numeric truth | ERC-20 `uint256` values are converted through `Number` after retaining only eight fractional digits. | Exact raw amounts and some large values are irreversibly rounded. ERC-20 transfer values are `uint256`; preserve them as decimal strings or bytes [S6]. |
| USD | Any resolved token whose self-declared symbol matches `ANCHOR_SYMBOLS` is assumed to equal $1; single swap legs propagate that value up to three hops. | Symbol collision, token impersonation, depeg, thin-pool manipulation, and transient price impact can produce plausible but false USD figures. ERC-20 `symbol()` and `decimals()` are optional metadata, not identity [S6]. |
| Provenance | `priced`, `quote_hops`, `wallet_source`, and `ts_estimated` expose some derivation. | A strong start, but no raw source IDs, algorithm version, oracle observation, or canonicality/finality state is retained. |

The correct claim today is therefore: **best-effort live observations with bounded recent state and explicit known gaps**. “Complete chain history,” “exact sender” for inferred actors, “exact USD,” “24-hour analytics,” and “reorg-correct analytics” are not supported.

## Truth model

Do not collapse these different meanings of “true” into one field:

1. **Observed**: bytes returned by a named provider at a recorded receive time.
2. **Canonical at time T**: the observation's `blockHash` was on the provider's canonical chain when checked at T.
3. **Safe/finalized**: the provider and chain support those block tags and the block was at or behind that reported head. Ethereum JSON-RPC defines `safe` and `finalized` tags [S7], but an EVM-compatible chain must be capability-tested and its consensus semantics verified separately.
4. **Decoded**: deterministic interpretation of raw topics/data by a named decoder version.
5. **Inferred**: trade matching, wallet attribution, price propagation, or other algorithmic interpretation.
6. **Coverage**: a verified contiguous block interval for a specific filter and provider, minus explicit gaps.

There is also a trust ladder. A hosted RPC response is **provider testimony**. Cross-provider agreement detects some provider faults, operating one's own validating node removes the hosted provider from the trust path, and receipt-inclusion verification can bind receipt logs to a canonical header's `receiptsRoot`. The Ethereum Yellow Paper defines transaction receipts containing logs and the block header's receipts trie root [S16]. This app should preserve enough raw headers/receipts/provider provenance for later audit, but must not call one provider's JSON “cryptographically verified.”

Every API row should expose enough of this model to avoid presenting inference as fact:

```json
{
  "chain_id": 4663,
  "block_number": 123,
  "block_hash": "0x…",
  "tx_hash": "0x…",
  "source_log_ids": ["4663:0xBLOCK:0xTX:17"],
  "canonicality": "unconfirmed",
  "coverage": "verified-range-scan",
  "decoder_version": "swap-legs/v2",
  "wallet_source": "tx-principal",
  "price": {
    "kind": "dex-twap-derived",
    "usd": "12.340000",
    "as_of_block_hash": "0x…",
    "source_ids": ["…"],
    "algorithm_version": "usd/v2"
  }
}
```

## Recommended data model

Use one local SQLite database on local storage. WAL is a particularly good single-host fit: SQLite documents sequential writes, concurrent readers with a writer, and fewer `fsync()` calls; it also explicitly says WAL is not for a network filesystem [S8]. SQLite permits only one simultaneous writer, so use exactly one writer worker [S9].

### Immutable facts

`blocks`

- Primary key: `(chain_id, block_hash)`.
- Fields: `block_number`, `parent_hash`, exact `timestamp`, `received_at`, `provider_id`, raw header JSON.
- Never overwrite a block because another block appeared at the same height.

`raw_log_observations`

- Monotonic local `ingest_seq` primary key.
- Deterministic event identity: `(chain_id, block_hash, log_index)`, with `transaction_hash` stored and validated as an additional invariant.
- Idempotency key: `(event identity, observation_kind)`, where kind is `added` or `removed`; `INSERT OR IGNORE` makes retries harmless while still preserving a later reorg tombstone.
- Preserve `block_number`, `transaction_index`, contract address, all topics, `data`, provider ID, source (`subscription`/`range-scan`), exact received timestamp, and either the original JSON text or a content hash plus normalized columns.
- Preserve raw integer quantities as hex or decimal strings. Never use JavaScript `Number` for token base units; ECMAScript only guarantees integer exactness through `2^53 - 1` [S17].
- Never update or delete these records. Canonicality is a separate view/state transition.

`canonicality_observations`

- Append-only audit entries: block hash, observed state (`canonical`, `orphaned`, `safe`, `finalized`), observed time, and evidence head hash/number.

`coverage_intervals` and `coverage_gaps`

- Key by `(chain_id, filter_version, provider_id)`.
- Record inclusive scanned intervals, high-water marks, and unrecoverable ranges with reason.
- “No matching logs” is known only for a successfully scanned range; silence from a socket is not evidence of an empty block.

### Mutable control plane

`canonical_chain`

- Primary key: `(chain_id, block_number)` with current `block_hash`.
- Updated transactionally when a common ancestor is found.
- Raw blocks and logs remain untouched.

`stage_checkpoints`

- Primary key: `(stage_name, stage_version, chain_id)`.
- Fetch stage stores `(next_block_number, parent_hash, last_verified_high_watermark)`.
- Decode/analytics stages store the last committed `ingest_seq` plus algorithm version.
- The checkpoint advances in the **same SQLite transaction** as the rows/effects it acknowledges. Checkpoint-before-data loses events; data-before-checkpoint without idempotency double-counts them.

### Rebuildable projections

Keep decoded logs, inferred fills, prices, and dashboard aggregates in separate tables. Each row carries:

- deterministic derived ID;
- `algorithm_version` and configuration hash;
- complete `source_log_ids` (often more than one transfer log plus the swap log);
- block hash and canonicality state;
- exact/estimated flag and reason;
- processing timestamp.

A robust fill ID is a hash of:

```text
chain_id | block_hash | transaction_hash | sorted(source_log_indices) |
asset_contract | side | algorithm_version
```

Including `block_hash` is essential. Height alone is not an immutable event identity, and transaction hashes/log indices may reappear when a transaction moves to a replacement block [S5].

## Ingestion and replay algorithm

### 1. Startup capability probe

Before claiming any operating mode, test and record:

- `eth_chainId` equals the configured chain;
- `eth_getBlockByNumber("safe", false)` and `("finalized", false)` support;
- historical `eth_getLogs` depth and maximum acceptable range;
- `eth_getLogs` by `blockHash` if supported (EIP-234 [S18]);
- block-hash state queries / `requireCanonical` where needed (EIP-1898 [S10]);
- WebSocket log subscriptions.

Capabilities belong in status output. Do not silently transfer Ethereum mainnet finality assumptions to chain 4663.

### 2. Establish a durable range cursor

Capture the current head as `catchup_high_watermark`. Scan from the last durable `next_block_number` through that fixed watermark. Sort returned logs deterministically by block number, transaction index, and log index before committing.

Prefer filtered, adaptive `eth_getLogs` ranges:

- Start with a small range (for example 100 blocks).
- Increase on fast/small responses; halve on timeout, payload limit, or provider error.
- Limit concurrent range requests; one writer preserves commit order.
- If the provider only accepts one block per request and cannot retain history longer than the app's worst outage, it is unsuitable as the sole correctness source. Use an archive-capable endpoint or run a node.

For every returned log, persist its `blockHash`. Fetch/store each distinct header and verify that the log's number/hash pair agrees. Prefer fetching headers first and then issuing independent exact-`blockHash` log queries in a JSON-RPC batch. EIP-234 explains why height/range queries can race with reorgs and why a disconnecting client should retain headers, find the common ancestor, and fetch logs by hash [S18]. EIP-1898 similarly exists so clients can maintain coherent state queries across reorgs [S10].

### 3. Subscribe for the live edge

Open `newHeads` and filtered `logs` subscriptions while catch-up is running. Append subscription observations immediately to the same durable raw log. Once the fixed historical range is complete, replay any durable live observations above the watermark and continue.

This overlap intentionally creates duplicates. Idempotency keys remove them. It also avoids the race between capturing the historical head and opening the subscription.

Geth's official contract is the reason the scan remains mandatory: notifications are current-only, subscriptions disappear with their connection, a slow subscriber can be disconnected when the node's buffer reaches its limit, `newHeads` may emit only the last header when several arrive together, and reorged logs are resent with `removed:true` [S5].

### 4. Commit in bounded batches

The WebSocket callback should do only validation, minimal normalization, and enqueue. A dedicated database worker should:

- flush on **whichever comes first**: 500 observations, 4 MiB, or 50 ms;
- `BEGIN IMMEDIATE`, insert blocks/raw observations, record coverage, update the fetch checkpoint, then `COMMIT`;
- use prepared statements;
- expose queue depth in items and bytes, commit latency, inserted/duplicate counts, and oldest-item age.

These are starting values, not universal truths. Load-test them against observed throughput and keep p99 commit latency comfortably below the queue's time capacity. The architectural point is bounded batching: Kafka's log-processing design emphasizes batching to amortize I/O and improve throughput [S1], while SQLite WAL makes the local writes append-oriented [S8].

Use `PRAGMA journal_mode=WAL`. Choose durability explicitly:

- `synchronous=FULL` for the strongest claim after local commit;
- `synchronous=NORMAL` only if the product accepts losing the most recent committed WAL frames on host power loss and says so in its durability contract.

Run WAL checkpoints deliberately and monitor WAL bytes. SQLite warns that long readers can prevent checkpoint progress and that read performance deteriorates with an excessively large WAL [S8].

### 5. Backpressure and overload behavior

Bound every queue by count **and bytes**. Recommended starting limits:

| Queue/cache | Starting bound | Overflow behavior |
| --- | ---: | --- |
| WebSocket-to-writer | 20,000 observations or 64 MiB | Mark overload, close/reconnect the subscription, and replay from the last committed range cursor. Never silently drop while claiming coverage. |
| Decode work | 256 committed blocks or 64 MiB | Pause reading committed rows; raw ingestion continues. |
| Metadata | 5,000 contracts | Persist unresolved work; retry with capped exponential backoff and jitter. Do not repeatedly re-enqueue hot failures in RAM. |
| UI fill broadcast | 1,000 fills or 2 MiB | Coalesce by block and make clients refetch from an API cursor if they fall behind. UI delivery is lossy; database ingestion is not. |
| Recent UI tape | 500 rows | View cache only; eviction says nothing about durable retention. |

Do not attempt to “solve” overload with an unbounded promise list, `Map`, or WebSocket buffer. Geth's own finite buffer and disconnect rule demonstrate why downstream consumers must have a recovery cursor [S5]. The LMAX Disruptor paper likewise identifies unbounded queues as a memory-exhaustion risk when producers outpace consumers, and uses a bounded preallocated ring plus batching to control allocation and throughput [S19]. Flink's checkpoint/replay model treats durable stream position plus state as the recovery boundary [S4].

### 6. Deterministic decode and analytics

Decode committed raw rows, never transient socket objects. Process in `(block_number, transaction_index, log_index, ingest_seq)` order, using the block hash as part of identity.

Within one transaction:

1. `INSERT OR IGNORE` versioned decoded/derived rows.
2. Apply aggregate deltas keyed by derived ID, or recompute the affected block/window.
3. Advance that stage's `ingest_seq` checkpoint.

The simplest safe approach for this app is to keep block-level aggregate deltas so an orphaned block can be subtracted and the replacement added. For a deep reorg or algorithm upgrade, delete only rebuildable projections from the common ancestor/version and replay canonical raw data. Flink's official model is exactly this pairing of consistent state and replayable input [S4].

## Reorganization and finality handling

A `removed:true` notification is useful evidence, but it cannot be the only mechanism. On every new head:

1. Persist the header keyed by hash.
2. If `parentHash` equals the current canonical head hash, extend the chain.
3. Otherwise, walk parents by hash until reaching a stored common ancestor.
4. In one transaction, replace `canonical_chain` mappings above the ancestor, append canonicality observations, invalidate/recompute affected derived projections, and move the canonical checkpoint.
5. Broadcast corrections carrying both old and new block hashes, not just a height.

Re-run this reconciliation periodically against the provider, because a missed removed notification is possible after a connection loss. Ethereum log objects include both `blockHash` and a `removed` flag specifically to represent reorganization state [S7].

Maintain two UI lanes:

- **Live/unconfirmed**: lowest latency; reversible.
- **Settled**: at or behind a provider-supported safe/finalized head.

If this chain does not give meaningful `safe`/`finalized` tags, use a configurable confirmation-depth heuristic named `confirmed_N`, never “finalized.” A confirmation count is a risk policy, not proof of finality.

## Trustworthy USD anchoring

### Reject symbol-based identity

`ANCHOR_SYMBOLS` is not a security boundary. EIP-20 makes `symbol()` and `decimals()` optional usability methods [S6]. Any contract can return `USDC` or `USDG`; a symbol neither identifies an issuer nor proves a dollar redemption right.

Replace it with a reviewed registry keyed by `(chain_id, token_contract)`:

```json
{
  "chain_id": 4663,
  "token": "0x…",
  "decimals": 6,
  "asset": "USDG",
  "verification": "issuer-or-chain-primary-source URL",
  "price_policy": "oracle-feed-or-nominal-estimate"
}
```

Optionally pin runtime bytecode hash/proxy implementation observations, but treat upgrades explicitly; do not assume bytecode immutability.

### Prefer an allowlisted USD oracle observation

If a reputable feed is deployed and officially supported on this chain, configure its feed/proxy **address**, never discover it by symbol. For a current event, read `latestRoundData()` plus feed `decimals()`, validate a positive answer and an application-defined maximum age using `updatedAt`, and persist the feed address, round ID, answer, decimals, observation block hash, and update time. Chainlink's official guide specifies reading through the proxy and shows these returned fields [S11].

For a historical or delayed log, never apply “latest now” as though it were the price at event time. Select a historical `getRoundData(roundId)` observation whose `updatedAt` is at or immediately before the event's canonical block timestamp, and record the round. Chainlink's historical-data guide documents proxy phase IDs and warns that proxy and underlying-aggregator round IDs have different meanings [S14]. If the required historical feed data cannot be retrieved consistently at the event's block/time, the historical USD value remains null or is explicitly a later mark, not execution-time USD.

The stale threshold must be configured from the feed's documented update policy and product risk tolerance. “The RPC returned a number” is not enough to call the price current. If no independently verified feed exists on chain 4663, leave `usd_exact` null.

### DEX-derived prices are estimates

Do not treat a single swap leg as a market price. Use canonical observations over a time window, minimum trusted liquidity, and volume/outlier checks. For Uniswap V2-compatible pools, cumulative prices support a TWAP; Uniswap documents that manipulation cost rises approximately with both liquidity and averaging duration [S12]. Uniswap V3 observations instead accumulate tick and liquidity data and derive a geometric-mean TWAP [S20]. V4 needs its own verified hook/pool-state rules. Never pretend V2 math applies to V3/V4.

Store and expose:

- price kind: `oracle`, `dex_twap`, `trade_spot`, or `nominal_stable_estimate`;
- source contract/feed/pool addresses;
- source block hash(es) and time window;
- liquidity/observation thresholds;
- algorithm version;
- staleness and hop count;
- whether the USD anchor itself is an oracle observation or a nominal `$1` assumption.

Recommended UI policy:

- Label an allowlisted, fresh USD oracle conversion `oracle-priced`, not “exact.”
- Label allowlisted stablecoin nominal value `nominal $1`; surface depeg uncertainty.
- Label TWAP/spot propagation `estimated`.
- Leave value null when identity, decimals, freshness, or liquidity checks fail.

## Checkpoint, replay, and version-change procedures

### Normal restart

1. Open SQLite and validate schema/config versions.
2. Reconcile the stored `(height, hash)` cursor with the provider by hash.
3. Walk back to a common ancestor if necessary.
4. Capture a new high-water mark and range-scan from the last committed fetch cursor.
5. Start/overlap the subscription and then derive from the last stage `ingest_seq`.

### Decoder or pricing upgrade

1. Introduce a new `algorithm_version`.
2. Replay immutable canonical raw data into new projection tables or versioned rows.
3. Compare row counts, null rates, USD distributions, and known transactions.
4. Switch API reads atomically to the new version.
5. Retain the previous version until rollback is no longer needed.

Do not mutate historical “facts” to fit a new decoder. The raw log is the audit trail; projections are disposable.

### Retention and disk pressure

Append-only does not mean disk is infinite. Configure a maximum database/archive size and alert thresholds. Finalized raw partitions may be exported to immutable compressed segments with checksums, then removed from the hot database only after the archive is verified and catalogued. If no durable archive is configured, stop claiming retained history before deleting source data. Never silently evict raw events the way a UI cache evicts rows.

## Acceptance tests before stronger claims

1. **Duplicate delivery:** inject every raw message twice; raw facts and every aggregate are identical to a once-only run.
2. **Crash boundary:** terminate the process before, during, and after a batch commit; restart yields neither a hole nor double counting relative to committed input.
3. **Reorg:** ingest branch A, then replacement branch B at the same heights (including the same transaction hash if possible); all canonical projections equal a clean branch-B replay, while branch-A raw facts remain queryable as orphaned.
4. **Disconnect:** drop the socket under load; range replay fills the entire durable interval or records an explicit gap. `complete` remains false while any gap exists.
5. **Slow disk/backpressure:** delay commits until the queue reaches its high-water mark; memory stays below its bound, the reconnect path activates, and no silent loss is reported as coverage.
6. **Deterministic rebuild:** rebuild projections twice from the same raw database and compare stable checksums.
7. **Numeric precision:** exercise `uint256` maxima and tokens with unusual decimals; raw and scaled decimal strings remain exact.
8. **Anchor impersonation:** deploy/mock a token returning an allowlisted symbol at an unallowlisted address; it never receives anchor status.
9. **Stale/depegged pricing:** stale or nonpositive oracle data and low-liquidity/short-window DEX prices become null/estimated, not exact USD.
10. **Capability honesty:** make `safe`, `finalized`, block-hash queries, or archive history unavailable; status downgrades the claim rather than substituting an unlabeled heuristic.

Track at minimum: last observed/canonical/safe/finalized heights and hashes, verified coverage interval, gaps, subscription reconnects, raw queue items/bytes/age, DB batch size and p50/p99 commit latency, insert/duplicate counts, decoder cursor lag, WAL bytes/checkpoint age, reorg depth, raw/derived row rates, unpriced rate, and pricing-source distribution.

## Implementation sequence for this repository

1. Add a storage module plus dedicated writer worker; create SQLite WAL schema, migrations, raw/block append methods, and stage checkpoints.
2. Change subscription handlers to append first. Keep current in-memory tape only as a cache populated from committed rows.
3. Add fixed-high-water range catch-up and startup/reconnect replay. Require an archive-capable provider configuration before advertising historical completeness.
4. Replace `processedBlocks` with block-hash-aware event keys and canonical-chain reconciliation.
5. Move trade decoding and analytics behind the committed raw cursor; add algorithm/source provenance and deterministic replay.
6. Replace symbol anchors with a contract registry and explicit price-source classes; retain nulls where verified USD evidence is absent.
7. Add the failure/reorg/backpressure tests above, then revise `/api/status` claims from measured durable evidence.

This is intentionally incremental. It preserves the current dependency-light UI and single-host deployment while moving the truth boundary from volatile JavaScript objects to a replayable local log.

## Implementation status (2026-09-05, added by a second session)

Against the sequence above, as landed in this repository:

| step | state | where |
| --- | --- | --- |
| 1 storage module, WAL schema, atomic append; **dedicated writer worker + bounded batches** | done (worker added after the inline path wedged the main thread at ~9 min) | `capture-store.mjs`, `capture-writer.mjs` |
| 4 block-hash-aware keys + canonical reconciliation | done | `server.mjs` `alreadyProcessed`/`rollbackCanonicalFrom` |
| capability probe; safe/finalized watermarks; read-time canonicality | done | `finality.mjs` |
| exact-`blockHash` fetch with per-log hash assertion; trust tiers | done (`header-verified` reserved) | `block-fetch.mjs` |
| exact `uint256` as decimal text on every fill | done | `lossless.mjs` |
| oracle allowlist by address + contract identity; event-time rounds; staleness; provenance | done, reference-only | `chainlink.mjs`, `data/chainlink-feeds.json` |
| 3 fixed-high-water range catch-up on start/reconnect | **open** (bounded backfill only) | -- |
| 5 decode behind the committed raw cursor | **open** (decode still runs from socket objects, then persists) | -- |
| acceptance test 1 (duplicate delivery) and 5 (backpressure: bounded queue, loud overflow, main loop free under load) | done in miniature | `tests/capture-writer.test.mjs` |
| acceptance tests 2 (crash boundary), 3 (branch A/B reorg), 6 (deterministic rebuild) | **open** | -- |

## What the product must not claim

- **Not “exactly-once ingestion.”** The source may redeliver; the implementation provides at-least-once capture with idempotent local effects.
- **Not “complete” or “exhaustive”** merely because a WebSocket is connected. Completeness requires a verified scan interval and no gaps.
- **Not “historical coverage”** beyond the oldest range the provider successfully served and the app durably retained.
- **Not “finalized”** unless this chain/provider supports a semantically verified finalized head. `N` confirmations must be labeled as a heuristic.
- **Not “exact sender”** when `wallet_source` is a transfer counterparty or graph principal.
- **Not “exact trade”** when swap legs are inferred from transfer topology rather than decoded protocol semantics.
- **Not “USD” as fact** from a self-declared symbol, a nominal stablecoin peg, a single trade, or a multi-hop spot path.
- **Not “24h,” “holders,” “PnL,” or “all time”** unless the retained canonical interval and methodology actually support that window.
- **Not “reorg corrected”** until every derived projection, price, and aggregate is reversed/replayed, not just the tape row.
- **Not “exact amounts”** after conversion through JavaScript `Number`; exact raw quantities remain strings/bytes.
- **Not “cryptographically verified chain data”** when the only evidence is JSON returned by one hosted RPC.

## Primary sources

- **[S1]** Apache Kafka, *Design*. [Official documentation](https://kafka.apache.org/41/design/design/). Immediate persistent-log writes, linear I/O, consumer offsets/replay, and bounded-latency batching as the throughput model.
- **[S2]** Tyler Akidau et al., *MillWheel: Fault-Tolerant Stream Processing at Internet Scale*, PVLDB 2013. [Google Research publication](https://research.google/pubs/millwheel-fault-tolerant-stream-processing-at-internet-scale/). Persistent state and logical time for continuous, fault-tolerant processing.
- **[S3]** Paris Carbone et al., *Lightweight Asynchronous Snapshots for Distributed Dataflows*, 2015. [Paper and abstract](https://arxiv.org/abs/1506.08603). Low-overhead consistent snapshots without stalling ingestion.
- **[S4]** Apache Flink, *Stateful Stream Processing*. [Official documentation](https://nightlies.apache.org/flink/flink-docs-stable/docs/concepts/stateful-stream-processing/). Stream replay plus checkpoints for consistent recovery; asynchronous checkpoints and the exactly-once/at-least-once distinction.
- **[S5]** go-ethereum, *Real-time Events / JSON-RPC subscriptions*. [Official Geth documentation](https://geth.ethereum.org/docs/interacting-with-geth/rpc/pubsub). Current-only, connection-coupled subscriptions; finite notification buffering; `newHeads` and reorged `logs` behavior.
- **[S6]** Ethereum Improvement Proposal 20, *Token Standard*. [EIP-20](https://eips.ethereum.org/EIPS/eip-20). Optional symbol/decimals metadata and `uint256` transfer values.
- **[S7]** ethereum.org, *JSON-RPC API*. [Official Ethereum documentation](https://ethereum.org/en/developers/docs/apis/json-rpc/). Log identity/canonicality fields, `removed`, `eth_getLogs`, and safe/finalized block tags.
- **[S8]** SQLite, *Write-Ahead Logging*. [Official documentation](https://www.sqlite.org/wal.html). WAL performance, concurrency, sequential I/O, durability/checkpoint tradeoffs, and single-host constraint.
- **[S9]** SQLite, *Transaction*. [Official documentation](https://www.sqlite.org/lang_transaction.html). Atomic transactions and the single-writer model.
- **[S10]** Ethereum Improvement Proposal 1898, *Add `blockHash` to defaultBlock methods*. [EIP-1898](https://eips.ethereum.org/EIPS/eip-1898). Hash-addressed, optionally canonical state queries for coherent reads across reorgs.
- **[S11]** Chainlink, *Using Data Feeds*. [Official documentation](https://docs.chain.link/data-feeds/using-data-feeds). Proxy/feed addressing and `latestRoundData()` fields including round ID, answer, and update time.
- **[S12]** Uniswap, *Uniswap V2 Oracles*. [Official documentation](https://docs.uniswap.org/contracts/v2/concepts/core-concepts/oracles). Cumulative-price TWAP construction and the relationship between manipulation cost, liquidity, and averaging interval.
- **[S13]** JSON-RPC Working Group, *JSON-RPC 2.0 Specification — Batch*. [Protocol specification](https://www.jsonrpc.org/specification#batch). Request batching semantics; batching improves transport efficiency but does not provide transactionality.
- **[S14]** Chainlink, *Getting Historical Data*. [Official documentation](https://docs.chain.link/data-feeds/historical-data). `getRoundData`, proxy phase-aware round identifiers, and retrieval of observations from prior aggregator rounds.
- **[S15]** Harry Kalodner et al., *BlockSci: Design and applications of a blockchain analysis platform*, USENIX Security 2020. [Conference paper](https://www.usenix.org/system/files/sec20-kalodner.pdf). Append-oriented blockchain parsing, incremental parser state, reorganization caveats, and memory-efficient analytical layout.
- **[S16]** Gavin Wood et al., *Ethereum: A Secure Decentralised Generalised Transaction Ledger (Yellow Paper)*. [Protocol paper](https://ethereum.github.io/yellowpaper/paper.pdf). Receipt logs and the header `receiptsRoot` commitment.
- **[S17]** Ecma International, *ECMAScript Language Specification — Number.MAX_SAFE_INTEGER*. [Official specification](https://tc39.es/ecma262/multipage/numbers-and-dates.html#sec-number.max_safe_integer). The largest JavaScript integer whose arithmetic is guaranteed exact.
- **[S18]** Ethereum Improvement Proposal 234, *Add `blockHash` to JSON-RPC filter options*. [EIP-234](https://eips.ethereum.org/EIPS/eip-234). Hash-exact log retrieval, reorg races in height queries, and header/common-ancestor recovery after disconnects.
- **[S19]** Martin Thompson et al., *Disruptor: High performance alternative to bounded queues for exchanging data between concurrent threads*, 2011. [System paper](https://lmax-exchange.github.io/disruptor/files/Disruptor-1.0.pdf). Bounded preallocated queues, overload risk, and batching effects.
- **[S20]** Uniswap, *Uniswap V3 Price Oracle*. [Official documentation](https://developers.uniswap.org/docs/protocols/v3/concepts/price-oracles). Timestamped cumulative-tick/liquidity observations and TWAP construction.
