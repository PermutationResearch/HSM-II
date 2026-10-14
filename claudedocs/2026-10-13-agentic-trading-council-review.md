# Agentic trading council: review and positioning (2026-10-13)

Status: analysis only. No code changed, no orders placed, no brokerage calls made. Not investment or legal advice.

## 1. What we already have

| Asset | Where | What it does | Keys / execution |
|---|---|---|---|
| Arb radar | `tools/perps-arb-scanner/` | Prices arb, carry and market-making routes from live data. Records inputs for deterministic replay. Paper ledger. Product API: REST, SSE, and an MCP endpoint at `/mcp` with 7 tools. Stake-for-access sign-in. | Never signs or sends. Dry-run executors simulate only. |
| Robinhood Trenches clone | `website-clones/robinhoodtrenches-clone/` | Public Robinhood Chain data: 25 read-only MCP tools (`AGENT_API.md`). Paper-trading harness with three rules (Sunday reopen, after-hours drop, 6-1 momentum), hard risk limits, decision receipts (`HARNESS.md`). | Holds no keys. Brokerage data is explicitly kept out of the harness. |
| Robinhood brokerage MCP | `https://agent.robinhood.com/mcp/trading` (server name `robinhood-trading`) | Owner's accounts, positions, market data, equity, options, crypto orders. | OAuth. **Currently not authorized in this session.** |
| robinhoodtrenches MCP | configured as `robinhoodtrenches` | Reference server for the same public data. | **Connection refused this session (ECONNREFUSED).** |

Two design rules already in the repo are the right foundation for an agentic desk:

- **Point-in-time truth.** The harness stores `observed_at` and `fetched_at` and refuses look-ahead. Each decision keeps a receipt with observation IDs and a hash. That is what makes a debate auditable later.
- **Unknown is not zero.** Radar `net_edge_quote` stays `null` until fees are verified. This prevents a fake "profitable" signal.

## 2. What Robinhood is shipping (what I could verify)

- **Verified from the repo:** the trading MCP supports reads plus orders on equities, options and crypto. Order tools need a per-order yes in chat. The repo notes (2026-09-30) that trade approvals are **off by default** for external agents, and the agent cannot move money, stake or lend crypto, or change settings.
- **From the excerpt you pasted (not independently checked):** agents run in an isolated Robinhood account funded only with what you allocate. You can build agents in the app or connect external agents (Claude, ChatGPT) over MCP. Agents can run scheduled or continuous research loops and propose allocations. Manual approval is on by default. Push notifications and P&L are in-app.
- **Conflict to resolve:** the repo says approvals are off by default for external agents. The excerpt says they are on by default. These may differ between the in-app agents and external MCP clients. Check the live Robinhood help page before designing around either.
- **Not verified:** the official article and newsroom page returned "Too Many Requests" and could not be read. A web search returned only syndicated spam, so I am not relying on it.

## 3. The gap this opens

Robinhood will ship the **execution rail and approval gate**. Most retail agents will be "a chat box that proposes trades." What is missing:

1. **Evidence-backed idea generation** that is point-in-time and reproducible. The radar and harness already produce this.
2. **A structured debate** before anything is proposed: a bull case, a bear case, and a risk veto, each citing observation IDs.
3. **Calibration.** Every council verdict is scored later against what happened, using paper fills. Without this, a "debate" is only opinion.
4. **An auditable decision record** that the owner can accept, reject or ignore, with the same receipt format the harness already uses.

## 4. Proposed utility: "Council" daily desk

A read-only daily brief for the owner, built on existing parts:

1. **Scan.** Harness signals and radar snapshots, plus the stock-token screener, produce candidate ideas. Robinhood brokerage data is included only if the owner has authorized the trading MCP, and it is labelled as a separate source.
2. **Debate.** Three roles run over the same point-in-time snapshot: bull analyst, bear analyst, and risk officer. The risk officer can veto on fixed rules: position cap, drawdown, pool-liquidity status (`pool_health`), eligibility, and missing fee data.
3. **Verdict.** Each idea gets a memo: thesis, the evidence it used (receipt IDs), what would falsify it, and a recommended size, or "no trade."
4. **Propose, do not execute.** The output is a proposal. Any order goes through Robinhood's own order tool, which requires the owner's explicit yes in chat. The council never holds keys and never places an order.
5. **Score.** Each council call is recorded as a paper trade. Hit rate and P&L by role and by rule are reported after 30 and 90 days. Roles that do not add value get cut.

Why this fits: it reuses the harness receipts, paper ledger and risk limits, and adds only the debate and scoring layers. It stays inside the existing "no keys, no sends" invariant.

## 5. Risks and blockers

- **Eligibility.** Robinhood stock tokens are not offered to US persons and are restricted in Canada, the UK and Switzerland (see `docs/research/2026-09-30-robinhood-chain-stock-arb-routes.md`). Confirm the owner's jurisdiction before any idea is presented as actionable. Consider counsel before selling signals to others.
- **No proven edge yet.** Radar stock-token edges (0 to 7 bps gross) are below perp taker fees. Harness results are a short forward test. Debate quality is unproven.
- **LLM judgment is not evidence.** Debaters can agree with each other. Scoring against paper outcomes is the only check on that.
- **Prompt injection.** Ideas can come from web pages and social feeds. Those are data, not instructions.
- **Robinhood's own surface may overlap.** If Robinhood's in-app agents do the same thing, the differentiator is the calibration and the auditable receipts, not the idea generation.

## 6. Next steps (in order, none started)

1. Read Robinhood's live agent help page and newsroom post once the rate limit clears. Resolve the approval-default conflict.
2. Authorize the `robinhood-trading` MCP (via `/mcp` in an interactive `claude`) only if the owner wants brokerage context in the council. Until then the council runs on public data alone.
3. Restore the `robinhoodtrenches` MCP connection, or point the council at the local clone.
4. Prototype the debate step over one existing harness snapshot, with a receipt for each role. Verify that the verdict cites real observation IDs.
5. Start the 30-day paper scoring clock before anyone reads the output as a recommendation.

## 7. Open decisions for the owner

- Jurisdiction and eligibility for the stock-token and perp routes.
- Whether the council should read the brokerage account at all, or stay on public data.
- Whether to build the debate layer in this repo or as a separate agent.
