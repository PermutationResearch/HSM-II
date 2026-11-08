# AGENTS.md — Research chat boundaries

Apply the root and `web/market-desk/AGENTS.md` first. These rules hold the research chat to the packaging target the
owner set on 2026-11-08 (brief §10): it will ship as `research-core`, one folder per data source, `research-ui` and a
thin MCP shell, with all state in one home. The physical extraction is the last step of that brief; until then the code
stays here, but new code must already respect the lines it will be cut along. `tests/research-boundaries.test.mjs`
enforces the first, second and fifth rules.

- **Core imports nothing from the host app.** A new module in `research/` imports only Node built-ins, other
  `research/` modules and `json-runtime/`; never `../` (desk server, `agent-mcp.mjs`, `research-mcp.mjs`, Trenches code,
  `services/`). Pass host capabilities in as arguments (as `createResearchCards({ runTool })` does). The modules that
  already reach outside are listed in the test; that list only shrinks.
- **A data source is one module and imports no other source.** `kalshi.mjs`, `morpho.mjs`, `hyperliquid-candles.mjs`,
  `top-markets.mjs`, `market-data.mjs`, `macro-board.mjs`, `daily-forecast.mjs`: a reader per venue, Node built-ins only,
  its routing text in `tool-map.mjs` (later its manifest folder). Combining sources happens in a module that receives
  them (`venue-pair.mjs` takes the Kalshi reader as an argument).
- **New state goes in the workspace home, never in the repo tree.** Write under `MARKET_DESK_HOME` (`desk-home.mjs`;
  `RESEARCH_HOME` after extraction), with `0600` files and `0700` folders. No new captures, caches or databases beside
  the code.
- **Client renderers are self-contained.** Until `research-ui` exists, a new renderer in `chat-workspace.js` is a
  function from its payload to an element, using only the shared helpers (`el`, `card`, `registeredVisual`,
  `sourceLogo`, formatting); no new page globals or assumptions about the host page. That is what the mount API will
  wrap.
- **Footprint.** A source module stays under 20 KB. Captures (`.har`), reference dumps, study notes and Python files do
  not belong in this folder; the ones already here are listed in the test and move out at extraction.
