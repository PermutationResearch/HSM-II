# Market Desk

One product with one front door. Agents and institutions connect to one URL with one key. The owner gets a daily
desk that remembers their mistakes. Nothing in it signs, sends or places an order.

"Market Desk" is a working name. The pages are a visual reconstruction of robinhoodtrenches.com, a third-party site,
so they are fine for personal and internal use. Replace the design and names before any public release, and keep
"Robinhood" out of the product name.

## The pieces

| Part | Path | Runtime | Listens | Role |
|---|---|---|---|---|
| **Gateway: Arb Radar** | `tools/perps-arb-scanner` | Rust | `:8787`, public behind TLS | The front door: auth (API keys, stake tiers), REST `/v1/*`, SSE, dashboard `/`, and the one `/mcp` that agents use |
| **Chain and Hyperliquid data service** | `web/market-desk` (`server.mjs`) | Node 22.5+ | `127.0.0.1:8123`, loopback only | Robinhood Chain stock-token tape, flow, wallets, token verification, Hyperliquid tape and books, and the pages (`index`, `stocks`, `hyperliquid`, `portfolio`, `account`) |
| **Paper harness** | `web/market-desk/harness-*.mjs` | Node | none | Point-in-time store, three rules, risk limits, paper fills, decision receipts (`HARNESS.md`) |
| **Council desk** | `web/market-desk/harness-council.mjs`, `council-cli.mjs` | Node | none, CLI only | The owner's journal: debate, verdicts, checklist from past mistakes, pre-mortems, scorecard, morning brief |
| **Brokerage** | Robinhood's own MCP (`ROBINHOOD_AGENT_TOOLS.md`) | external | external | Account data and orders. Agents call it directly; Market Desk never does |

```
agent / client ──TLS──> Arb Radar :8787 ──/mcp, /v1/chain/*──> data service 127.0.0.1:8123
                         (auth, API, MCP)                     (chain + Hyperliquid data, pages)
owner ──> node council-cli.mjs ──> runtime/harness.sqlite   (never served to agents)
```

## Who owns each source

Each source has one owner, so agents never get two answers to the same question.

| Data | Owner | Agent tools |
|---|---|---|
| Robinhood Chain stock tokens: tape, flow, pulse, candles, wallets, verification, pools | data service | `get_stock_token_*`, `get_tape`, `get_wallet_*`, `verify_tokens`, `get_pools`, … |
| Hyperliquid tape, large fills, tracked books, public forecast | data service | `get_hyperliquid_*` |
| Strategies, arbitrage routes, LST carry and loops, venue finder, dry runs | Arb Radar | `list_strategies`, `recent_signals`, `find_venues`, `recent_dry_runs`, … |
| Hyperliquid HIP-3 books and funding used to price basis routes; paper market making | Arb Radar | inside strategy and signal snapshots |
| Paper ledger for radar routes | Arb Radar | `paper_trades`, `record_paper_*` (`paper` scope) |
| Council journal, paper harness positions | owner only | none |

One overlap is intentional. Both halves read Robinhood's public token registry (`/rhj/assets`) and quotes, and each
uses them as its own identity gate. Neither proxies the other for that.

## Connect an agent

Production (deploy bundle: `tools/perps-arb-scanner/deploy`):

```sh
claude mcp add --transport http market-desk https://<DOMAIN>/mcp --header "Authorization: Bearer <key>"
```

Local:

```sh
# 1. data service, loopback
npm --prefix web/market-desk ci && npm --prefix web/market-desk run build:account   # account page bundle
node web/market-desk/server.mjs
# 2. gateway with [gateway] trenches_url = "http://127.0.0.1:8123" in its config
cargo run --manifest-path tools/perps-arb-scanner/Cargo.toml -- --config tools/perps-arb-scanner/config.toml --listen 127.0.0.1:8787
# 3. agents use http://127.0.0.1:8787/mcp
```

## The owner's daily loop

```sh
cd web/market-desk
node council-cli.mjs eligibility CA confirmed       # once; until then every idea is vetoed
node council-cli.mjs brief                          # only what changed since the last brief
node council-cli.mjs show 12                        # thesis, falsifier, bull/bear/risk points, checklist
node council-cli.mjs accept 12 --entry 184.20 --pre-mortem "loses if guidance is cut" --ack eligibility,falsifier,pre_mortem,repeat:chased_move
node council-cli.mjs tag 12 chased_move --note "bought after a 4% day"
node council-cli.mjs close 12 --exit 179.10
node council-cli.mjs scorecard                      # followed vs overridden, by rule and tag, calibration
```

Accepting a call records your decision. To trade, use your broker; with Robinhood's MCP, every order needs your
explicit yes. Each mistake you tag becomes a checklist item on the next call for that symbol or rule. You cannot
accept that call until you acknowledge it.

## Invariants

- No keys, no signing, no orders anywhere in Market Desk.
- The data service's `/mcp` is public read-only data. The council journal and brokerage data never reach it or the gateway.
- Sizing comes from `harness-risk.mjs`. A proposal that brings its own size is refused.
- Missing pool state, a stale quote or unconfirmed eligibility is a veto, never an assumption.
- Scorecard figures under 30 closed calls are labelled not meaningful.

## Moving from the legacy copy

`website-clones/robinhoodtrenches-clone` is git-ignored. It stays as the live local copy until you switch over:

1. Stop its server.
2. Copy its `runtime/` (capture, issuer cache, `harness.sqlite`) into `web/market-desk/runtime/`.
3. Run `npm ci` and `npm run build:account` in `web/market-desk`.
4. Start `server.mjs` from `web/market-desk`, and point launch configs there.

Do not track the clone in place. A merge that adds files at a path where untracked copies already exist fails until
those copies are moved.
