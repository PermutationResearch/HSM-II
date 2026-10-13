# Connecting your AI to Robinhood or a wallet: flow and policy (2026-10-13)

Status: **built 2026-10-13** as the web page `./desk ui` (Robinhood Levels 0-3, wallet W0-W1). W2 is not built; see below. The live Robinhood sign-in has not been completed yet: OAuth discovery against the real endpoint works, and the rest is tested against a local fake.

## What changed from the first design

- **The desk's own code makes every Robinhood call, never an agent.** Approval checks, previews and staging are deterministic code in `desk-connect.mjs`, with no LLM in the order path. Agents never get Robinhood tools. At Level 1 and above, the research agent gets a positions summary as an unverified context file, with no account numbers.
- **The sign-in token lives on this Mac only**, in the macOS Keychain (`secret-store.mjs`), never on a server. This replaces "tokens stay in the user's AI client". The Claude Code permission profile in step 7 is no longer needed, because no agent holds Robinhood tools.
- The page is a separate local server (`desk-server.mjs`). It listens on 127.0.0.1:8776 (override with `MARKET_DESK_PORT`) with a per-launch token, Host and Origin checks, a strict CSP, and an OAuth callback bound by single-use state. The public data server never sees brokerage data.
- **W2 (unsigned wallet transactions) is not built.** No swap-router address on Robinhood Chain has been verified (the research note lists factories, quoters and Multicall, not a router). Market Desk does not guess contract addresses that users would sign against.

Original design follows.

Status at design time: design. Not built. Facts about Robinhood come from "Onboarding an external agent" and "Trading with your
agent" (fetched 2026-10-13; see `ROBINHOOD_AGENT_TOOLS.md`). Items marked **verify** must be confirmed before building.

## The problem in one paragraph

Robinhood's connector is all or nothing. One OAuth scope (`internal`) lets the agent read **every** Robinhood account,
including account numbers, positions, balances and order history, and place orders in the MCP account. Trade approvals
are **off by default** for external agents. We cannot narrow the token. So the policy has to live in two places: which
tools each agent may call, and Robinhood's own approval switch, which we check before anything order-shaped. The UX job
is to make a coarse, scary permission feel small, clear and reversible.

## Principles

1. **Read before trade.** Connecting gives read access only. Trading is a separate, later, explicit step that most
   users never take.
2. **Say exactly what the agent will see.** Use plain words and real examples, before any OAuth screen.
3. **Least tools, not least token.** Narrow by allowlisting tools per agent, because the token can't be narrowed.
4. **Two locks on any order.** Our per-order yes, *and* Robinhood's trade approvals turned ON. If either is off, no
   order tool runs.
5. **We never hold keys or tokens.** Robinhood tokens stay in the user's own AI client. Wallets never give us a private
   key or seed phrase, ever.
6. **Everything visible, everything revocable.** One screen shows each connection, its level, its last use and how to
   remove it.

## The trust ladder

Users climb one rung at a time. Each rung shows what it adds and what it costs.

| Level | Name | What the AI can do | Robinhood tools allowed | Extra lock |
|---|---|---|---|---|
| **0** | Market data | Research public markets | none | none (default; nothing connected) |
| **1** | See my portfolio | Tailor ideas to what you hold: "you already have 18% in NVDA" | `get_portfolio`, `get_equity_positions`, `get_crypto_positions`, `get_option_positions`, `get_watchlists`, `get_watchlist_items` | none |
| **2** | Preview orders | Show the exact order Robinhood would accept, without placing it | Level 1 + `get_equity_tradability`, `review_equity_order`, `review_option_order`, `preview_crypto_order` | none (Robinhood marks these preview or simulation only) |
| **3** | Stage orders for my approval | Put a specific limit order into your Robinhood app as a *proposal*; you tap to place it | Level 2 + `get_trade_approval_setting` + `place_equity_order` (limit only) | Approvals **ON**, checked right before every call, plus your yes in Market Desk |

Never offered, at any level:
- approvals-off trading;
- options exercise;
- crypto orders from agents (Robinhood keeps approvals on for crypto in California and Connecticut, which is a sign of
  the risk);
- alerts, scans and watchlist edits by background agents;
- `get_accounts`, account numbers and full order history in agent context, unless a feature truly needs them.

**Background agents** (`./desk research`, `./desk postmortem`) stop at Level 1, read only. Only *you*, in an
interactive session, can use Levels 2 and 3.

## The flow: `./desk connect robinhood`

The same steps later become a local web page.

```
1. What this does     →  2. Pick a level      →  3. Add the connector   →  4. Sign in at Robinhood
   (plain-words card)      (default: 1)            (we run the one          (browser; Robinhood
                                                    official command)        opens your MCP account)
        ↓
5. We verify          →  6. Safety check      →  7. Lock it in          →  8. Done card
   (one small probe:       (Level 3 only:          (permission profile      ("Connected: see my
    can read positions?)    approvals must be ON)   written: allow / ask     portfolio. Orders:
                                                    / deny)                   blocked.")
```

**Step 1, the plain-words card** (the copy matters):

> **Connect Robinhood to your AI**
> Your AI will be able to **see**: all your Robinhood accounts, including account numbers, positions, balances and
> past orders. Robinhood does not let us limit this, so Market Desk limits which tools your AI uses instead.
> Your AI will **not** be able to: move money, change settings, or trade in any account except a separate
> "MCP account" that you fund yourself.
> Robinhood turns trade approvals **off** for AI agents by default. Market Desk will not let your AI place an
> order unless you turn them on. Here's how →
> [Continue with "See my portfolio"]   [Choose a different level]   [Cancel]

**Step 3:** if the connector is missing, run Robinhood's own command:
`claude mcp add robinhood-trading --transport http https://agent.robinhood.com/mcp/trading`.

**Step 4:** the user runs `/mcp` → `robinhood-trading` → sign in. Robinhood prompts them to open the MCP account. It
needs a primary account in good standing and counts toward the limit of 10 accounts. Say this up front so it is no
surprise.

**Step 5, verify.** A `claude -p` probe whose only allowed tools are the chosen level's read tools. It reports "can
read positions: yes/no". Cost: one short run, stated on screen.

**Step 6, Level 3 only.** The probe also calls `get_trade_approval_setting`. If approvals are off, show the exact path
(MCP account tab → tap your agent → Safety Controls → Trade approvals) and re-check. Never continue with them off.

**Step 7, lock it in.** Write a Claude Code permission profile for Market Desk sessions:
- `allow` the level's read tools;
- `ask` for staged orders (Level 3);
- `deny` every other Robinhood tool, including `exercise_option`, crypto orders and all `cancel_*` except on orders
  the desk staged.

**Verify** the exact `permissions.allow/ask/deny` syntax for MCP tools in Claude Code's docs before building. Desk
background agents keep their own allowlist (`desk.mjs`), which never includes Robinhood tools above Level 1.

**Step 8:** `./desk connections` from then on shows the level, when each tool was last used, whether approvals are on
(as last checked) and how to disconnect.

## Staging an order (Level 3): the one-tap finish

After `./desk decide` accepts a call:

1. The desk asks: "Stage this as a limit order in your Robinhood app for approval?" It shows symbol, side, quantity
   and limit price. **Quantity comes from `harness-risk.mjs` or from you, never from the agent.**
2. Immediately before the call, check `get_trade_approval_setting`. If it is not ON, stop and say why.
3. `place_equity_order` (limit, MCP account). With approvals ON, Robinhood treats it as a *proposal*. You review and
   place it in the Robinhood app.
4. Record the staged order id with the call in your journal, so the post-mortem can compare plan with fill.
5. If Robinhood's reply shows the order executed instead of pending approval (the setting was flipped mid-flow), alert
   you at once and record it as a policy breach. **Verify** what the response looks like in each state with a $1
   limit order far from the market.

This gives users "AI finds it, AI stages it, I tap once" without the AI ever trading on its own.

## Wallet flow: `./desk connect wallet`

| Level | What happens | We ask for | We never ask for |
|---|---|---|---|
| **W0 Watch** | Paste a public `0x…` address. The desk reads stock-token holdings and trading history on Robinhood Chain (`get_wallet_holdings`, `get_wallet_trading`) | The public address | Signatures, keys |
| **W1 Prove it's mine** | Sign a plain-text message in your wallet (EIP-191 / Sign-In with Ethereum style), verified locally with `eth-signature.mjs`. This links the wallet to your journal and to Arb Radar stake tiers | One signature of a message that names Market Desk, the address, a nonce and an expiry | Approvals, transfers, `eth_sign` of hashes |
| **W2 Prepare a transaction** | The desk builds an **unsigned** transaction (as Arb Radar's `/v1/lst-routes/build` already does for Solana). Your wallet shows it, and you sign and send it there | A click in your own wallet | Private keys, seed phrases, blanket token approvals |

Wallet copy rule: show "**Market Desk will never ask for your seed phrase or private key. Anyone who does is
stealing.**" on every wallet screen.

## Policy enforcement points

| # | Where | What it stops |
|---|---|---|
| 1 | `desk.mjs` per-job allowlist, `dontAsk` mode (exists, verified live) | Background agents calling anything above Level 1 |
| 2 | Claude Code permission profile (step 7) | Your interactive AI calling tools above your chosen level |
| 3 | Approval preflight (`get_trade_approval_setting`) | Any order while Robinhood approvals are off |
| 4 | Robinhood trade approvals | An order reaching the market without your tap in the app |
| 5 | Intake gates (exist) | Robinhood or MCP content counting as evidence; it stays unverified context |
| 6 | Journal receipts | Unseen activity: every Robinhood tool call by a desk agent is recorded (tool, time, level; no account numbers) |

## What we will not build

- A proxy that holds users' Robinhood tokens. This would need the credential-service work and the TM-03 closure
  described in `MULTI_USER.md`.
- Any setting that runs with approvals off.
- Automatic level upgrades. Only the user climbs the ladder, one rung at a time.

## Open questions for the owner

1. Is Level 3 (staging orders for in-app approval) in the product at all, or is it Level 2 at most for now?
2. Is the CLI wizard first, or the local web page first (the trenches site has an account page with Privy)?
3. W1 wallet sign-in: reuse Privy or the radar's EIP-191 flow, or support both?
