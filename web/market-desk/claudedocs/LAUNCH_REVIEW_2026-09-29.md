# rhtrenches clone — pre-launch review (2026-09-29)

Scope: Hyperliquid page, stocks side, overall UI, data stream, ingestion, data
management, persistence ("what to save at launch"), memory. Read-only review:
no source file was changed.

**Verdict: NO-GO for a public launch as-is.** Two confirmed P0s can be exploited
by one anonymous HTTP request each. There is also a legal/wording P0 and a
disk P0. None of them is a large fix.

## How this was checked

| Check | Result |
|---|---|
| Every test file run individually (`tests/*.test.mjs` + `interaction-check.mjs`, 65 files) | **53 pass, 12 fail**. All 12 are Playwright browser tests failing with `Executable doesn't exist … chrome-headless-shell`, because Chromium is not installed. Browser tests: **not run**. |
| Live boot on scratch port 8199 (temp DB/state paths, public RPC, `CAPTURE_RETENTION_BLOCKS=6000`), 16 samples over 5 min | RSS 110 → 206–234 MB and levelling off. `/api/status` 2–12 ms. Capture DB 6.9 → 135 MB (**~0.43 MB/s ≈ 36 GB/day if unbounded**). `state.json` 873 KB after 5 min. |
| Static-file probe on the same boot | See P0-1 (all 200 responses). |
| Malformed-URL probe on an offline boot (port 8198) | `GET /%E0%A4%A` → **process died** with `URIError: URI malformed at serveStatic (server.mjs:2929)`. |
| Five parallel code reviews (Hyperliquid, stocks, stream/ingestion, persistence/memory, UI/security) | Findings below. Every P0/P1 here was either re-read at the cited line or reproduced live; the tag says which. |

Not run: browser tests, load tests, any timing on the real 8.7 GB `runtime/capture.sqlite`.

## P0: launch blockers

**P0-1. The static server serves almost the whole project folder, including secrets on macOS.** `[reproduced]`
`server.mjs:2929-2931` uses a denylist (`runtime/`, `RECON/`) and the check is case-sensitive.
Live results:
- `/Runtime/session-secret` → 200, 64 bytes. This is the HMAC key for `rht_session` cookies, so anyone who has it can forge a session for any wallet.
- `/RUNTIME/state.json` → 200. `/Runtime/capture.sqlite-wal` → 200.
- `/server.mjs`, `/package.json`, `/AGENTS.md`, `/TOKEN_SYSTEM_DUE_DILIGENCE.md`, `/tests/*`, `/node_modules/*`, `/data/*` → all 200 on any OS.
- A deploy that uses a `.env` file would expose it as `/.env`.

Fix: serve from an explicit allowlist (a `public/` directory or a Map of the ~30 shipped files), reject dotfiles, and check the `realpath`. After the fix, rotate `runtime/session-secret` (or set `PLATFORM_SESSION_SECRET`).

**P0-2. One malformed request kills the server.** `[reproduced]`
- `decodeURIComponent` at `server.mjs:2929` (static files) and `:3239` (`/api/trader/`) throws on a bad `%` sequence.
- The `createServer(async …)` handler at `:3036` has no try/catch, and the code has no `unhandledRejection` or `uncaughtException` handler.

Fix: a safe-decode helper that returns 400; wrap the handler body in try/catch; add a process-level handler that logs the error.

**P0-3. Unbounded capture retention by default.** `[measured]`
- `server.mjs:111`: `CAPTURE_RETENTION_BLOCKS … ?? 0`, where 0 means keep everything.
- Measured growth is ~0.43 MB/s, about 36 GB/day. The disk has 15 GiB free, and `runtime/` already holds 8.7 GB `capture.sqlite` plus the 3.3 GB `verified-history.sqlite`.
- Capture auto-pauses below 1 GiB free, on a disk shared with Postgres.
- Only the root `.claude/launch.json` sets 6000. `npm start` does not.

Fix: a finite default; see "What to save at launch".

**P0-4. Portfolio Lab and the sizing column read as personalised investment advice, and there is no disclaimer anywhere.** `[read]`
- `portfolio.html:32` says "Choose your portfolio."; there are "Investing / Intraday trading" tabs.
- `portfolio-examples.mjs:24-33`: "rank it by 15m move and equally budget up to five names … Rebuild … before acting and every 15 minutes".
- `stocks.html:27`: "size a position within your risk budget". `stocks.js:297-298`: "Size in Portfolio Lab" / "Add to portfolio" / "Apply suggested target".
- Hyperliquid has a "Daily forecast watch" section and "Today's pairs to investigate".
- No page says "not investment advice" or "not affiliated with Robinhood", yet pages are branded "Robinhood 98" with an "RH" icon.

Counsel already flagged managed portfolios. Fix: get counsel sign-off, or launch without Portfolio Lab and the ceiling column. Add a site-wide not-advice / non-affiliation footer either way.

## P1: fix before or right after launch

### Security and HTTP
1. **Synchronous gzip per request, with no global rate limit.**
   - `server.mjs:1172` runs `gzipSync` on every response, including the 5.3 MB `account-privy.js`.
   - Only `/api/account/*` and `/verify*` are limited, so a loop can stall the event loop, which also stalls ingestion.
   - Fix: precompress static files once, cache `/api/*` responses for 3–5 s, and add a per-IP limiter.
2. **Proxy settings fail silently.**
   - Without `PUBLIC_ORIGIN=https://…`, cookies are sent without `Secure`, the SIWE domain comes from the `Host` header, and all users share the proxy's rate-limit bucket.
   - `TRUST_PROXY=1` trusts the left-most `X-Forwarded-For`, which the client can spoof (`server.mjs:343-346`, `:412`).
   - Fix: refuse to start in production without an https origin, and take the right-most trusted hop.

### Data stream and ingestion
3. **One hash mismatch at the tip orphans the whole history, on the main thread.** `[read: server.mjs:890-893]`
   - `rollbackCanonicalFrom(history.from)` → `orphanFrom` runs as one synchronous UPDATE over every row since `history.from`.
   - A 1-block reorg, or a load-balanced RPC disagreeing on a hash, freezes the loop and leaves history non-canonical permanently, because the public RPC won't re-serve it.
   - Fix: walk `parentHash` back to the fork point and run the orphan in the writer worker, in chunks.
4. **One writer error permanently stops durable capture.**
   - `capture-writer.mjs:67/111`: after `fail()`, `ready` stays true, so every later block is logged as a "capture queue overflow" gap.
   - The in-flight batch (up to 500 blocks) is dropped with no gap record.
   - Fix: record the lost range, set `ready=false`, and respawn the worker with backoff.
5. **No liveness watchdog on the upstream WebSocket** (`server.mjs:2666`). A half-open socket freezes the tape indefinitely. Fix: reconnect when no head has arrived for N seconds, and send pings.
6. **Gap backfill doesn't keep up on the default config.**
   - `historyTick` confirms about 1 block/s against ~10/s produced.
   - The range skipped over at restart (`server.mjs:1313`) is never recorded as a gap, so `unrecovered_blocks` reads 0.
   - Fix: record the cursor-to-head range at boot, and stop claiming "awaiting backfill" when there is no archive RPC.
7. **Removed-log storm.** Each `log.removed` (`server.mjs:2395`) runs a full rollback and clears the metadata and pool caches, so a reorged block with hundreds of logs means hundreds of rebuilds. Fix: dedupe by (block, hash) and invalidate only from that height.
8. **An oversized `fills` frame disconnects every client.**
   - A batch can hold 5,000 fills (`server.mjs:2272`), but a socket's buffer limit is 1 MB (`websocket-output.mjs:6`).
   - Any catch-up burst over ~700 fills destroys all sockets, and a reconnect storm follows.
   - Fix: split frames to stay under the byte budget.
9. **The full reference-feed snapshot goes to every client on every upstream message** (`server.mjs:73`, `rhtrenches-feed.mjs:135`). Fix: send deltas, and only to subscribed sockets.
10. **Boot scans and RPC backoff.**
    - Boot JSON-parses every canonical evidence payload after `listen()` (`:1308`) and repeats it every 30 s while the RPC is down (`:2922`).
    - 403 and 5xx responses get no backoff (`:638`), so a provider that bans us keeps receiving ~5 req/s.

### Persistence and memory
11. **Turning on retention for the existing 8.7 GB DB runs one giant DELETE** (`capture-store.mjs:279-282`). With `auto_vacuum=0` the file never shrinks. Do not enable it in place; see the migration below.
12. **`state.json` is rewritten up to ~4×/s but only read when SQLite is empty.**
    - `server.mjs:1282-1300` does a non-atomic `writeFile` (~0.9–1.7 MB) plus a main-thread `JSON.stringify` after every block.
    - Fix: skip it when capture is enabled; otherwise write every ≥60 s via tmp+rename.

### Stocks
13. **Stock Flow's "Bought/Sold/Most bought" uses unverified swap legs.** `[read: server.mjs:2028]`
    - `stockFlow.ingestFills` has no `pool_verified` or `wallet_settlement_verified` gate, which breaks the AGENTS.md Buy/Sell rule.
    - Fix: aggregate only verified legs, or relabel the rest "swap leg (unverified)".
14. **Oracle price ignores `uiMultiplier`.** `[verified data]`
    - 12 of 194 official assets have `currentMultiplier ≠ 1` (for example CRWD = 4.0).
    - `chainlink.mjs:165` `usd_approx` is never scaled, but `stocks.js:247` labels it "per token". That makes `trade_vs_oracle_pct` (`stocks.mjs:126`) show a ~300% spread on CRWD.
    - Assumption: Chainlink equity feeds price one share; not verified.
    - Fix: multiply by the catalog multiplier, or suppress the comparison when the multiplier is not 1.
15. **Mint/burn USD falls back to the share price** (`server.mjs:3105`, `underlying_mid_usd`). This is wrong by the multiplier. Fix: use `token_mid_usd` only, otherwise mark the row unpriced.
16. **Every successful catalog poll (~4 min) triggers `rebuildDerivedState`** (`server.mjs:1557`), even when the catalog is unchanged. That goes against the AGENTS.md no-rebuild-on-clock rule. Fix: rebuild only when the content changes.
17. **Robinhood `/rhj/prices` quotes are redistributed publicly.** Terms are unverified, and exchange data may carry licence limits.

### Hyperliquid
18. **The tape cursor wedges permanently.** `hyperliquid-tape.mjs:55-57` throws "cursor moved backwards" and never resets. Fix: reset to now minus lookback and clear rows.
19. **The poll is client-driven, so the cursor freezes with 0 viewers.**
    - The first visitor hours later replays old fills at one 500-row page per 3–5 s ("catching up").
    - Fix: reset a stale cursor, and loop pages while `more` is true.
20. **Rows that arrive `anchoring` never update**, because they are deduped by tid and the cursor moves on. Fix: re-read a trailing window and upsert by tid, or reword the label.
21. **All Hyperliquid data comes from third-party sites, not Hyperliquid itself.**
    - The tape and books use undocumented `hyperliquidated.dev/api/v2/*`.
    - The forecast is a regex scrape of `stats.scottphillipstrading.com/forecast/`, with no link to the source and no evidence of permission.
    - No module has a test (`hyperliquid-feed`, `hyperliquid-tape`, `forecast-feed`), even though `fetchImpl` and `now` are already injectable.
22. **"Aggressor" wording.** `hyperliquid.html:44,65` and `hyperliquid.js:96` present `side` as the aggressor's direction, but the upstream field may be the tracked wallet's side. Verify it, or reword to "side as reported by source".

## P2 / P3 (summary)

- **UI:**
  - Hyperliquid isn't linked from the stocks, portfolio or account pages, and menus differ between pages.
  - File/Edit/View menu items are dead `<span>`s.
  - Raw JSON endpoints are linked as desktop icons.
  - `?v=` cache-busting values differ between pages.
  - Google Fonts `@import` blocks rendering and conflicts with `no-referrer`; self-host the fonts.
  - `index.html:199` still has the "local educational reconstruction" credit.
- **Accessibility:** `role=status` / `aria-live` regions are rewritten every 1–3 s (`hyperliquid.js:288`, `stock-tape.js:64`), which causes screen-reader spam. `.hyper-tape-time` contrast is about 3.9:1.
- **Client:** Hyperliquid fetches have no timeout, so a hung request stops polling. The tape rebuilds 400 rows every 5 s. Times are shown in local time with no zone label.
- **Account:**
  - The Privy CSP (`unsafe-inline` styles, extra hosts) applies to every page (`server.mjs:1144`), not just `/account`.
  - The 5.3 MB bundle blocks `/me`.
  - Sessions can't be revoked.
  - The email hash is unsalted SHA-256; use an HMAC.
  - The client-supplied `method` field is trusted.
- **Capacity:**
  - There is no WebSocket connection cap or Origin check.
  - `equityCache`, `nativePools` and `observedPoolIdentities` are unbounded, and stock-flow issuance is bounded by time only.
- **Stocks math:**
  - Catalog age gate: 300 s against a 240 s poll.
  - One bad catalog row rejects all 194.
  - A future-dated fill wipes intraday history (`stock-intraday.mjs:11`).
  - Zero trade volatility counts as measured (`position-sizing.mjs:38`).
  - Pulse can double-count rows across sources.
  - Issuance has no dedupe and no reorg removal.
- **Demo mode:** it prepends fabricated "now" fills with no trim (`app.js:1344`). Make sure production can't enter it.

## What is done well

- **Injection defences:**
  - The CSP is strict (`default-src 'none'`, `script-src 'self'`, `frame-ancestors 'none'`).
  - Almost everything renders through `textContent`; the two `innerHTML` sinks escape their input. No XSS was found.
- **Auth:**
  - SIWE: the server rebuilds the message, nonces are single-use with a 300 s expiry, and signature recovery is strict.
  - Privy tokens: algorithm, issuer, audience, subject and expiry are all checked.
  - The session cookie is `HttpOnly` and `SameSite=Strict`.
- **Ingestion:**
  - Reads are hash-pinned, and amounts are stored as exact uint256 text.
  - The capture writer runs off-thread with bounds, and a FIFO barrier orders reorgs.
  - Status reporting is honest: missing values are null, and `exhaustive` is always false.
- **Evidence discipline:** issuer authentication uses exact chain/address matches and fails closed after 24 h. Sizing shows a dash instead of inventing numbers. The AGENTS.md rules are mostly followed.
- **Bounded upstream load:** third-party calls are single-flight and cached (tape 1 per 3 s, books 1 per 20 s, forecast 1 per 30 min), with a timeout and size cap on every fetch.

## What to save at launch (persistence plan)

**Persist (durable, back up nightly):**

| Artifact | Why | Setting |
|---|---|---|
| `capture.sqlite` | Evidence source for tape, accounting and restart replay | **Start a fresh file** with `CAPTURE_RETENTION_BLOCKS=100000` (~2.8 h at 10 blocks/s, ~4 GB at the measured rate). Go to 864,000 (24 h) only after dropping unrelated Transfer logs, per-tx senders and per-block duplicated metadata, or after moving it to a larger volume. |
| `participants.sqlite` | User accounts | HMAC the email hash with the server secret first; nightly `.backup`. |
| Session secret | Session validity | Use `PLATFORM_SESSION_SECRET` from the environment, not a file under the web root. **Rotate it** (see P0-1). |
| `official-stocks.json`, `issuers.json` | Issuer gate; small, atomic writes already | Keep as is. |
| `harness.sqlite` | Paper-trading history (60-day pruning exists) | Keep. |

**Keep in memory only, with caps:** everything already capped (tape 500, accounting 50k, analytics replay 5k, metadata 20k, pulse 5k/24h, flow 50k/24h, HL tape 400). Add caps:
- a 10k LRU on `equityCache`, `nativePools` and `observedPoolIdentities`;
- about 500 WebSocket connections.

After measuring heap under real load, consider cutting accounting and flow to 20k. Pulse, flow and quote-momentum are memory-only and start empty after each restart (60 m windows need an hour of uptime). If that matters for launch, persist a small snapshot table for those three.

**Drop:**
- `state.json` writes while capture is enabled (it's only read when SQLite is empty);
- raw logs from transactions with no supported swap or official-stock transfer;
- metadata duplicated per block.

**Existing files (owner decision; nothing was deleted):**
- `runtime/capture.sqlite` (8.7 GB): stop the server, rename it to an archive, start fresh with retention, then `VACUUM INTO` a copy on external storage or compress it.
- `runtime/verified-history.sqlite` (3.3 GB): blocks 57,384,783–57,462,512 from Sep 8. Not read by the default config, and probably the only copy of that window. Run `quick_check` on a copy, move or compress it off the boot disk, then delete it locally.

**Version control.** The whole app is **untracked**: the root `.gitignore:289` ignores `/website-clones/`. There is no history and no backup of the source. Give it its own git repo before launch.

## Suggested order

1. Allowlist the static server, add safe decode and a top-level catch, and rotate the secret (P0-1, P0-2). Small and mechanical.
2. Set a finite retention default and start a fresh capture DB (P0-3, P1-11/12).
3. Get a counsel decision on Portfolio Lab and sizing, and add the disclaimer footer (P0-4).
4. Stream robustness: fork-point reorg, writer respawn, WS watchdog, frame splitting (P1-3…8).
5. Stock pricing correctness: multiplier, verified-only flow (P1-13…15).
6. Hyperliquid cursor recovery and tests (P1-18…21).
7. Install Chromium and run the 12 browser tests; put the app in git.

---

## Fix status (same day, 2026-09-29)

All findings above were fixed except two:
- **P0-4 (Portfolio Lab / advice framing):** the owner decided to keep it as is.
- **P1-17 (licence terms for Robinhood `/rhj/prices`):** a legal question, not code.

The owner approved downloading the Google Font files and Playwright Chromium.

**Runtime data (renamed, nothing deleted):**
- `runtime/capture.sqlite` → `runtime/capture.archive-2026-09-29.sqlite` (+ `-wal`, `-shm`).
- `runtime/session-secret` → `runtime/session-secret.retired-2026-09-29`. A new secret was generated on the next start, so everyone is signed out.
- `verified-history.sqlite` was left untouched.

| Area | Where |
|---|---|
| Static allowlist, safe decode, top-level catch, async gzip, response cache, `/api` rate limit, right-most proxy hop, origin guard, account-only Privy CSP, HSTS/Permissions-Policy, WebSocket cap + Origin check | `http-surface.mjs`, `server.mjs` |
| Revocable sessions, keyed email hash, challenge eviction, `method` pinned to `injected` | `participants.mjs`, `server.mjs` |
| Retention default 100,000 + sliced prune + incremental vacuum; writer respawn with per-block gap reporting; orphan and stats in the worker; re-streamed verified block keeps verified rows | `capture-store.mjs`, `capture-writer.mjs` |
| Fork-point reorg search; one rollback per removed block hash; height-scoped pool/metadata invalidation; upstream silence watchdog; restart and sampler gaps recorded; 403/5xx/timeout backoff + circuit breaker; `state.json` only without capture (atomic, 60 s); chunked boot restore run once; frames of 200 fills; coalesced reference broadcasts; throttled derived rebuild; cached `eth_chainId`; capped `equityCache`/`nativePools`; exit(1) on failed rollback | `server.mjs`, `fork-point.mjs`, `pool-registry.mjs` |
| Stocks: verified-only Bought/Sold, per-token oracle via multiplier, issuance priced at ingest, catalog `changed` + skip bad rows + backoff, and the P2/P3 items | stock modules (agent), `server.mjs` wiring |
| Hyperliquid: cursor recovery, stale-cursor jump, bounded catch-up, upsert by tid, capped body reads, quiet vs stale, honest wording, a11y, tests | `hyperliquid-*.mjs`, `forecast-feed.mjs`, `hyperliquid.*` (agent) |
| UI: self-hosted fonts (including DM Sans), navigation, inert menus, JSON labels, footer, demo cap, account session check no longer waits for Privy, pollers | HTML/CSS/JS (agent), `fonts/` |

**Verification:**
- **Suite:** `npm test` has 88 files; each was run on its own and all 88 exit 0.
- **Storage performance tests:** pass.
- **Red first:** new regression tests were shown failing on the pre-fix copies before passing (HTTP edge, participants, prune slice, re-stream, watchdog, Hyperliquid tape, stocks).
- **Live check on :8127:**
  - Private paths return 404, a malformed URL gets 404, and the server stays up.
  - No console or CSP errors on `/` or `/hyperliquid`, and fonts load from `/fonts/`.
  - `/api/status` answers in 2–55 ms.
  - RSS is 120–250 MB over 3 minutes.
  - The writer reports 0 failed blocks.
- **Not a bug:** `hyperliquidated.dev` returned HTTP 503 during the live check, and the page reported it as unavailable, which is correct.

**Not done / open:**
- The app is still not in git (owner: "not yet"). The pre-fix copy lives in a session scratch directory that won't survive.
- `agent-red-squigglies.sh` doesn't apply, because the directory is gitignored.
- The `STOCK-*.md` docs haven't been updated for the new flow fields.
- The live check never exercised a real reorg or a real writer failure; those are covered by tests only.
