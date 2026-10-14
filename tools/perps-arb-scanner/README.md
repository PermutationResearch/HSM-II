# Arb Radar (`perps-arb-scanner`)

A self-hosted market-intelligence and paper-ledger product. It prices arbitrage, carry and market-making strategies from live data with exact venue math, records inputs for deterministic replay, streams analytics to QuestDB, and serves one **unified strategy board** to people (dashboard), systems (versioned REST + SSE) and agents (MCP). Paper records can accept simulated fill and funding events; the service never signs, submits or holds trading keys.

| Lane (`--lanes`) | What it does | Route types |
|---|---|---|
| `solana` | Backpack spot book ↔ Meteora DLMM (size search) | `prefunded_two_leg` |
| `solana-atomic` | Same pair across Meteora DLMM, Pump AMM, Raydium CPMM, Raydium CLMM, Orca Whirlpool; best buy/sell pool and size; submit policy | `atomic` |
| `stocks` | Robinhood Chain stock tokens (Uniswap v4/v3 USDG pools) ↔ each other, Hyperliquid HIP-3 and Backpack equity perps | `atomic`, `basis_hedge` |
| `lst-carry` | JitoSOL, JupSOL, bSOL, dSOL, hSOL, bbSOL, vSOL, mSOL, INF: delta-neutral carry, premium (atomic deposit→sell) and discount (buy→unstake) | carry, `atomic` |
| `hl-mm` | Hyperliquid paper market maker (BTC, `xyz:AAPL`): simulated fills, markouts, toxicity gate | market making |

Every venue's quote math is verified exact against Jupiter's router on live pools (`verify-quotes --venue …`): Pump AMM, Raydium CPMM, Raydium CLMM (incl. dynamic fee and limit orders), Orca Whirlpool, Meteora DLMM.

**Settlement labels are the product's core risk statement:**

- `atomic`: both legs can go in one Robinhood Chain transaction. A same-transaction profit guard can enforce the edge. This is the only riskless-if-executed class.
- `prefunded_two_leg`: the same asset on two venues, for example Backpack and Solana. It needs inventory on both venues, and either leg can fail on its own.
- `basis_hedge`: different instruments, for example a Robinhood stock token against a perp. Only Robinhood's Authorised Participant can mint or redeem the token, so nothing forces convergence on your timeline. Funding, weekend closures, and multiplier changes all move the basis. This is a hedge trade, not arbitrage.

## Run

Requires Rust 1.90+. Run these from the repository root; the binary builds into the repo's shared `target/`.

Before the first offline build, populate Cargo's cache with the locked dependencies:

```sh
bash scripts/cargo-reliable.sh fetch --manifest-path tools/perps-arb-scanner/Cargo.toml --locked
bash scripts/cargo-reliable.sh test --manifest-path tools/perps-arb-scanner/Cargo.toml --locked --offline
```

Meteora's `commons` crate is pinned to SDK commit
`576919e3e4368e542c402f000b4264724f7f23ec`. An offline checkout error means
Cargo lacks that source locally; run the online fetch command rather than changing
the revision or regenerating the lockfile. The repository wrapper handles the
sandbox compiler wrapper and enforces a free-disk-space floor. If the internal
disk is tight, set `HSM_CARGO_TARGET_DIR` to a build directory on a volume with
sufficient space before running the test command.

Without `--lanes`, the CLI starts the same read-only lanes as the deploy bundle: LST carry, Robinhood Chain stocks, Solana atomic routes, and Backpack↔Meteora. Hyperliquid market making stays opt-in because its strategy snapshots come from a simulated paper model.

```sh
# Full read-only dashboard and strategy slate
cargo run --manifest-path tools/perps-arb-scanner/Cargo.toml -- \
  --listen 127.0.0.1:8787

# Robinhood Chain stocks + dashboard, recording every signal
cargo run --manifest-path tools/perps-arb-scanner/Cargo.toml -- \
  --lanes stocks --listen 127.0.0.1:8787 --record-dir data/arb-radar --quiet

# Both lanes
cargo run --manifest-path tools/perps-arb-scanner/Cargo.toml -- \
  --lanes solana,stocks --listen 127.0.0.1:8787 --record-dir data/arb-radar

# Summarize what was recorded (per route: signals, episodes, longest episode, max/median bps)
cargo run --manifest-path tools/perps-arb-scanner/Cargo.toml -- report data/arb-radar
```

Set `size_search` on a Solana market to also evaluate the edge-maximizing size in a range for each pool and direction. The search scans a log-spaced grid, then refines with golden-section search, because edge curves over bins and book levels can have several local peaks. Those signals are tagged `size_source: "searched"`. With no config file, built-in defaults apply. The Solana lane scans SOL/USDC. The stocks lane scans AAPL, NVDA, TSLA, and SPY at 1 and 10 tokens every 15 s against the public Robinhood Chain RPC. Copy `config.example.toml` to `tools/perps-arb-scanner/config.toml`, or pass `--config`, to change markets, sizes, fees, and costs. Environment overrides: `SOLANA_RPC_URL`, `ROBINHOOD_RPC_URL`.

The `solana` Backpack↔Meteora lane is read-only. Docker enables it by default and persists its signal observations under `/app/data/signals`; these are quote snapshots, not simulated fills. Set the verified account-specific `[backpack].taker_fee_bps` and all applicable `[costs]` values to get a net estimate. Until then, net profit remains unknown and the scanner shows only gross edge and break-even fee data. It never submits either leg.

`--listen` without `--api-keys` binds loopback only (local development, no auth). Any non-loopback bind requires an API keys file; see [Product API](#product-api-institutions-and-agents).

## Solana atomic lane, WAL, replay, QuestDB

`--lanes solana-atomic` prices one pair (default SOL/USDC) across Meteora DLMM, Pump AMM, Raydium CPMM, Raydium CLMM and Orca Whirlpool pools, using exact per-venue quote math. Each venue is verified against Jupiter's router with `verify-quotes --venue <venue>`. The lane finds the best buy pool, sell pool and trade size for every pool pair. Each route is labelled `atomic` and carries a candidate gate:

- **skip** if the state is stale, or the edge is at or below transaction fee + tip + safety margin;
- **eligible for simulation** otherwise, with the on-chain `min_profit` set to fee + tip, never zero. No transaction is signed or submitted.

The `net_edge_quote` value uses the configured transaction fee and the conservative default Helius Sender dual-route tip floor (1,000,000 lamports), or the policy's larger edge-based tip. The Helius SWQoS-only 5,000-lamport floor is not assumed because the generated Sender request does not opt into SWQoS-only routing. Known negative net values remain visible on skipped routes; `null` means a required cost could not be valued. Pool quotes already include each swap's fee and price impact.

The lane never signs or sends transactions. With `[solana_atomic.exec_dry_run]` it builds and simulates them; see [Dry-run execution](#dry-run-execution-profit-guard).

```sh
# live: record inputs, stream analytics, serve the dashboard
perps-arb-scanner --lanes solana-atomic --listen 127.0.0.1:8787 \
  --wal-dir data/wal --questdb-url http://127.0.0.1:9000 --quiet

# backtest = replay the recording through the same loaders and route finder
perps-arb-scanner replay --wal-dir data/wal --verify
```

- **Sequencer and WAL:** a single writer thread assigns `global_seq` to every event. Each event also keeps its receive time and its source sequence (Solana slot). Events are appended to `wal-<first_seq>.log` files: length-prefixed, CRC-checked, rotated by `--wal-max-file-mb`. Producers never block; if the writer saturates, events are dropped and a `Gap` event records how many. A torn final record from a crash is tolerated.
- **What is recorded:** every `getMultipleAccounts` response the loaders make. Account bytes are stored only when they changed since the last record, so busy pools stay affordable. Measured on SOL/USDC with 5 pools: about 400 KB per minute. Also recorded: the lane configuration with its resolved pools, and tick start and end markers. Each tick-end carries a digest of every pool's probe quotes, plus load and route-search timings.
- **Replay:** serves recorded responses back to the same loader code and re-runs each tick. `--verify` fails unless every tick's digest matches the live run. A mutation check (one flipped account byte) made 38 of 38 ticks diverge. Replay must start from the beginning of a run's log, because unchanged accounts reference earlier records.
- **QuestDB:** tables are created automatically over ILP/HTTP. The sink is best-effort and never slows the lane.
  - `signals`: every radar signal.
  - `atomic_ticks`: load time, route-search time and routes found, per tick.
  - `rpc_batches`: slot, keys, changed accounts and bytes, per chain read.
  - `wal_gaps`: events dropped by the sequencer.

```sql
-- where does tick latency go?
SELECT pair, avg(load_us)/1000 load_ms, avg(route_us)/1000 route_ms, max(routes) FROM atomic_ticks SAMPLE BY 1m;
-- which pool pairs produce edges, and how often would they clear costs?
SELECT buy_venue, sell_venue, count(), max(gross_edge_bps), sum(CASE WHEN net_edge IS NOT NULL THEN 1 ELSE 0 END) known_costs
FROM signals WHERE lane = 'solana_atomic' GROUP BY buy_venue, sell_venue;
```

The public RPC is rate-limited, and loading 5 pools takes about 400 ms, so the default poll is 5 s. Streaming state over Yellowstone gRPC is the planned replacement for polling.

## Dry-run execution (profit guard)

For every **submit** decision the lane builds the exact transaction it would send, simulates it on mainnet, and records the result. Nothing is signed and nothing is sent.

A route is one v0 transaction:

1. compute budget (unit limit and price; Helius Sender requires the price);
2. buy swap: spend `quote_in`, and require at least the quoted base out;
3. sell swap: sell that base, and require at least `quote_in + min_profit` out;
4. [Lighthouse](https://github.com/Jac0xb/lighthouse) `AssertTokenAccount`: revert unless the quote account holds at least its pre-trade balance plus `min_profit`;
5. a tip to a Jito tip account (or, for the Sender variant, to a Helius Sender tip account).

Lighthouse (`L2TExMFKdjpN9kozasaurPirfHy9P8sbXoAN1qA3S95`) is MIT-licensed, was audited by OtterSec (2024-05), and has no upgrade authority. Its assertion costs about 700 CU. The swap minimums already enforce the profit; the assertion is a second, venue-independent check on the account balance. A route that misses its profit reverts before the tip is paid, so a failed Jito bundle costs nothing.

- **Swap instructions** are built by each venue adapter from the same snapshot that priced the route: vaults, tick arrays (Raydium CLMM, Orca) and bin arrays (Meteora DLMM). The CLMM and DLMM builders pass only the arrays the swap actually crosses, plus one spare.
- **Simulation** uses `simulateTransaction` with `sigVerify: false` and `replaceRecentBlockhash: true`, run as `simulate_as`: a funded public wallet whose balances the simulation borrows. Only its public key is used. The simulated sell payout is read from the transaction's inner token transfers and recorded next to the quoted payout.
- **Payloads:** the Jito `sendBundle` and Helius Sender `sendTransaction` request bodies are built and written to the WAL (`Observation` kind `exec_dry_run`). They are never posted.
- **Records:** QuestDB table `exec_dry_runs` (pair, venues, outcome, quote in, expected vs simulated quote out, `min_profit`, tip, transaction bytes, compute units, error), plus the `exec dry-run` health entry in `/v1/status`.
- **Size:** a two-pool route does not fit Solana's 1,232-byte packet limit with every account listed in full. Token accounts are therefore created once, before trading, never inside a route. The dry run also resolves pool accounts through the public address lookup tables Jupiter's router uses for the same pools. Live trading needs a lookup table of our own, and creating one is a signed transaction.

```toml
[solana_atomic.exec_dry_run]
simulate_as = "<funded public wallet that holds the pair's quote and base tokens>"
compute_unit_limit = 300000
priority_micro_lamports = 1000
max_per_minute = 30   # simulations; routes beyond this budget are dropped
```

Per-venue builders are checked on mainnet with `verify-quotes --simulate-as <wallet>`. For each `--quote-in` it simulates the buy, then the sell of the returned base, and compares each payout with our quote. The sell needs a wallet that already holds the base.

## Product API (institutions and agents)

**Keys.** Create one per client; the token is printed once and only its SHA-256 hash goes in the keys file:

```sh
perps-arb-scanner api-key --id desk-a --scopes read,stream,mcp --requests-per-minute 600 > desk-a.token
# stdout: the token (hand it to the client, then delete the file)
# stderr: the [[keys]] entry (hash only) to append to keys.toml
perps-arb-scanner --lanes solana-atomic,lst-carry,hl-mm --listen 0.0.0.0:8787 --api-keys keys.toml \
  --wal-dir data/wal --questdb-url http://127.0.0.1:9000
```

Scopes: `read` (REST), `stream` (SSE), `mcp` (agent endpoint). Each key has a token-bucket limit (`429` + `Retry-After`). Tokens are compared in constant time. Put TLS in front (reverse proxy) for anything beyond a private network.

**REST + SSE** (`Authorization: Bearer <token>`; OpenAPI 3.1 at `GET /v1/openapi.json`, public):

| Route | Returns |
|---|---|
| `GET /v1/strategies?kind=carry\|arbitrage\|market_making` | Live snapshot of every strategy: APY %, edge bps, capacity USD, status, inputs, risks |
| `GET /v1/strategies/{id}` | One snapshot (`carry:JitoSOL`, `atomic:SOL_USDC`, `hl_mm:BTC`, …) |
| `GET /v1/venues?asset=&size_sol=\|size_usd=` | LST venue finder: every way in and out at a size, with all-in cost and carry capacity (see [Venue finder](#venue-finder-carry-capacity-and-pool-health)) |
| `GET /v1/signals?limit=&lane=` | Recent route signals, newest first |
| `GET /v1/status` | Venue and feed health |
| `GET /v1/report` | Per-route summary of this session |
| `POST /v1/access/challenge`, `POST /v1/access/key` | Stake-for-access sign-in: public; see [Stake-for-access](#stake-for-access-api-and-mcp-keys-from-staked-tokens) |
| `GET /v1/dry-runs?chain=solana\|robinhood_chain&limit=` | Recent dry-run executions, newest first (last 200 in memory): the exact transaction each approved route would send, simulated, never signed or sent. See [Dry-run execution](#dry-run-execution-profit-guard) and [Robinhood Chain dry-run execution](#robinhood-chain-dry-run-execution). |
| `GET /v1/stream` | SSE: `signal` per new signal, `strategies` board every 5 s, `lagged` on backpressure |

**MCP for agents** — `POST /mcp` (Streamable HTTP, stateless). Speaks protocol `2026-07-28` (`server/discover`, `MCP-Protocol-Version` header) and the `2025-11-25` / `2025-06-18` / `2025-03-26` `initialize` handshake. Tools: `list_strategies`, `get_strategy`, `recent_signals`, `radar_status`, `find_venues` (the LST venue finder), `list_lsts`, `find_stake_routes`, `recent_dry_runs`, `paper_trades`, `record_paper_fill` and `record_paper_funding` (local paper ledger only, `paper` scope), `route_report`.

**One endpoint for the whole Market Desk.** With a `[gateway]` section (`trenches_url`), `/mcp` also lists and forwards the read-only tools of the Robinhood Chain and Hyperliquid data service in `web/market-desk`, and `GET /v1/chain/{path}` proxies its `GET /api/{path}`. Both sit behind the same keys and stake tiers; local tools win a name clash, and an upstream outage degrades to tool errors and 502s. The data service stays on loopback. The owner's council journal is never exposed here. Product map: `web/market-desk/PRODUCT.md`. Example client config:

```json
{ "mcpServers": { "arb-radar": { "type": "http", "url": "https://radar.example.com/mcp",
  "headers": { "Authorization": "Bearer arb_…" } } } }
```

## Stake-for-access (API and MCP keys from staked tokens)

Holders of the access token stake it in [`AccessStaking`](contracts/README.md#accessstaking) and sign in with their wallet to get an API key. The key's scopes and rate limit come from the highest tier their **active stake** meets, and the tier keeps following the stake. Data revenue paid into the same contract streams to stakers.

1. `POST /v1/access/challenge` `{"address": "0x…"}` returns the message to sign (EIP-191 `personal_sign`), plus the tiers.
2. `POST /v1/access/key` `{"address": "0x…", "signature": "0x…"}`: the server verifies the signature, reads `stakeOf(address)` with `eth_call`, and returns a key (shown once) for the matching tier.
3. Use the key like any other: `Authorization: Bearer arbw_…` on `/v1/*` and `/mcp`.

- **Access follows the stake.** Each request re-checks the stake through a `recheck_secs` cache. Staking more upgrades the same key; `requestUnstake` (which removes stake at once on-chain) narrows or ends access within that window. A brief RPC outage keeps the last known stake for up to three windows, then requests are refused with 503.
- **Key handling:** one key per wallet; a new sign-in revokes the old key. Only SHA-256 hashes are stored (`keys_path`), and they survive restarts. Static keys from `--api-keys` keep working alongside.
- **Paying revenue:** `perps-arb-scanner revenue-calldata --staking <contract> --revenue-token <USDG> --amount 1250.50` prints the approval and `notifyRevenue` transactions for the treasury multisig. The server never signs or sends anything.
- **Public binds:** a non-loopback `--listen` is allowed when either `--api-keys` or `[access]` is configured.

```toml
[access]
rpc_url = "https://rpc.example"          # chain where AccessStaking is deployed
chain_id = 4663
staking_contract = "0x…"
token_decimals = 18
recheck_secs = 300
keys_path = "data/wallet-keys.json"

[[access.tiers]]
name = "basic"
min_stake = "<tokens>"                   # founder decision
scopes = ["read"]
requests_per_minute = 60

[[access.tiers]]
name = "pro"
min_stake = "<tokens>"
scopes = ["read", "stream", "mcp"]
requests_per_minute = 600
```

Verified end to end on a local Anvil chain: sign-in with 2,000 staked gave the basic tier (read 200, MCP 403). Staking to 12,000 upgraded the same key (MCP 200). Unstaking ended access (403 within the recheck window). A 1,250.50 revenue payment sent from the CLI's calldata streamed to the staker and was claimed in full, less 0.000001 rounding.

## LST routes: hedge venue and atomic dry runs

**Hedge venue.** Each carry snapshot lists `hedge_venues`: every venue with a SOL funding rate (Hyperliquid, Backpack), with the short's funding and the net carry it would give, best first. The headline APY and `perp_venue` use the best one. Live 2026-09-30: Hyperliquid paid the short 9.65% against Backpack's 7.23%, so JitoSOL nets 6.03% hedged on Hyperliquid versus 4.82% on Backpack.

**Atomic routes** (`src/lst_exec.rs`), for SPL stake pools (canonical `SPoo1…` and Sanctum's `SP12…`/`SPMB…`, which run the same bytecode):

- **Premium:** `DepositSol` mints LST from native SOL at the pool rate, then the DEX sells exactly the minted LST for wSOL, with a minimum of SOL in plus `min_profit`. The referral share of the deposit fee is paid to our own LST account.
- **Instant discount:** the DEX buys LST with wSOL, `WithdrawSol` redeems it from the pool's reserve straight into the wSOL account, and `SyncNative` updates the balance. The reserve, less its rent-exempt minimum, caps the size. (`lst_discount:*` remains the delayed-unstake path.)
- **Guard:** the Lighthouse guard sits after the legs and before the tip. It requires the wSOL account to end at least `start + (SOL deposited from native, for the premium route) + min_profit`.
- **Pool freshness:** a pool not yet updated this epoch is skipped, because the program refuses SOL deposits and withdrawals until it is.

The lane snapshots `lst_premium:*` and `lst_discount_instant:*`. With `[lst_carry.exec_dry_run]`, any edge whose estimated profit clears `min_profit_lamports + tip_lamports` is rebuilt from fresh state, re-checked exactly, and simulated by the same dry-run executor as the atomic lane (`exec_dry_runs`, `/v1/dry-runs`). Nothing is signed or sent.

At startup, the LST lane adds supported Sanctum SPL pools to its configured carry scan, deduplicating by mint and pool while preserving configured non-SPL LSTs. It refreshes Sanctum's public list and on-chain pool/validator profiles every five minutes. `GET /v1/lsts` exposes pool exchange rates, deposit fees, TVL, and validator concentration; `GET /v1/stake-routes?vote=<vote-account>&account_sol=10` estimates stake-account deposits only for active validators accepted by a public pool. MCP exposes the same data through `list_lsts` and `find_stake_routes`. A failed profile refresh keeps the last good snapshot.

`POST /v1/lst-routes/build` takes an LST, `premium` or `discount` direction, DEX pool, exact input lamports, a positive minimum profit in lamports, and the user's Solana public key. It re-reads current state, simulates the guarded route, and returns a v0 transaction in base64 with a fresh blockhash and expiry height. Only the supplied wallet can sign; the service never receives a private key or submits the transaction. The wallet pays its network fee and rent for any missing associated token accounts. The EVM wallet sign-in in the dashboard only authorizes API access; it does not authenticate the Solana signer.

```toml
[lst_carry]
min_profit_lamports = 20000   # required with exec_dry_run; never zero
tip_lamports = 1000

[lst_carry.exec_dry_run]
simulate_as = "<public wallet holding SOL, wSOL and the LST's token accounts>"
```

**Verification** (`verify-lst-route --lst JitoSOL --sol 1 --simulate-as <wallet>`): keyless mainnet simulations of both routes on every DEX pool. Each route is measured without the guard, from the wallet's post-simulation balances, against our quote, then run again with the guard at 1 lamport of profit. The verification transactions create the token accounts and wrap SOL themselves, so any SOL-rich wallet works.

Result 2026-09-30, 1 SOL: **10/10 routes paid exactly our quote** (JitoSOL: 3 pools × 2 directions on `SPoo1`; JupSOL: 2 × 2 on `SPMB`). Every route was unprofitable (premium −5 to −8 bps, instant discount −4.5 to −7.3 bps). With the guard, premium routes revert at the DEX's own minimum and discount routes at the Lighthouse guard. JupSOL's reserve held about 3 SOL, so its instant discount is tiny.

## LST loops (`loop:*`, kind `leverage`)

A loop deposits an LST as collateral, borrows SOL against it, turns the SOL into more LST, and repeats. At loan-to-value `ltv` it holds `1/(1-ltv)` units of LST and `ltv/(1-ltv)` units of SOL debt per unit of equity. Everything is in SOL, so SOL's own price does not matter (`src/lst_loop.rs`, `src/lending.rs`).

- **Markets:** Kamino Lend (main, Jito, Marinade and Solblaze markets) and Jupiter Lend vaults, read from their keyless APIs every `lending_poll_ms` (default 5 min, matching their caches). Kamino rows use the correlated-asset elevation group's LTVs (87%/92% on the main market) rather than the base terms (63%/65%). JupLend's `borrowRate` is an APR in 0.01% units; it is converted to APY assuming continuous compounding, so the cost is never understated.
- **Yield:** `leverage × (staking + collateral supply) − (leverage − 1) × SOL borrow`, minus entry and exit costs on the whole levered notional, amortised over `holding_days`. Staking comes from the lane's own stake-pool measurement. Costs come from the venue book at `loop_reference_sol`; without a book the net APY stays unknown rather than assuming zero.
- **Thresholds:** a loop beats holding the LST only while SOL borrows below the LST's own yield. `positive_below_borrow_apy` is the higher rate at which the loop still yields anything at all.
- **Leverage:** loops are modelled at `loop_ltv_fraction` (default 0.9) of the market's max LTV.
- **Risks shown:**
  - **Liquidation buffer:** the LST/SOL oracle fall that liquidates, `1 − ltv / liquidation_ltv`. Kamino and JupLend price these LSTs at the stake-pool rate, so a DEX depeg alone does not liquidate; an impaired pool does.
  - **LTV drift** when borrowing costs more than the LST earns.
  - **Rate kink:** both venues' rates steepen sharply above ~90% SOL utilization, so capacity is the SOL borrowable before that kink where the venue exposes totals (Kamino), else the vault's borrowable amount (JupLend).

Live 2026-10-01 (30-day holding assumption): no loop beat holding its LST.

| Loop | Net APY | Why |
|---|---|---|
| JupSOL on JupLend | 2.1% | SOL at 5.39% is just below JupSOL's 5.42%, so the loop earns 5.64% before costs, but entry and exit on 6.5× the position over 30 days cost 3.6% a year |
| JitoSOL on JupLend | ≈0.4% | SOL 5.39% costs more than JitoSOL's 4.84% |
| Kamino main market | −6% to −18% | SOL borrow 7.8%, and the SOL reserve is already past its rate kink |

## Venue finder, carry capacity and pool health

These come from the Robinhood Chain launch study, which found two things. Edges that held at $100 disappeared at $1,000 from price impact alone. And most rugs showed up first as a liquidity pull in `ModifyLiquidity` logs, before the price moved. The note is `docs/research/2026-09-30-robinhood-chain-launch-risk-and-sniping.md` at the repository root, with the scripts in `research/rug-risk-backtest/`.

**Venue finder (`GET /v1/venues`, read scope).** This answers a staking desk's client question: "where do I get X SOL of JitoSOL exposure cheapest, and where do I get out?" The `lst-carry` lane builds a venue book for each LST at every `lst_carry.venue_sizes_sol` size (default 1, 10, 100, 1,000 and 10,000 SOL), from the same pool snapshots it already loads. No extra RPC calls are made per size.
- **Enter:** a stake-pool SOL deposit, where that path is verified, or a DEX buy on each pool.
- **Exit:** a DEX sell on each pool, or unstake through the stake pool, which waits up to one epoch.
- **`cost_bps`:** the shortfall against fair value at the pool's exchange rate. Negative means better than fair.
- **Round trips:** `best_instant_round_trip_bps` excludes routes that wait. `best_round_trip_bps` includes them.
- **Queries:**
  - `?asset=JitoSOL&size_sol=250` returns the book for the smallest tested size at or above the request.
  - `?size_usd=` converts through the snapshot's SOL/USD price. It returns 503 if that price is missing.
  - With no `asset`, it lists every LST with its tested sizes and capacity.

**Carry capacity.** `carry:*` snapshots now fill `capacity_usd`. It is the largest tested size whose *measured* best instant round trip stays within the `round_trip_cost_bps` that the APY already subtracts; that's the size up to which the stated APY holds. Sizes are scanned upward and the scan stops at the first failure. If even the smallest size fails, the snapshot adds a risk line. The venue books sit under the snapshot's `inputs.venue_books`.

**Pool health (stocks lane).** The node WebSocket already delivers `Swap` and `ModifyLiquidity` logs for tracked v4 pools. `PoolTouched` now carries `liquidity_after` (from `Swap`) and `liquidity_delta` (from `ModifyLiquidity`). `pool_health` tracks, per pool, the share of window-start liquidity withdrawn in the last hour (36,000 blocks).
- **`watch`:** 25% or more withdrawn.
- **`pulled`:** 50% or more withdrawn.
- **`unknown`:** no swap has been seen yet, or the tracker was reset after a reorg.

Every stock signal carries `detail.pool_health`, keyed by leg venue, plus `detail.risks`. A signal whose leg pool is `pulled` gets the status `caution_pool_liquidity_withdrawn`.

Limits:
- Deltas are applied to in-range liquidity, which is exact only for positions that span the current tick.
- v3 pools are not decoded.
- The thresholds come from the launch study and are not calibrated for stock-token pools.

## Data ingestion and streaming

| Source | Today | With your infrastructure |
|---|---|---|
| Solana pool state | HTTP `getMultipleAccounts` polling (public RPC, ~400 ms per tick, 429-prone) | Yellowstone gRPC account stream from Triton/Helius: set `SOLANA_GRPC_URL` + `SOLANA_GRPC_TOKEN`; scans become event-driven on account updates |
| Robinhood Chain | Sequencer feed (`wss://feed.mainnet.chain.robinhood.com`) for the earliest block signal + WS log subscriptions for touched pools; Multicall re-quotes only dirty pools | Point `stocks.ingest.node_ws_url` at your own Nitro node: logs arrive right after the node executes each feed block |
| Hyperliquid / Backpack | WebSocket books and trades (MM), REST books (stocks) | unchanged |

Every read that feeds a decision goes through the sequencer (global sequence number, receive time, source slot/block) into the WAL; `replay --verify` re-runs recorded ticks through the same loaders and route finder and checks each tick's quote digest. QuestDB tables: `signals`, `strategy_yields`, `atomic_ticks`, `rpc_batches`, `wal_gaps`, `mm_fills`, `mm_markouts`, `mm_state` (plus the ingestion tables listed in the lane sections).

## Dashboard API (same data, for the built-in page)

| Route | Returns |
|---|---|
| `GET /` | Dashboard: venue health, live signals, per-route summary |
| `GET /api/status` | Mode, signal count, recording path, per-venue health, disclaimer |
| `GET /api/signals?limit=&lane=` | Recent signals, newest first (in-memory, last 10,000) |
| `GET /api/report` | Route summary over the in-memory history |
| `GET /v1/paper/trades?limit=` | Candidate ledger with independent buy/sell fills, unmatched exposure, fee confidence and funding status |
| `POST /v1/paper/fills` | Append a reported simulated partial fill to one leg; requires the `paper` scope |
| `POST /v1/paper/funding` | Append a signed reported funding cashflow to a perpetual leg; requires the `paper` scope |
| `GET /api/stream` | Server-sent events: `signal` per new signal, `lagged` if a client fell behind |

Every signal carries `buy_venue`, `sell_venue`, `settlement`, `base_size`, `buy_cost_quote`, `sell_proceeds_quote`, `gross_edge_quote`, `gross_edge_bps`, `net_edge_quote`, `status`, and a lane-specific `detail` holding every input used. `net_edge_quote` is `null` whenever a fee or cost input is unknown; unknowns are never treated as zero.

### Paper ledger

Every non-atomic two-leg signal creates an **observed candidate**, not a fill. A simulator or operator reports each partial fill independently with `POST /v1/paper/fills` (or the MCP `record_paper_fill` tool). The ledger aggregates filled size and average price per leg, prevents either leg from exceeding its target, and exposes the signed unmatched base amount. Omitting `fee_quote` keeps entry cashflow unknown instead of assuming a free fill.

Each fill and funding request requires a stable `event_id` (1–256 bytes). Repeating the same event after a lost response or restart returns the current trade without applying it again; reuse with conflicting data is rejected. Candidates without fills are bounded separately, so observation churn cannot evict a filled position. A corrupt or unreadable history disables paper writes and appears as `recovery_error` on ledger reads; preserve the file for operator recovery.

Funding reports use signed cashflows (`positive = received`, `negative = paid`) through `POST /v1/paper/funding` or MCP `record_paper_funding`. Spot/spot routes such as Backpack↔Meteora show funding as not applicable; only legs identified as perpetual accept funding. The ledger does not calculate a close mark, so `entry_cashflow_quote` is not realized P&L and `mark_to_market_pnl_quote` remains unknown. Candidate snapshots and paper events persist in `paper-trades.jsonl` under `--record-dir`.

The REST write routes require an API key with `paper` scope, for example `perps-arb-scanner api-key --id paper-sim --scopes read,paper`. MCP paper tools require both `mcp` and `paper` scopes and only write local ledger records. Neither interface builds, signs, or submits orders.

## Robinhood Chain stock lane: how it prices

- **Token list:** Robinhood's official registry `GET https://api.robinhood.com/rhj/assets` supplies chain-4663 addresses and `currentMultiplier`. It refreshes every tick. Tokens with a pending multiplier change are excluded from perp comparisons.
- **Pools:** the lane discovers v4 pools from PoolManager `Initialize` logs and v3 pools from the Uniswap v3 factory at the 1, 5, 30, and 100 bps tiers. It verifies each v4 `poolId` against `keccak(PoolKey)`. It probes each pool with a 1-token quote each way, drops pools more than 15% away from Robinhood's reference price, and keeps the `max_pools_per_symbol` deepest. Discovery reruns every 6 h.
- **Quotes:** every pool, size, and side is quoted through Uniswap's own V4Quoter (`0x8dc1…8f94`) and QuoterV2 (`0x33e8…a9e7`). All quotes go in one `UniswapInterfaceMulticall` per tick, so pool fees and v4 hook behavior are simulated on-chain and all quotes share a block. Buys are exact-output and sells are exact-input.
- **Perps:** the lane walks Hyperliquid `l2Book` (`{"type":"l2Book","coin":"xyz:AAPL"}`) and Backpack `/api/v1/depth` for `size × currentMultiplier` shares. Hourly funding rates go into `detail`; they are not in the edge.
- **Reference:** Robinhood's `/rhj/prices` `tokenBid`/`tokenAsk` appear in `detail` for context only. They are not an executable venue for a non-Authorised-Participant.
- **Assumption:** USDG, USDC, and USD are treated 1:1. The WETH, ETH, and cross-stock pools (for example AAPL/SPY) are not scanned yet.

## Robinhood Chain dry-run execution

With `[stocks.exec_dry_run] enabled = true`, every atomic pool↔pool route (at least one v4 leg, no pool flagged as pulled) is simulated through [`PoolArbExecutor`](contracts/README.md), the contract that would execute it live. Nothing is deployed, signed or sent.

- **How:** at startup, the lane simulates the executor's deployment with `eth_call` to get its runtime code with `owner` and `PoolManager` filled in. Each route then runs `execute(route)` as an `eth_call` from `owner`, with that code placed at a fixed address by a state override. The call is pinned to the L2 block the route was quoted at. The executor needs no inventory, so no funded wallet is involved.
- **Profit guard:** `minProfit` is `min_profit_usdg`, or else `costs.rh_gas_usd`. It is never zero; the lane refuses to start the executor when neither is set. `deadline` is the quote block's timestamp plus `deadline_secs`.
- **What it measures:** a route above the minimum returns its profit. A positive profit below the minimum reverts with `InsufficientProfit(profit, minProfit)`, which still reports the exact on-chain profit. So every simulated route can be compared with the quoted gross edge. `Unprofitable` means zero or negative. For routes with a profit, `eth_estimateGas` reports the gas the route would use.
- **Records:** QuestDB table `rh_exec_dry_runs` (symbol, venues, outcome, quoted gross vs simulated profit in raw USDG, `min_profit`, gas, calldata size, error), a WAL `Observation` of kind `rh_exec_dry_run`, and the `rh exec dry-run` entry in `/v1/status`.
- **Budget:** simulations share the lane's paced RPC client. `max_per_minute` caps them; routes beyond it are dropped.

```toml
[stocks.costs]
rh_gas_usd = "0.05"          # your measured cost per landed route

[stocks.exec_dry_run]
enabled = true
# min_profit_usdg = "0.05"   # overrides rh_gas_usd as the on-chain minimum
deadline_secs = 30
max_per_minute = 20
```

The executor's creation code is embedded from `contracts/artifacts/PoolArbExecutor.creation.hex`. After changing the contract, run `forge build` in `contracts/` and re-export it; a unit test compares the two whenever `contracts/out/` exists.

## Safety and limits

- No signing or order placement. The Solana and Robinhood Chain dry-run executors build and simulate transactions but never sign or send them. An LLM is not in the feed or decision path.
- The public RPCs are rate-limited and test-grade. The stocks lane paces requests (`rpc_min_spacing_ms`), backs off on 429, and splits log ranges that time out. Use a private endpoint for anything beyond research.
- The Solana lane polls Meteora state over HTTP and does not subscribe to account notifications. DAMM V2 is disabled.
- Signals are estimates at observation time, not fills.
- **Eligibility:** Robinhood stock tokens are not offered to US persons and are restricted in Canada, the UK, and Switzerland. Hyperliquid/trade.xyz, xStocks, and Backpack equities have their own restrictions. Reading public prices is unaffected. Confirm eligibility with counsel before trading. See `docs/research/2026-09-30-robinhood-chain-stock-arb-routes.md`.

## Phoenix historical research (solos-data)

Optional historical activity is available at `GET /v1/history/phoenix`, the MCP
`phoenix_history` tool, and the dashboard overview. It does not add a live Phoenix
trading lane. [solos-data](https://github.com/GuiBibeau/solos-data) runs separately;
Radar needs only a summary file, no collector credentials or DuckDB dependency.

1. Set up solos-data's collector/decoder using its upstream instructions. Pin and
   verify the upstream revision you deploy. Its registered-file query reader owns
   correction deduplication and reader leases; do not glob its Parquet files.
2. Export from the solos-data checkout (so its default config resolves). Pass the
   decoder command as separate arguments after `--`:

   ```sh
   export SOLOS_DATA_DECODED_DIR=/absolute/path/data/phoenix_decoded/v1
   python3 /absolute/path/HSM-II/tools/perps-arb-scanner/scripts/export-phoenix-history.py \
     --output /absolute/path/phoenix-history.json -- solos-data decoder
   # Node implementation alternative: -- node src/decode/cli.ts
   ```

3. Start Radar with `ARB_RADAR_PHOENIX_HISTORY=/absolute/path/phoenix-history.json`.
   For Docker, mount the containing directory read-only into Radar (not just the
   file, since exports replace it atomically) and set the container path in its
   environment. Re-export periodically using your scheduler; failed exports leave
   the last good snapshot intact. No collector is started automatically.

The export covers all collected history: committed fill counts and funding
settlement counts by asset, transaction counts by decode status, and quarantined
payload counts. Counts remain decimal strings; slots and block times describe the
observed coverage, not certified gap-free history. Funding rows are **payments,
not market funding rates**. No USD volume, reconstructed book, executable spread
or carry APY is inferred. A quarantined transaction may still contain decoded
instructions; inspect decode statuses before treating its activity as complete.

Responses distinguish `not_configured`, `unavailable`, `available` and `stale`.
An export older than 15 minutes is stale. A freshly exported old dataset can be
`available`: export age is not source freshness. Inspect `catalog_at`, upstream
`acceptance`, decoder version and each metric's source times. Backfill and
independent validation remain upstream limitations. Empty data is not zero market
activity. REST uses the existing read scope; MCP uses the existing MCP scope.
Exports are bounded to 1000 summary rows and 1 MiB, and queries time out after
120 seconds. The HTTP service runs no external commands and accepts no SQL.

Adapter checks: `python3 tools/perps-arb-scanner/scripts/test_phoenix_history.py`
and `cargo test --manifest-path tools/perps-arb-scanner/Cargo.toml phoenix_history`.

### Dashboard signal recovery

The signal tape refreshes over REST every five seconds, including with a read-only
API key. Stream connections and server `lagged` notifications also trigger a
snapshot refresh. Recovery merges observations received during the request,
orders them newest first, and removes duplicate route/timestamp observations.
A denied stream waits for credentials to change; REST polling continues. Only
successful `text/event-stream` responses are interpreted as observations.
Regression checks: `node --test tools/perps-arb-scanner/scripts/dashboard-stream.test.mjs`.

### Source outages

Each lending refresh withdraws previous `loop:*` estimates and replaces the
market set, including when the refreshed set is empty. Failed venues therefore
stop contributing APY/capacity estimates; recovered markets are recomputed on
the next tick. Other strategy families are preserved.

Hyperliquid paper market-making snapshots report `stale_book` or `no_book` with
degraded feed health and no current edge/capacity when book data is unavailable.
Book timestamp and age are explicit inputs. Markout horizons missed during an
outage are omitted instead of being measured using an old or recovery price.
