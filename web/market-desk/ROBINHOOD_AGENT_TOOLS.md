# Robinhood agentic trading tools (for agents, not this server)

Robinhood's agentic trading MCP gives an agent the owner's brokerage data: accounts, portfolio, watchlists, market data, equities, options and crypto. **Agents call it directly. This server and the paper-trading harness never do.** The harness stays keyless (`HARNESS.md`, `AGENTS.md`), and brokerage data is private to the account owner, so it never reaches the public site. Decision: owner, 2026-09-30.

The only Robinhood data this server reads is the public stock-token directory (`/rhj/assets`, `official-stocks.mjs`) and quotes (`/rhj/prices`, `stock-quotes.mjs`, `STOCK-QUOTES.md`).

## Connecting

- **Endpoint:** `https://agent.robinhood.com/mcp/trading`, HTTP transport. It is already configured for this repo as the `robinhood-trading` MCP server.
- **Auth:** OAuth 2.1. It uses PKCE S256, dynamic client registration and refresh tokens, with the single scope `internal`. An unauthenticated `initialize` returns 401 with `resource_metadata` (checked 2026-09-30). Sign in with `/mcp` → `robinhood-trading` in an interactive `claude`, or from the app's connector settings. The first sign-in prompts to open a dedicated **MCP account**. That is a self-directed individual account and counts toward Robinhood's limit of 10. It needs a primary individual investing account in good standing ("Onboarding an external agent", fetched 2026-10-13).
- **Access:**
  - Reads cover **every** Robinhood account: numbers, positions, balances, and order and transaction history.
  - Trades are possible only in the MCP account (Robinhood also calls it the Agentic account).
  - The agent cannot transfer money, stake or lend crypto, or change account settings.
- **Trade approvals are OFF by default for external agents.** Robinhood says: "turned on by default for Robinhood Agents (built-in agents), and are turned off by default for MCP accounts (external agents)" ("Trading with your agent", fetched 2026-10-13). With approvals on, the agent proposes and the owner places the order in the app. Turn them on in the app: MCP account tab → tap the connected agent → Safety Controls → Trade approvals. Some trades may still need approval with the setting off.

## Tools

Source: Robinhood support, "Trading with your agent" (its built-in/external tool table) and "Onboarding an external agent". First fetched 2026-09-30; re-checked 2026-10-13, when all 93 tool names on the page matched this file. The names have not been checked against the live `tools/list`. Recheck after sign-in, and update this file if they differ.

Each tool falls into one of three classes:

- **Read:** no side effects.
- **Changes state:** alters Robinhood data but never trades.
- **Order:** places, cancels or exercises. Order tools require an explicit, per-order yes from the owner in chat.

| Category | Read | Changes state | Order |
|---|---|---|---|
| Account & portfolio | `get_accounts`, `get_portfolio`, `get_realized_pnl`, `get_pnl_trade_history`, `search`, `get_limited_margin_upgrade_info`, `get_trade_approvals`, `get_trade_approval_setting` | `decline_trade_approval` | |
| Watchlists | `get_watchlists`, `get_watchlist_items`, `get_option_watchlist`, `get_popular_watchlists` | `create_watchlist`, `update_watchlist`, `follow_watchlist`, `unfollow_watchlist`, `add_to_watchlist`, `remove_from_watchlist`, `add_option_to_watchlist`, `remove_option_from_watchlist` | |
| Market data | `get_equity_historicals`, `get_equity_fundamentals`, `get_financials`, `get_equity_price_book` (≤4 symbols), `get_equity_technical_indicators`, `get_earnings_results`, `get_earnings_calendar` (≤31 days), `get_indexes`, `get_index_quotes`, `get_index_historicals`, `get_equity_news`, `get_sec_filing_index`, `get_sec_filing`, `get_sec_filing_facts`, `get_sec_filing_facts_catalog`, `get_politician_trades`, `get_equity_analyst_ratings` | | |
| Equities | `get_equity_positions`, `get_equity_tax_lots`, `get_equity_quotes` (≤20 symbols), `get_equity_orders`, `get_equity_tradability`, `review_equity_order` (simulation only) | | `place_equity_order`, `cancel_equity_order` |
| Options | `get_option_level_upgrade_info`, `get_option_chains`, `get_option_instruments`, `get_option_historicals`, `get_option_quotes`, `get_option_positions`, `get_option_orders`, `review_option_order` (simulation only) | | `place_option_order`, `cancel_option_order`, `exercise_option`, `cancel_option_exercise` |
| Crypto | `get_currency_pairs`, `get_crypto_quotes`, `get_crypto_positions`, `get_crypto_orders`, `get_crypto_account_onboarding_info`, `get_crypto_tax_lots`, `preview_crypto_order` (preview only) | | `place_crypto_order`, `cancel_crypto_order` |
| Scanner | `get_scans`, `get_scanner_filter_specs`, `get_scanner_datapoints`, `preview_scan` | `create_scan`, `run_scan`, `update_scan_filters`, `update_scan_config` | |
| Alerts | `get_alerts`, `get_alert_log` | `create_alert`, `update_alert`, `delete_alert`, `mark_alerts_read` | |
| Advanced orders | `get_advanced_orders`, `review_advanced_order` (preview only) | | `place_advanced_order`, `cancel_advanced_order` |
| Legend charts (external agents only) | `get_legend_charts`, `get_legend_indicators`, `get_legend_indicator_catalog`, `get_legend_layouts` | `set_legend_chart_settings`, `add_legend_indicator`, `update_legend_indicator`, `remove_legend_indicator` | |

The two agent types differ in two places, per the page's tool table on 2026-10-13. `get_earnings_transcript` is for built-in agents only. The eight `*_legend_*` chart tools are for **external agents only**. (This file said the reverse for Legend until 2026-10-13.)

Equity order types:

- market (by shares or by dollars)
- limit
- stop limit
- stop market
- take profit / stop loss, which appears among the advanced orders

Trading follows standard market hours. Robinhood publishes no rate limits.

## Relation to this repo's data

- **Robinhood equity quotes vs. stock tokens:** `get_equity_quotes` and `/rhj/prices` both quote the underlying equity, not an on-chain stock token. Neither is an executable DEX price. The rules in `STOCK-QUOTES.md` apply to both.
- **Nothing from the MCP enters the harness journal (`~/.market-desk/harness.sqlite`),** the tape, or trader accounting. An agent that wants to compare MCP data with this server's data reads both and labels each source.
