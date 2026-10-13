# robinhoodtrenches clone · reconstruction notes

## Source information

- Original URL: https://robinhoodtrenches.com/
- Public source repository: none found by exact-name GitHub repository search on 2026-09-04.
- Visible credit: `degenerate_defi` (linked by the deployed page).
- License: no source license was found. Treat the original implementation, branding, and data as all-rights-reserved.
- Intended use: local study and evaluation only. Rebrand and obtain permission before public deployment.
- `SOURCE`: deployed HTML, CSS, and JavaScript are preserved under `RECON/original-*` as evidence, not used verbatim as the clone implementation.
- `RUNTIME`: eight public read-only API responses are preserved under `RECON/api/`; the local `data/` directory contains the offline fixtures used by the clone.

## Technical profile

- Original: framework-free HTML/CSS/JavaScript, JetBrains Mono, REST tables, one WebSocket feed, CSS animations, no images, video, canvas, WebGL, GSAP, or Lenis.
- Clone: framework-free HTML/CSS/JavaScript served by a dependency-free Node server that indexes Robinhood Chain mainnet (chain 4663) over a pushed `eth_subscribe("logs")` stream, with an HTTP sampler and local JSON fixtures as successive fallbacks.
- Development/test runtime: Node.js 22 and Playwright 1.55+.

## Pre-clone assessment

- Complexity: L3 (data-driven single-page dashboard with live REST/WebSocket behavior).
- Recommended mode: visual/interaction reconstruction with a local fixture backend substitute.
- High-fidelity scope: information architecture, terminal palette, data density, typography, desktop layout, responsive column collapse, keyboard controls, filter, tabs, sorting, trader modal, boot replay, fill flashes, and large-trade callout.
- Approximate/substituted: the tape is a *sampled* live trade feed with USD pricing decoded from on-chain swaps (see `Live chain mode` and `Swap decoding and pricing`) layered over the captured analytics snapshot; P/L, win rate, follower flow, and pool age remain snapshot-derived because they need position history the indexer does not keep. Non-24h buttons adjust local tape depth but cannot recalculate historical P/L.
- Not cloned: the original indexer's realised P/L and per-wallet history across restarts, the server-side trader-detail API, and the original audio synthesis.
- Main risks: no public source license; original brand and third-party profile/chain links remain intentionally visible for reference fidelity; fixture data ages over time.

## Run locally

```bash
cd /Users/cno/hyper-stigmergic-morphogenesisII/website-clones/robinhoodtrenches-clone
npm start
```

Open http://127.0.0.1:8123/. Set `RPC_DISABLED=1` to serve fixtures only; copy
`.env.example` to change endpoints or the ingest budget. Opening `index.html`
without the server still works and falls back to `data/*.json`.

```bash
npm test        # offline: symbol-key units, then API, WebSocket, desktop and mobile interaction
npm run smoke   # opt-in live check against the public RPC
```

## Live chain mode

Chain identity and endpoints were established from public evidence on 2026-09-04:
`eth_chainId` returns `0x1237` (4663) over both `https://robinhood-rpc.publicnode.com`
and `wss://robinhood-rpc.publicnode.com`.

Measured limits of the free public endpoint that shape the design:

| Observation | Measurement | Consequence |
| --- | --- | --- |
| Block cadence | ~10 blocks/second (99 blocks in 10s) | Following every block needs ~10 `eth_getLogs`/s |
| Non-archive window | ~100-200 blocks (10-20 seconds) | The sampler must always target the live head, never a queued older block |
| Multi-block `eth_getLogs` without an address filter | rejected, `-32701` | Cannot batch a block range; one call per block only |
| Log range ~100 blocks back | rejected, `-32602` archive | No historical backfill without a paid token |
| Sustained request rate | 25 requests at 100ms spacing, zero 429s | ~10 req/s is tolerated in bursts |
| Original per-block design | HTTP 429 storm | Unbounded concurrency, not a low ceiling, caused it |

Those limits shaped the original HTTP design, which sampled blocks. They are now
the **fallback** path only -- see `Push ingest` below, which removes them.

### HTTP fallback (LOG_STREAM=0, or if the subscription is refused)

Because exhaustive indexing is impossible over HTTP here, that path **samples**:

- Head tracking runs on the WebSocket `newHeads` subscription, which costs no
  HTTP budget, so block height, hash and lag stay accurate even while the log
  sampler is backing off.
- Every HTTP call passes through one shared budget (200ms floor). A 429 doubles
  the spacing up to 15s; sustained success narrows it back.
- The three per-block calls (transfer logs, swap logs, block body) go out as one
  JSON-RPC batch. Splitting them into separate requests halved coverage from
  ~11% to ~5.8% in a measured run.
- Token symbol/name/decimals are fetched as a single JSON-RPC batch. Unresolved
  tokens render a shortened address and a `UNKNOWN TOKEN` flag rather than a
  guessed symbol, and their amounts stay `null` because the decimal scale is
  unknown.
- `/api/status` publishes `sampling.coverage`, `blocks_seen`, `blocks_indexed`,
  `rate_limited`, `reorgs`, `truncated_blocks` and `exhaustive: false`. The UI
  renders the coverage figure; no surface claims a complete record.

## Push ingest

The HTTP sampler reached ~9% block coverage because every block cost a request
against a rate-limited quota. `eth_subscribe("logs")` removes the quota from the
critical path entirely: the same socket already held for `newHeads` accepts a
topic-filtered log subscription and pushes every matching log.

Measured on the free public endpoint:

| | HTTP sampler | log subscription |
| --- | --- | --- |
| block coverage | ~9% (sampled) | every block carrying a qualifying swap |
| trades in a 40s window | ~200-400 | **4,053** |
| log throughput | n/a | ~590-670 logs/second |
| HTTP requests for ingest | 1 batched call per block | **none** |
| rate limits hit | routine (backoff to 400ms+) | **0** |
| price book | 35-89 tokens | 125-195 tokens |

Consequences that follow from having no per-block request budget:

- Coverage is no longer a sample, so `sampling.exhaustive` is true and
  `sampling.coverage` is **withheld** (`null`). A block absent from the tape held
  no qualifying swap; reporting "74% coverage" would have understated the ingest
  by counting empty blocks as misses.
- Logs carry no timestamp, so `newHeads` supplies it via a pruned block->time map.
- Logs arrive without block boundaries, so they are buffered per block and
  flushed when the stream moves past that block, with a timer backstop for the
  last block of a quiet stretch.
- Reorgs arrive as the same logs with `removed: true`; affected tape rows are
  dropped and a `reorg` message is broadcast.
- Token metadata moved to a queue drained by a background worker at whatever
  rate the HTTP budget allows. Ingest never blocks on it: a token whose decimals
  are unknown yields no leg that block and is picked up on a later one.
- Fills are broadcast in batches (`type: "fills"`), because ~94 trades/second
  would otherwise mean ~94 socket frames and ~94 renders per second.

### Attribution without a block body

The sampler read `eth_getBlockByNumber(hex, true)` for each transaction's sender.
The push path has no block body, and fetching one per block would reintroduce the
very quota the subscription removes. The actor is instead derived from the
transfer graph the logs already carry, and every row states which method produced
it in `wallet_source`:

| `wallet_source` | meaning |
| --- | --- |
| `tx-sender` | the transaction's `from` (HTTP fallback only) |
| `leg-counterparty` | the non-pool side of this swap leg |
| `tx-principal` | the transaction's highest-degree non-pool address |

Dropping the block body initially left **23.4%** of rows with no wallet at all.
Adding the `tx-principal` fallback brought that to **0%** (391 `leg-counterparty`,
109 `tx-principal` in a 500-row sample) with no additional request. These are
derived actors, not authenticated senders, which is why the field is published
rather than presented as a verified identity.

### Dropped subscriptions leave a hole, and the status says so

A push stream has a failure mode polling does not: while the socket is down,
every log emitted is simply gone, and the stream cannot reveal it afterwards —
a block with no matching log is indistinguishable from a block that was missed.
The first version of this ingest kept reporting `exhaustive: true` straight
through a reconnect, which made the claim false.

The disconnect boundary is now recorded explicitly. On resubscribe the range
between the last streamed block and the current head is replayed over HTTP
(`MAX_BACKFILL_BLOCKS`, 150, because the non-archive window is only ~100-200
blocks). Anything older cannot be replayed from this endpoint at all and is
recorded as a permanent hole rather than ignored. `exhaustive` is true only
while the subscription is live **and** no gap went unrecovered.

Verified end-to-end rather than by inspection, using a WebSocket relay
(`tests/ws-relay.mjs`) that proxies to the real node and can be told to drop the
connection:

| | before the drop | after reconnect |
| --- | --- | --- |
| `exhaustive` | `true` | **`false`** |
| `stream_drops` | 0 | 1 |
| `backfilled_blocks` | 0 | 46 |
| `unrecovered_blocks` | 0 | 1,285 |

with `note: "a dropped subscription lost 1285 block(s) that could not be
replayed"`. The unrecovered count is large because the naive relay could not keep
up with ~600 logs/second, so those blocks genuinely were not streamed — the
system reporting that is the behaviour working, not a miscount. On the direct
connection over a 45-second window: `drops=0, backfilled=0, unrecovered=0,
exhaustive=true`.

### The tape is now a firehose, and says so

Complete ingest surfaces ~94 trades/second, which turns a 500-row tape over every
5 seconds. No single default threshold fixes that honestly -- measured on live
data, a $500 floor still keeps only 6.6% of trades and yields ~6/second:

| floor | trades kept | rate | tape holds |
| --- | --- | --- | --- |
| $0 | 100% | ~94/s | 5s |
| $100 | 37.6% | ~35/s | 14s |
| $500 | 6.6% | ~6/s | 81s |

So the floor is a viewer control (`min size`, keyboard `m`, off by default) and
the unfiltered rate stays on screen: *"showing 150 of 500 · chain is producing 99
trades/s — the tape holds 5s"*. Hiding 93% of the chain behind a silent default
would be the "silent data hiding" failure in a new costume.

### Size filters need their own buffer

The floors are `off / $10k / $100k / $1M`. Applying them to the main tape would
have been useless: it holds ~6 seconds, and a 90-second sample of 8,413 priced
trades showed the top end is rare relative to that window.

| | trades in 90s | rate |
| --- | --- | --- |
| p50 | — | $59 |
| p99 | — | $60,939 |
| p99.9 | — | $1,374,992 |
| >= $10k | 141 | 94/min |
| >= $100k | 74 | 49/min |
| >= $1M | 14 | 9.3/min |

A `$1M` filter over six seconds would average about one row. Trades at or above
`LARGE_TRADE_USD` ($10k) are therefore kept in their own 500-row buffer served at
`/api/large`, which spans minutes rather than seconds and is checkpointed across
restarts. Selecting a floor at or above $10k reads that buffer instead of the
tape, and the count line says so: *"showing 27 of 27 · >= $100k of 500 held ·
large-trade buffer, last 4m12s"*.

Verified against the underlying rows rather than rendered text — every view
contained only trades at or above its floor:

| floor | rows | smallest in view | largest in view | source |
| --- | --- | --- | --- | --- |
| off | 150 | $0 | $169,628 | tape |
| $10k | 57 | $10,139 | $2,052,491 | large buffer |
| $100k | 27 | $102,238 | $2,052,491 | large buffer |
| $1M | 8 | $1,116,709 | $2,052,491 | large buffer |

## Swap decoding and pricing

Venues observed on 2026-09-04 over five sampled blocks: Uniswap **V4** carries the
most volume through a single PoolManager (`0x8366a39cc670b4001a1121b8f6a443a643e40951`),
**V3** across ~16 pools, **V2** marginal (1 log). All three `Swap` topics are
watched.

V4 identifies a pool by a `PoolId` hash rather than token addresses, and its
`Initialize` events are outside the non-archive window, so pool metadata cannot
be looked up. The indexer therefore identifies a trade by **shape** instead:

> A **swap leg** is two ERC-20 `Transfer` logs in one transaction moving
> *different* tokens in *opposite* directions between the *same two* addresses.

That works for V2, V3, V4 and aggregators without any pool registry. The `Swap`
logs still supply the pool addresses (`log.address`) and the venue, so the pool
side of each leg is known and the other side is the trader. `eth_getBlockByNumber`
supplies each transaction's sender for attribution.

Every price carries a **hop count** measuring its distance from real dollars:

| Hops | Meaning |
| --- | --- |
| 0 | The token *is* a stablecoin (`USDG`, 6 decimals, quotes most pools here) |
| 1 | Priced straight against a stablecoin leg |
| 2+ | Priced through another token that was itself inferred |

An anchored pass prices every token sitting next to a stablecoin at one hop, then
further passes carry prices across legs, each one hop deeper, stopping at
`MAX_PRICE_HOPS` (3). A deeper inference never displaces a shallower one that is
still fresh, and prices older than `PRICE_TTL_BLOCKS` (600 blocks, about a
minute) are treated as unavailable.

That precedence rule matters. Before it existed, a one-hop RBLX price through the
thin `Tabby` pool read **$50.27** while three stablecoin-quoted RBLX trades in the
same window agreed on **$43.48** — a 16% error. With it, a two-hop CRC price
($0.000634) tracked its one-hop price ($0.000637) to within 0.5%.

Cross-checks that the prices are real: two independent transactions in the same
block agreed on AMZN at $257.64 / $257.63 and WETH at $2454.09 / $2454.02; a later
run put MSFT at $499.28 / $499.23 / $499.17 across three trades.

Provenance is reported per row by the hop count of the side used to quote it, and
the row's asset is always the side *further* from dollars:

- `priced: "anchor"` — a stablecoin moved in this very leg. No flag.
- `priced: "direct"` — the quote token was itself priced straight against a
  stablecoin. No flag.
- `priced: "derived"` — the quote was an inference too. Renders a `~` prefix and
  an `EST. PRICE` flag.
- `priced: null` — no pricing path at all. Renders `—` and an `UNPRICED` flag.

Collapsing the first two levels into one was a real mislabel: rows like
`AMZN vs SPY` were flagged as estimates alongside `TREMP vs DJT`, even though
AMZN and SPY both hold fresh stablecoin-quoted prices while DJT's was itself
inferred. Measured over 40 seconds after the split: **anchor 390, direct 112,
derived 0** — the estimate flag now fires only when the quote is genuinely a
guess, which is rare here because the liquid tokens (WETH, AMZN, NVDA, SPY, GME)
all trade directly against USDG.

Honesty constraints applied to the live rows:

- `/api/status` publishes `pricing.priced_by` (`anchor`/`direct`/`derived`
  counts) and each row carries `quote_hops`, so the share of inferred dollars is
  auditable rather than asserted.
- Rows are `BUY`/`SELL` only because a `Swap` event in the same transaction and a
  pool counterparty establish that a trade occurred. Bare transfers with no swap
  in the transaction are not shown at all — a `Transfer` alone could be an
  airdrop, a wallet-to-wallet move, an LP withdrawal or a bridge mint.
- A row with no pricing path keeps `usd: null`, renders `—`, and is flagged
  `UNPRICED`. Tokens whose `decimals` could not be read are flagged
  `UNKNOWN TOKEN` and carry a `null` amount rather than a mis-scaled one.
- Cyclic arbitrage touches the same token on several hops; only the largest leg
  per token and side survives, so one trade is one row.
- The 24h analytics band (volume, P/L, win rate, follower flow, pool age) remains
  entirely snapshot-derived. Only the tape is live.
- Symbols are not unique, so every cache and price is keyed by address. See
  `Ticker impersonation` below.
- The 108 tracked fomo.family wallets are real accounts on chain 4663 but are
  near-dormant (nonces 1-3, zero balance), so they rarely appear. Rows are marked
  `tracked` when the transaction sender matches; only tracked handles open a
  profile modal.
- `venue` (`v3`, `v4`, `v3+v4`) stays on the API payload but is not rendered as a
  row flag: it repeated on nearly every row and crowded out the flags that
  actually qualify the number.

Reorgs and gaps: `newHeads` carries `parentHash`, so a parent mismatch or a
height that does not advance is counted as a reorg and live rows at or above that
height are dropped. Block height, hash and the live tape are checkpointed to
`runtime/state.json` and restored on restart when the chain id still matches.

## Ticker impersonation

Token symbols on this chain are self-declared and freely duplicated. A sample
tracking 482 symbols found **54 tickers claimed by more than one contract**, 164
contracts in total — 11.2% of tickers and 18.6% of live rows.

Most of that is **launchpad name reuse rather than targeted impersonation**. All
nine `RUFUS` contracts carry an identical 1,000,000,000 supply and 18 decimals,
and two are both literally named `Rufuscoin`; that is a template being run
repeatedly, and intent cannot be read from it. The hazard is real regardless — a
trader seeing `RUFUS` cannot tell which of nine tokens traded — but the tape must
not call it fraud.

The sharper case is a memecoin sharing a ticker with a **tokenised equity**, and
`name()` exposes it plainly:

| Ticker | Issuer-named contract | Squatter | Supply tell |
| --- | --- | --- | --- |
| `IBM` | `IBM • Robinhood Token` | `I BUY MEMES` | 2,139 vs 1,000,000,000 |
| `GME` | `GameStop • Robinhood Token` | `GameStop`, `GAMESTOP`, `Greatest Meme Ever` | 180,437 vs 1,000,000,000 |
| `AMC` | `AMC Entertainment • Robinhood Token` | `A Meme Coin` | 2,867,757 vs 1,000,000,000 |
| `UPS` | `UPS • Robinhood Token` | `Unemployed People Society` | 4,324 vs 1,000,000,000 |
| `PFE` | `Pfizer • Robinhood Token` | `Pump Fucking Everything` | 11,081 vs 1,000,000,000 |
| `CRCL` | `Circle Internet Group • Robinhood Token` | `Just a Circle` | — |

Tokenised equities name themselves `<Company> • Robinhood Token` and carry a
small irregular supply reflecting backed shares; squatters use a backronym and a
round 1e9 launchpad supply. `ISSUER_NAME_MARKER` detects the convention.

**That marker is not an authenticated allowlist.** Any contract may declare the
same name, so it is reported as an observation and never as proof.

### Why volume ranking is not enough

Contracts are ranked by observed traded value and the busiest is marked
`dominant`, but measurement showed that signal is weak and sometimes inverted:

- `IBM`, one window: `I BUY MEMES` did **$247.49** against the real
  `IBM • Robinhood Token` at **$55.94**. Ranking by volume points at the memecoin.
- Over a longer window the real IBM led $15,884 to $10,976 — only 1.4x.
- `HODL` had four contracts at $3,906 / $1,167 / $1,150 / $1,081, with no
  separation at all.

So `dominant` stays in the payload as evidence, but the issuer marker — not
volume — is what distinguishes a tokenised equity from a squatter.

### Disambiguation

Rows for a colliding ticker are flagged `DUPE SYMBOL` and render the symbol in
the warning colour with a short address tag beside it (`GME·153e`). A contract
that shares a ticker with an issuer-named token but is not one itself renders in
the sell colour and sets `shadows_issuer`.

The tag length is computed per group rather than fixed, because **addresses here
are vanity-mined**: 13 of 164 colliding contracts ended in `1e18` (10^18, the
ERC-20 decimals multiplier), and a fixed four-character tag left two of the nine
`RUFUS` contracts indistinguishable — an ambiguous disambiguator being worse than
none. `shortTags` grows the tag until every member of the group is unique;
`tests/symbol-key.test.mjs` pins this against the real clashing addresses.

### What the flag does and does not assert

`DUPE SYMBOL` asserts exactly one thing: *this ticker is claimed by more than one
contract this indexer has watched trade*. It is a property of the ticker string,
which is why every contract in the group carries it, including the busiest and
the issuer-named one — a holder of the real token still needs to check the
address.

It does **not** mean the row's token is fraudulent, and absence of the flag is not
a clean bill of health:

- Block coverage is ~8-11%, so a twin that has not traded in the sampled window
  is not yet known.
- A single contract impersonating an off-chain brand produces no collision at all
  and is not flagged.

Detection folds each symbol to a comparison key (`symbol-key.mjs`, unit-tested)
so an imitation collapses onto the symbol it imitates: NFKC normalization,
control and zero-width characters stripped, Cyrillic/Greek/Latin-extended
homoglyphs folded to ASCII, case folded, then everything but `[a-z0-9]` removed.
Leetspeak folding (`0`->`o`, `5`->`s`) was measured against the same sample, found
**zero** additional collisions, and is deliberately not applied: false-positive
risk for no observed benefit.

A collision is only knowable once the second contract appears, so rows already on
the tape are re-annotated at that moment, and `/api/status` publishes the registry
under `symbols.collisions` so a client can mark rows it already holds.

## Performance pass

Measured, not assumed. Two hot paths mattered; the RPC quota that caps coverage
was not one of them, since it is an external limit rather than local work.

**Client: the tape rebuilt itself 45 times a second.** `applyLiveFill` called
`renderTape` per fill, and fills arrive in per-block bursts, so a full
`replaceChildren` + rebuild of every row ran on each one. Baseline over 10s:

| | before | after |
| --- | --- | --- |
| full tape rebuilds | 450 (45/s) | coalesced to 1 per 100ms window |
| row elements built | 6,750/s | ~1,500/s equivalent |
| wall clock spent rendering | **52.5%** | ~1% |

A burst of 100 scheduled renders now performs **1**: 921ms of rebuild work
becomes 9.2ms, a 99% reduction at 150 rows (9.21ms per rebuild).

The first attempt coalesced with `requestAnimationFrame` and was wrong:
rAF is paused whenever the page is not being painted, which left the queued flag
set and stalled the tape until the next repaint — visible immediately when the
preview pane was hidden. It now coalesces on a 100ms timer, which keeps firing
regardless of paint state.

**Transfer: nothing was compressed.** `/api/tape` shipped 378-502 KB of JSON on
every load with no `content-encoding`. Responses over 1,400 bytes are now gzipped
when the client accepts it:

| endpoint | raw | gzip | saved |
| --- | --- | --- | --- |
| `/api/tape` | 378,503 B | 59,433 B | **84%** |
| `/api/traders` | 56,625 B | 13,841 B | 76% |
| `/api/status` | 2,162 B | 1,065 B | 51% |

**N+1 round trips for token metadata.** `ensureMetadata` awaited one request per
unknown token inside the per-block loop. Every unknown token in a block now
resolves in a single JSON-RPC batch: 65 tokens across 22 requests (2.95 per
request), **66% fewer round trips** out of the budget that caps coverage.

**Capped views hid their own totals.** The window buttons slice the tape to
45-400 rows and said nothing about it. The table now reports `showing X of Y`,
names the filter's match count, and surfaces `truncated_blocks` when a sampled
block held more trades than were kept.

**Unbounded caches.** `tokenMetadata` and `symbolRegistry` grew forever; both are
now capped (`MAX_TOKEN_METADATA`, `MAX_SYMBOL_KEYS`). The price book's eviction
dropped whichever key was inserted first, which could discard a hot anchor — it
now evicts the stalest entry by block.

**Server: failed metadata lookups were retried forever.** `ensureMetadata`
cached only successful resolutions, so a contract whose `symbol`/`decimals` could
not be read was re-probed on every block that touched it, consuming the
`MAX_NEW_TOKENS_PER_BLOCK` budget that directly caps sampling coverage. Failures
are now cached with a `METADATA_RETRY_BLOCKS` expiry so a transient outage still
recovers. `sampling.metadata_calls`, `metadata_tokens` and `metadata_retries` are
published; retries measured **0** after the change, and the price book grew from
35-43 to 79-89 tokens in comparable windows.

Both the compression and the `showing X of Y` disclosure carry regression guards
in `tests/interaction-check.mjs`. Each was verified by removing the fix and
confirming the test genuinely fails (`content-encoding: null`, and
`"live tape"` in place of the count) rather than passing in both states.

## Live analytics

The three bottom tabs — TOKENS BEING BOUGHT, WHO FOLLOWED WHO, FRESH POOLS —
were frozen: fetched once at page load from `data/*.json` and never refreshed,
while the tape beside them moved in real time. They are now rebuilt server-side
from the trade stream and re-fetched every 10 seconds.

Scope is **since this indexer started**, not 24h and not all-time. Four columns
need history the indexer does not hold and stay `null` rather than being
approximated from an observation window and presented as the real figure:
`liquidity`, `change24`, `volume24`, `pool_age`. The tab note states the window,
the token count and which columns are blank and why.

`/api/status.analytics` publishes `live`, `since`, `tokens_tracked` and the
`unavailable` list; when no trade has been observed yet the endpoints still serve
the captured snapshot, so the offline path is unchanged.

### The mark had to be a median, not the last price

The obvious implementation — mark = most recent observed price — produced
nonsense: `CRCL` at $502,868 and `USDG` at $32,602. Measuring the spread of
observed trade prices per token showed why:

| token | samples | median | max | max/median |
| --- | --- | --- | --- | --- |
| `WETH` | 187 | $2,454.19 | $2,455.54 | **1.0x** |
| `CRCL` | 4 | $102.08 | $474,825 | 4,651x |
| `USDG` | 7 | $0.0001 | $18,957 | **339,186,846x** |

Those outliers are real swap legs, not arithmetic errors: they involve
ticker-impersonating contracts and thin pools. A single one poisons a
last-price mark. The mark is now the median of up to 41 recent observed trades
(minimum 3 before it is trusted over the price book), which needs no extra
requests and cannot be moved by one leg. `CRCL` went $502,868 -> **$102.02**,
`WETH` -> $2,454, `GME` -> $19.39, `SPY` -> $771.66. A `since_first_buy_pct`
beyond +/-100,000% is reported as unavailable rather than as a real multiple.

Because these tables are per-contract but show a ticker, they carry the same
`DUPE SYMBOL` treatment as the tape: `USDG·d168`, `CRCL·1cb5` and `CRCL·f9d7`
are distinct contracts and render with the address tag that separates them.

The ticker itself is the dexscreener link, in the tape and all three tabs, rather
than making the reader find the separate `dex` cell at the end of the row. It
resolves to the row's **own** contract — or to its specific pool/pair id when the
row carries one — which is what makes a duplicated ticker safe to click:
`USDG·d168` opens that contract's pair, not whichever token happens to answer to
`USDG`. Links open in a new tab with `rel="noopener noreferrer"`, and the symbol
keeps its own colour (buy/sell, dupe, issuer-shadow) instead of the generic link
colour. `tests/interaction-check.mjs` asserts every row has one and that the href
matches that row's token; verified by removal (`not every tape row has a
clickable ticker`).

### Two bugs found while building it

**Price freshness compared two different clocks.** Price-book entries are stamped
with the block being *processed*, but `markFor` checked them against the chain
*head*. Those differ by the stream's lag, so every price looked stale and the
mark column was empty on all 60 rows. Freshness is now judged against the
indexer's own progress.

**`document.hidden` froze the refresh.** The refresh was skipped whenever the page
reported itself hidden — and an embedded preview pane reports `hidden: true`
while still being the view on screen, so the tables sat stale showing $42.89M
while the API was already at $241M. The guard is gone: three gzipped fetches
every ten seconds is not worth showing stale numbers as if they were live. This
is the same mistake as the earlier `requestAnimationFrame` coalescing, and the
same lesson — do not gate correctness on visibility in an embedded context.

### The log stream is delivered from the past, so ingest is hybrid

The stream looked like it was *drifting* behind the head. It is not. Measured
directly, the provider's `logs` subscription **starts** ~1,239 blocks (~124s)
behind the chain head and holds that offset while delivering at full chain rate:

```
FIRST log block 54634502   head at that moment 54635741   -> 1,239 blocks behind
t+10s gap=1242   t+30s gap=1271   t+60s gap=1284
```

Two earlier conclusions were wrong and worth recording, because both were
plausible and both were reached without measuring the right thing:

- *"We are CPU-bound."* No. `onStreamLog` costs **7-14 ms per second** and event
  loop delay sat at the monitor's 10ms resolution floor (mean 10.2ms, p99
  11.4ms). Process CPU of 6-13% hid nothing; there was nothing to hide.
- *"The endpoint cannot keep up."* No. One socket delivers logs covering **10.1
  blocks/s against 9.8 heads/s** — full chain rate. Sharding across 2 or 4
  sockets did not improve it, because there was no rate deficit to improve.

Coverage was therefore always complete; the problem was purely positional, and
the symptom was that the tape showed two-minute-old trades beside a header
reading `head lag 0.0s`.

Ingest now uses both sources for what each is good at:

| source | role |
| --- | --- |
| HTTP head tracker | reads the newest blocks so the tape is current |
| log subscription | fills in everything behind it, complete, ~2 minutes late |

`processedBlocks` (bounded) keeps a block from being indexed twice — the tape is
far too short to dedupe by fill id across a two-minute delay. Result: the tape's
newest row is **2.1s old, median 25s**, in true time order, while `exhaustive`
stays true and pricing holds at 100%. The header shows both clocks
(`head lag 0.1s · stream 17s behind`) rather than implying one.

### Two timestamp bugs this exposed

Logs carry no timestamp, and the stream's blocks are far enough back that their
heads were never observed this run, so `headTimestamps` missed and the code fell
back to `Date.now()`. **That stamped two-minute-old trades as current** — the
whole tape looked fresh because it was lying. Timestamps are now interpolated
from the newest observed head and the measured block time, and every row carries
`ts_estimated` saying which it is.

The first interpolation was 10x wrong: it measured block time between
*consecutive* heads. Block timestamps are whole seconds and this chain makes ~10
blocks per second, so most adjacent pairs differ by 0 and the few that differ by
1 taught "1 second per block". Stream rows aged as 24 minutes old instead of 2.
Block time is now measured across a span of at least 50 blocks, and the
interpolated ages match `stream_lag_blocks` divided by the block rate.

## Durable-correctness slice (finality, identity, trust, exact numbers)

Built after a second session landed `capture-store.mjs` (SQLite WAL, single
`BEGIN IMMEDIATE` writer, `(chain_id, block_hash, tx_hash, log_index, address)`
event identity, orphaned data retained but excluded from canonical reads),
`chain-trust.mjs`, hash-aware dedupe, parent-hash ancestry checks and
`rebuildDerivedState`, with its reasoning in `INGESTION_RESEARCH.md`. This slice
adds the gaps that document names, as new modules with their own tests, wired
into `server.mjs` through one anchored patch that aborts if any anchor moved.

Every premise was verified against chain 4663 before building:

| premise | evidence |
| --- | --- |
| `safe` / `finalized` tags served | ~660s and ~1034s behind head |
| `eth_getLogs` by exact `blockHash` (EIP-234) | works; unknown hash returns error `-32000 "unknown block"`, not `[]` |
| Chainlink feeds on this chain | 33 tokenized-equity feeds in Chainlink's own registry, 8 decimals, 24h heartbeat |
| contract-level equity identity | `uiMultiplier()`/`oraclePaused()`: real IBM answers `1`/`0`, squatter reverts on both |
| `decimalAmount` lossy | `123456789012345678` tokens rounded to `...680`; live: **455 of 500 fills** exceed Number precision |

### Modules

- `lossless.mjs` -- `uint256` to exact decimal text; `Number` only as a labelled
  approximation with an `exact` flag. Live example: NVDA `1.07300556` was really
  `1.073005563472929076`.
- `finality.mjs` -- capability probe, watermarks, `canonicality()` in the
  research doc's vocabulary. Without a served tag nothing is called safe or
  finalized; depth-based confirmation is named `confirmed_N`, never "finalized".
  **Canonicality is computed at read time**, so a row is promoted
  unconfirmed -> safe -> finalized as the watermarks pass it.
- `block-fetch.mjs` -- hash-pinned log fetch that asserts every returned log's
  `blockHash`; a mismatch discards the whole response. Trust tiers:
  `provider-testimony` (any JSON from one hosted RPC), `hash-pinned`
  (exact-hash fetch, all hashes matched), `header-verified` (**reserved, not
  implemented**: receipts proven against a canonical `receiptsRoot`).
- `chainlink.mjs` -- registry keyed by proxy address; phase-aware
  `(phase << 64) | round` walk-back for event-time rounds; the **two-factor
  gate**: a feed joins a token only if the token passes the contract probe, so a
  squatter named `GME` never inherits the real GME feed.

### Two defects the tests caught in the oracle path

Round 1 of the GOOGL feed's phase answers **$36,291,999,999** and round 0
returns zeros. Both are *structurally* valid (positive, timestamped), and the
first walk-back implementation returned the $36B round as an event-time price.
Two semantic gates now apply, both from the research doc's rule: a candidate
older than the feed's heartbeat *at event time* is `stale-at-event-time`, and a
candidate that jumps >50x from its valid neighbour is `implausible-jump`.
`findRoundAt` returns `{round, reason}` so status can say why a price is absent.
Every guard was verified by removing its fix and watching the test fail.

### Cross-validation of the pricing engine

With oracle enrichment live, execution prices agree with the independent
Chainlink reference: **NVDA $230.53 vs $230.24 (+0.13%)**, GME within +0.5%.
Equity feeds update 24/5 on market hours (a 17-hour-old round is "fresh" by its
own heartbeat), so the oracle is a reference and identity source; the swap-leg
execution price stays primary.

### Budget findings, all measured

The first wiring saturated the RPC budget at 4.7 of 5 slots/s and starved the
head tracker (85 -> 5 blocks/min). Instrumenting every slot consumer showed:

| cause | fix | result |
| --- | --- | --- |
| metadata worker started per new token: 73 one-token batches/min | 300ms debounce | **1.0 -> 3.0 tokens per request** |
| one `latestRoundData` call per feed per minute | one batched request for all 33 feeds | 33 slots -> 1 |
| head tracker pinning `head-2` while the stream was *at* the head; dedupe discarded the result | engage only when `head - streamBlock >= 20` | 0 wasted fetches, 75/75 idle ticks at lag 1 |
| concurrent fills for a new token each fired a probe | singleflight in `probeEquityToken` | duplicate probes gone |
| unbounded historical walk-backs | `ORACLE_WALKS_PER_MINUTE` cap | 4 skipped, 0 rate limits |

The head-tracker finding corrects an earlier claim in these notes: the
subscription's delay is **dynamic** (1,239 blocks at one measurement, 0-1 an
hour later), not roughly constant. The hybrid design stands; its trigger is now
lag-aware. `hash-pinned` rows therefore appear only during a lagging stretch.

### The durable store wedged the main thread, and how that was found

A 12-minute run with the capture store wired inline stopped answering HTTP.
Evidence, in the order it was gathered:

- `ps`: state **UN** (uninterruptible I/O wait), CPU 1-3% -- not a spin.
- WAL grew 20.9 -> 21.3 MB in 6 s and the main file 453 -> 479 MB: the process
  was **making progress**, so not a deadlock.
- TCP connect to the port **refused**: the accept queue had overflowed because
  the event loop never returned to it.
- `sample` of the main thread: `sqlite3_step` -> `sqlite3BtreeIndexMoveto` via
  `node::sqlite::StatementSync::Run` in the hot frames.
- DB arithmetic: 169,913 events / 3,532 blocks ~ 48 raw logs x 690 B of JSON per
  block, ~20 MB/min committed **synchronously on the main thread**, plus a
  cascade prune per block into a `WITHOUT ROWID` composite-key tree.

`node:sqlite` is synchronous by design. The research doc had prescribed exactly
the missing piece -- "the WebSocket callback should only enqueue; a dedicated
database worker flushes in bounded batches" -- and the status table had marked
that step done when only the store was. Corrected.

Fix: `capture-writer.mjs`, a `worker_threads` writer owning its own connection
(SQLite WAL: one writer, many readers; the main thread keeps a connection for
reads and the rare reorg `orphanFrom`, serialized by `BEGIN IMMEDIATE` and
`busy_timeout`). A bounded queue flushes on 50 ms / 500 records / 4 MiB, one
transaction and one prune per batch (`CaptureStore.appendBlocks`, additive;
`appendBlock` delegates and its tests are unchanged). Overflow is counted,
surfaced in status, and downgrades `exhaustive` -- never silent.

| | inline (before) | worker (after) |
| --- | --- | --- |
| `/api/status` latency at ~10 min | **3.2 s, then refused** | **6-20 ms** |
| main-loop stall under 28,800-event test load | >1 s per batch (synchronous) | max **6.5 ms** |
| commit p99 | n/a (blocked the loop) | ~30 ms live, 181 ms in the test |
| queue / drops / overload | n/a | 0 / 0 / false |

The pane server on 8127 had reached the same state (10.5 min up, 3.2 s
responses, 473 MB) and was restarted on the fixed build.

### `GET /api/verify/:address` -- the atomic unit under every product idea

One address in, one conservative verdict out, composed (`verify.mjs`, pure and
unit-tested) from facts the indexer already holds plus a live contract probe for
addresses it has never seen trade:

| verdict | rule |
| --- | --- |
| `verified-equity` | contract answers `uiMultiplier()`/`oraclePaused()`; feed attached when its base has one (IBM has none and is still verified) |
| `verified-stablecoin` | address on the configured `TRUSTED_ANCHORS` allowlist; a metadata mismatch is surfaced, not hidden |
| `impersonation-risk` | shares a ticker with a verified contract and is not one |
| `unverified` | everything else -- most memecoins. "Unknown", never "fake": nine `RUFUS` contracts with no verified peer are unverified, not impersonation |

Packaged as the first product surface -- contract, batch, badge, limits and
CORS are specified in `VERIFY_API.md`. Two limiters guard it: per client (60/min,
`429` + `retry-after`) and a **global cap on live probes** (20/min), because a
never-seen address costs 2-4 RPC calls from the indexer's own budget and an
attacker hammering random addresses would otherwise starve ingest; past the cap
a verdict is composed from held facts and says `probe: "skipped-budget"`. The
badge is a plain SVG for `<img>` with the symbol clamped and XML-escaped. The
top-level key set is frozen by test.

Each response carries the evidence list, ticker sharing (`shared_by`, `dominant`,
address tag), the trade-median mark, the oracle observation with provenance and
execution-vs-oracle divergence when both exist, and a trust note stating that
identity comes from contract behaviour plus an allowlist while prices are
provider testimony. Verdicts cache for 60 s.

### Two limits found by the 12-minute stability run

- **Canonicality promotion is unobservable from the in-memory tapes by
  construction.** `/api/large` turns over in minutes; no row ever ages the ~10
  minutes (6,000 blocks) needed to cross the safe watermark. The read-time
  overlay is unit-tested (`finality.test.mjs`) but observing it end to end needs
  an API that reads *old* rows from the durable store -- the same "history" gap
  every product idea shares.
- **Writer commit p99 climbs with DB size**: 29 -> 67 ms over 8 minutes as the
  capture file grew to its 176 MB plateau. On the worker thread this never
  touched the main loop (status max 167 ms, median 11 ms, zero timeouts), but
  the per-batch cascade prune is the growing cost and belongs on its own
  low-frequency schedule if retention is raised.

### Still not defended

- `header-verified` is a name, not code: no receipt-root proof exists.
- One provider is still trusted; the official-RPC cross-check was manual, once.
- The Chainlink registry is Chainlink's published JSON, pinned by address; it is
  not independently attested here.

## Hostile-input and memory audit## Hostile-input and memory audit

Chain data is attacker-controlled: anyone can deploy a token whose `symbol()` and
`name()` return whatever they like, and the indexer renders those strings. The
app was attacked with them rather than assumed safe.

### Script injection: already safe, and now guarded

Payloads pushed through the real client render path — `<script>`, `<img
src=x onerror=…>`, `<svg/onload=…>`, and an attribute breakout — produced
**0 executions, 0 script/img/svg/iframe elements, 0 event-handler attributes**.
Row cells are built with `textContent`, which cannot parse markup. The single
`innerHTML` sink is the readout, and every chain-derived value in it
(`best.symbol`, `biggest.symbol`, the collision and pricing notes) passes through
`escapeHtml`.

### Denial of display: a real defect that escaping does not cover

A 5,000-character symbol rendered in full and pushed the tape's scroll width to
**69,387px against a 620px viewport** — the table unreadable for every viewer,
with no script involved. Two invisible hazards sat alongside it: a right-to-left
override (U+202E) visually reverses everything after it, so a symbol can render
as a different word than it is, and zero-width characters pad a name invisibly.

Fixed at the boundary where chain data enters (`displayText` in
`symbol-key.mjs`, applied in `buildTokenMetadata`): NFKC normalize, line breaks
and `\p{Zs}` separators to a single space, all remaining `\p{C}` removed, then
clamped to 24 characters with an ellipsis. The issuer-marker check runs on the
**raw** name so the sanitiser cannot be used to hide or forge it, and only
sanitised text is ever published.

Two subtleties the tests caught, both real:

- Stripping `\p{C}` before collapsing whitespace welded `AAA\nBBB` into
  `AAABBBCCC`. Whitespace is now converted to a space first.
- JavaScript's `\s` **matches U+FEFF**, so the naive fix turned a zero-width
  character into a visible space — the sanitiser inventing content. U+FEFF is
  deliberately excluded from the space set and falls to the `\p{C}` pass.

CSS caps every chain-derived cell (`.symbol`, `.clickable`, `.dim`, `.flag`) at
22ch as defence in depth, so the layout does not depend on the server sanitiser
being the only path. Re-running the same attack with the fix in place: scroll
width **727px** against 620px, no viewport overflow, still no execution.

### Memory

Stable under sustained push load: **81 -> 79 -> 69 MB RSS while processing
46,764 logs** over 76 seconds, with the metadata queue draining to 0. Every
long-lived structure is bounded:

| structure | bound |
| --- | --- |
| `indexer.liveTape` | `MAX_TAPE` (500) |
| `tokenMetadata` | `MAX_TOKEN_METADATA` (20,000) |
| `symbolRegistry` | `MAX_SYMBOL_KEYS` (20,000) |
| `priceBook` | `MAX_PRICE_BOOK` (4,000), evicting the stalest by block |
| `headTimestamps` | pruned past 5,000 entries |
| `logBuffer` | `MAX_BUFFERED_BLOCKS` (64) |
| `metadataQueue` | `MAX_METADATA_QUEUE` (5,000) |
| client `seenFillIds` | cleared past 4,000 |

`logBuffer` and `metadataQueue` had no hard cap before this audit. Both are
drained by normal operation — block advance, the flush timer, the metadata
worker — but a stalled stream or sustained rate-limiting could have grown either
without limit, so both now have a backstop independent of that logic.

### Content-Security-Policy

Nothing in the current code lets a chain string reach an HTML parser, but that is
a property of the code rather than an enforced boundary. The header is that
boundary, and it is derived from what the page actually loads rather than copied
from a template:

```
default-src 'none'; script-src 'self';
style-src 'self' https://fonts.googleapis.com;
font-src https://fonts.gstatic.com; img-src 'self' data:;
connect-src 'self'; base-uri 'none'; form-action 'none';
frame-ancestors 'none'; object-src 'none'
```

Notes on the derivation:

- No `'unsafe-inline'` is needed for scripts or styles: the page has no inline
  `<script>` and no inline `<style>`. The single JS style write
  (`callout.style.animation`) goes through CSSOM, which CSP does not govern.
- `connect-src 'self'` covers the same-origin `/ws` upgrade in current browsers,
  verified by connecting under the policy. Scheme literals were tried first and
  removed: they were redundant, and one of them (`wss://localhost:`, missing its
  port wildcard) was an invalid source the browser reported and ignored — the
  kind of typo that silently weakens a policy.
- `data:` is allowed only for `img-src`, for the inline SVG favicon.
- Served on every response including 404s and gzipped bodies, alongside
  `x-content-type-options: nosniff` and `referrer-policy: no-referrer`.

Enforcement is asserted, not assumed. In-browser the tests inject an inline
`<script>` and attempt an off-origin fetch: both must be blocked. The header is
also checked directive-by-directive, because a policy that merely *exists* while
allowing `'unsafe-inline'` would pass a presence check. Both guards were verified
by removing the fix — deleting the header fails with `no CSP on /`, and adding
`'unsafe-inline'` fails with `CSP must not allow unsafe-inline/eval`.

### What is still not defended

- **One provider is trusted implicitly.** The stream comes from a single
  endpoint. Its block hashes were cross-checked against Robinhood's official RPC
  once, by hand, and matched exactly — but that check is not continuous, and
  nothing would currently detect an endpoint that started serving wrong data.
- **Reorg handling is untested against reality.** `removed: true` logs are
  handled and drop the affected rows, but zero have been observed in any run, so
  that path has never actually fired.
- The `• Robinhood Token` issuer marker is a naming convention, not an
  authenticated allowlist; any contract may declare it.
- Homoglyph folding covers a curated Cyrillic/Greek/Latin-extended set, not the
  full Unicode confusables table.
- The Content-Security-Policy is now in place (below), so the earlier gap is
  closed.

## What changed from the reference

- Reimplemented the UI in original code rather than shipping the captured deployed JavaScript/CSS.
- Replaced the remote API/WebSocket with a local server that reads the chain directly and labels every surface with what is live, what is sampled, and what is snapshot.
- Added keyboard-focusable trader names and semantic headings/sections without changing the visible terminal layout.
- Kept the mobile document at the viewport width instead of preserving the reference page's measured 655px horizontal overflow at a 390px viewport.
- Kept all external chart/profile/address links read-only and opening in a new tab with `noopener noreferrer`.
- Included no trackers, pixels, wallets, credentials, trading actions, or write APIs.

## Original vs clone

| Module | Original | Clone | Difference / tradeoff | Evidence |
|---|---|---|---|---|
| Status/hero | Inverse status bar, four-line chain readout | Same visual grammar, plus live block height, head lag and a `sampled N/M blocks` coverage figure | Coverage is partial and stated as such | `RECON/screenshots/*-1440.png` |
| Tape | Up to 150 live, flashing rows | Sampled on-chain swaps, classified `BUY`/`SELL` and priced in USD, streamed over the captured rows | Partial block coverage; derived prices marked `EST. PRICE`; no position/P-L history per row | `RECON/api/tape.json`, `server.mjs` |
| Closed/traders | Live REST results, sortable leaderboard | Captured 24h results, sortable leaderboard | Historical windows are approximate | `RECON/api/closed.json`, `RECON/api/traders.json` |
| Bottom tabs | Tokens, follower flow, fresh pools | The reference tabs plus a rolling 30-minute pulse for most bought, most sold, and clean momentum | Pulse uses timestamped rows retained by the selected tape source; it is not complete market activity | `tests/pulse-dashboard-browser.test.mjs` |
| Trader details | Server-fetched bags/history and P/L curve | Accessible summary modal from leaderboard fixture | Detailed bag/history API is not cloned | `tests/interaction-check.mjs` |
| Mobile | Column hiding plus measured horizontal overflow | Column hiding with contained horizontal table scrolling | Intentional usability improvement | `RECON/screenshots/*-390.png` |

## Evidence-backed score

- Source evidence: 4/5 — deployed sources, runtime captures, API fixtures, screenshots, routes, and interactions are present; repository/license are absent.
- Structure fidelity: 5/5 — all visible modules, table schemas, link density, and single-route architecture are represented.
- Visual fidelity: 4/5 — manual screenshot inspection is close; automated desktop diff is 26.68%, affected by different live rows, explicit offline labels, and a 326px full-page height difference.
- Motion/interaction: 4/5 — controls, replay, flash/callout, filter, sort, tabs, modal, and shortcuts work; live socket and sound are omitted.
- Responsive: 4/5 — 1440/768/390 captured and tested; mobile intentionally fixes the reference overflow.
- Functional completeness: 4/5 — main browsing path is complete and console-clean; no live backend or detailed trader history.
- Content replacement: 2/5 — this is a reference-faithful clone, so original public data/brand remain with explicit attribution and snapshot labeling.
- Legal/deployment safety: 2/5 — trackers are absent and risk is documented, but there is no public source license; do not deploy publicly as-is.
- Total: 29/40 for the local visual/interaction clone scope.

## Replacement map

- Page labels and structure: `index.html`
- Palette, typography, spacing, responsive behavior: `style.css` variables and media query
- Controls, rendering, replay, formatting, links: `app.js`
- Snapshot content: `data/*.json`
- Evidence captured from the original: `RECON/`
- Images/media/3D: none used by either site

## Verification

- [x] `node --check app.js`
- [x] `npm test` — desktop and mobile controls passed; browser console errors: 0.
- [x] Original and clone recon at 1440, 768, and 390 widths — both reported console errors: 0 and page errors: 0.
- [x] Single-route crawl — original and clone returned HTTP 200 with one route each.
- [x] Interaction probe — original 8/8 changed actions, clone 16/16 changed actions; both reported zero console errors.
- [x] Visual diff recorded at `RECON/visual-diff-1440.json` — changed-pixel ratio 0.2667967572, visual score 2/5 from the automated pixel metric.
- Unverified: parity with the original indexer's trade classification and pricing, sustained multi-hour reconnect/reorg behavior, original sound behavior, and the remote server-side trader-detail payload.

### 2026-09-11 — clean shortcut and rolling 30-minute pulse

- Added a visible `C clean:on/off` control synchronized with the existing clean checkbox and keyboard shortcut.
- Added a `D 30m pulse` shortcut and `30M PULSE` tab with separate most-bought, most-sold, and most-potential panels.
- Rankings include only timestamped rows from the last 30 minutes. The panel states its retained-row count, priced-row count, retained span, selected tape source, and that the source is not complete market activity.
- `MOST POTENTIAL · CLEAN MOMENTUM` always excludes warning-labeled tokens. Its displayed score is a relative momentum score, not a probability or recommendation: 45% normalized net buy flow, 35% unique-buyer breadth, and 20% buy activity, weighted by buy pressure.
- With `C clean` enabled, the tape and the bought/sold rankings hide source warning labels; unassessed tokens can remain and are described as such.
- Browser verification passed earlier in this task with installed Google Chrome: visible clean control, click/keyboard synchronization, 30-minute aggregation, warning exclusion, old-row exclusion, and coverage disclosure. A later rerun was blocked before assertions by the host disk being full (`ENOSPC` in Playwright temporary artifacts; alternate `TMPDIR` allowed creation but Chrome then exited during launch). Live in-app browser inspection showed both controls and all three populated ranking panels against the streaming reference feed.


## 2026-09-05 — tape froze for two hours after a refused log subscription

Symptom: newest tape rows two hours old while `last_block` was live and `lag_seconds` 0.03. Status showed `ingest: http-sampler`, `stream_lag_blocks` growing by ~250/min, `blocks_indexed` frozen, `blocks_failed: 0`, `rate_limited: 0`. Server log: `log subscription refused: Internal error; falling back to HTTP sampling`.

Cause (two defects): after a websocket reconnect the provider refused `eth_subscribe("logs")`; the fallback sampler took its target from `sampler.pendingBlock`, which only the websocket `observeHead` sets, so it compared a stale target against `lastIndexedBlock` and slept forever without counting anything; and the refusal was never retried.

Fix: the sampler follows `indexer.lastBlock` from any source (walks forward within `SAMPLER_MAX_BACKLOG`, jumps to the head beyond it) and always advances past a block it visited; a refused subscription is re-requested with backoff (`LOG_RESUBSCRIBE_MS` → `LOG_RESUBSCRIBE_MAX_MS`), counted as `log_resubscribe_attempts`; the readout says "stream refused · sampling head, retrying" instead of "stream 2h behind". Regression: `npm run smoke:resubscribe` drives the relay with `RELAY_REFUSE_LOGS=1` and asserts sampler progress then resubscription (goes red with `LOG_RESUBSCRIBE_MS=600000`). `backfillGap` stays capped at `MAX_BACKFILL_BLOCKS`, so the hole is reported as unrecovered rather than replayed.
