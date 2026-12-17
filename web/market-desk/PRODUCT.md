# Market Desk

One product with one front door. Agents and institutions connect to one URL with one key. The owner gets a daily
desk that remembers their mistakes. The paper harness never signs or places orders. A separate local broker connection
contains an approval-gated path to stage a previewed order with Robinhood; see `CONNECT_FLOW.md` for its boundaries and
verification status before relying on it.

"Market Desk" is a working name. The pages are a visual reconstruction of robinhoodtrenches.com, a third-party site,
so they are fine for personal and internal use. Replace the design and names before any public release, and keep
"Robinhood" out of the product name.

## One command

```sh
cd web/market-desk
./desk setup        # what is missing, and the command that fixes each item (changes nothing)
./desk              # today: what changed, what waits for you, drafts to review, data health
./desk research     # the research agent proposes ideas
./desk decide       # you accept, reject or skip each proposal, one question at a time
./desk postmortem   # the post-mortem agent drafts reviews of closed calls
./desk review       # you confirm the mistake tags you agree with
./desk ui           # the Connect page: link Robinhood (levels 0-3) and a wallet, stage orders for in-app approval
./desk connections  # what is connected, at which level, and any policy alerts
./desk help         # the list; anything else (show, scorecard, close, tag, ...) goes to council-cli.mjs
```

`npm run desk -- <command>` does the same. Both agents run as `claude -p` in `dontAsk` mode, so any tool not on
their list is refused without a prompt. Each job gets only its own `council-cli.mjs` commands, writes only under
`runtime/agent-runs/`, and may call only the exact read-only Market Desk MCP tools in `DESK_READ_TOOLS`. Set
`DESK_MCP_URL` (and `DESK_MCP_TOKEN`) to give them that endpoint. Sign `claude` in once in a terminal first.

## The whole stack, one command

```sh
cd web/market-desk
./desk up            # Robinhood Chain data service, collector, Arb Radar gateway, Connect page
./desk status        # what runs, what answers, and the one command that connects an agent
./desk open          # the Connect page (its Services panel shows the same health)
./desk logs radar    # a service's recent log; ./desk down stops what ./desk up started
```

| Service | Address | Who uses it |
|---|---|---|
| Arb Radar + gateway | `http://127.0.0.1:8787/mcp` | **Every agent.** One MCP with radar strategies and signals plus all Robinhood Chain and Hyperliquid data tools |
| Robinhood Chain data | `http://127.0.0.1:8123` | The gateway (and its own pages); agents should use the gateway |
| Journal collector | none | Feeds the owner's journal |
| Connect page | `http://127.0.0.1:8776` | The owner only |

Connect an agent: `claude mcp add market-desk --transport http http://127.0.0.1:8787/mcp`.

`./desk up` never starts a second copy of a service already running elsewhere. It refuses to start a data-writing
service when that volume has under 2 GiB free, because a full disk wedges every tool on the Mac. Set `MARKET_DESK_DATA`
to a roomier volume for service data; the data service's capture alone can grow by gigabytes. The radar config
(`~/.market-desk/radar.toml`) is written once with the gateway and never overwritten. The Financial Agents catalog in the
Company Console lists Market Desk with the same endpoint.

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
owner ──> ./desk ──> ~/.market-desk/harness.sqlite   (never served to agents)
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

## The research agent (AI does the legwork)

Each day, a Claude run follows `agents/daily-research.md`. It reads the market evidence (`council-cli.mjs symbols`,
`evidence`) and the Market Desk MCP tools, then writes a proposals file: thesis, falsifier, confidence, bull and bear
claims. It runs `council-cli.mjs ingest`. The gate (`council-intake.mjs`) decides what reaches your journal:

| The agent does | The code enforces |
|---|---|
| Finds candidates and reads the data | Only claims citing store observation ids known at intake time count; uncited, future-dated or wrong-symbol claims are dropped |
| Argues for and against | An agent's case counts once per side however many claims it lists, and agents never veto or lift a veto |
| Adds context from MCP tools or pages | Kept as unverified context; it never moves a verdict |
| Sets a confidence | Scored by the calibration table; agent rules start unvalidated |
| — | Sizes, verdicts, owner decisions or its own facts in the file are refused outright |
| — | Retrying a run never proposes twice; the scorecard judges each agent (`by_source`) separately |

The result is a proposed call at most. You decide in the CLI, and only you place an order, with your broker.

**Running it.** Prerequisites: `npm ci` in `web/market-desk`, the harness collecting (`node harness-runner.mjs run`),
and the Market Desk MCP connected to the Claude client that runs the brief. Then run the brief as a daily scheduled
Claude task, for example in the Claude app. It is not scheduled yet.

## The post-mortem agent

When an accepted call closes, `./desk postmortem` runs `agents/post-mortem.md`. The agent reads the call as decided
(`postmortem-context`): thesis, falsifier, debate, your pre-mortem, the result, the price excursions while held, and
the symbol's observations. It drafts what happened, whether your pre-mortem came true, a lesson, and suggested
mistake tags. The gate (`council-postmortem.mjs`) enforces the rules:

- Each suggested tag cites observations about that symbol from the call's window, or the call's own evidence.
- The agent cannot tag, confirm, or restate prices or the result.
- Each call gets one post-mortem, and a dismissed draft is not redrafted.

A suggestion becomes a mistake tag, and so a checklist item on your next call for that symbol or rule, only when you
confirm it in `./desk review`.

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

Accepting a call records your decision; it does not itself place an order. The separate Robinhood connection can stage
an exact preview only after your confirmation and a fresh check that broker trade approvals are on. Each mistake you
tag becomes a checklist item on the next call for that symbol or rule. You cannot
accept that call until you acknowledge it.

## Many users

`MULTI_USER.md` maps each box of a multi-user setup to what this repo already has, with the blockers. Counsel's
answer and Company OS's open shared-hosting risk TM-03 come first, so Phase A is one dedicated instance per user.

## Invariants

- The paper harness is keyless and never signs or places orders. The separate broker connection follows the
  approval-gated policy in `CONNECT_FLOW.md`; its access token is stored locally in the macOS Keychain.
- The data service's `/mcp` is public read-only data. The council journal and brokerage data never reach it or the gateway.
- Sizing comes from `harness-risk.mjs`. A proposal that brings its own size is refused.
- Missing pool state, a stale quote or unconfirmed eligibility is a veto, never an assumption.
- Scorecard figures under 30 closed calls are labelled not meaningful.

## Where your journal lives

The journal is durable private history, so it lives outside every checkout and worktree, at
`$MARKET_DESK_HOME/harness.sqlite`. `MARKET_DESK_HOME` defaults to `~/.market-desk`, with mode 0700 and the files 0600.
`MARKET_DESK_STORE` or `--store` overrides the path. A multi-user deployment gives each user their own home.

- `./desk where` shows the journal path, the backups and where the journal came from.
- `./desk` takes a verified snapshot once a day into `~/.market-desk/backups/`, keeping 14. `./desk backup` takes one
  now. Set `MARKET_DESK_BACKUP_DIR` (for example a folder on LaCie) to keep a second copy there. If that drive is not
  mounted, the copy is skipped and reported.
- **Restore:** stop the collector, then copy a snapshot over `~/.market-desk/harness.sqlite`.
- **Path changes never fork history.** If the home has no journal but an older one exists in `runtime/`, every
  command refuses and names `./desk migrate-store`. That command refuses while the file is open, copies with
  `VACUUM INTO`, checks integrity and every table's row count, and renames the original `*.migrated-<time>`
  instead of deleting it.

## Moving from the legacy copy

`website-clones/robinhoodtrenches-clone` is git-ignored. It stays as the live local copy until you switch over:

1. Stop its server.
2. Copy its `runtime/` (capture, issuer cache, `harness.sqlite`) into `web/market-desk/runtime/`.
3. Run `npm ci` and `npm run build:account` in `web/market-desk`.
4. Start `server.mjs` from `web/market-desk`, and point launch configs there.

Do not track the clone in place. A merge that adds files at a path where untracked copies already exist fails until
those copies are moved.
