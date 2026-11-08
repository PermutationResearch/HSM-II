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
- **run_code is isolated by the process, not the vm.** Model-written code runs in a child Node process started with
  `--permission` and read access to its own entry file only (`code-runner.mjs`), an empty environment, and only
  read-only research tools reachable over IPC. The vm context is escapable; on 2026-11-08 an escaped program still got
  `ERR_ACCESS_DENIED` for file reads and writes, spawning and workers. Node's permission model does not restrict
  network access; the child holds no credentials. Never drop `--permission`, widen `--allow-fs-read`, or pass the
  parent environment. Check: `node --test tests/desk-tools.test.mjs`.
- **Watches and schedules must reach the owner.** A watch alert goes out as a macOS notification (title and value as
  `osascript` arguments, never through a shell) and shows in the desk header; checks run only while the workspace runs,
  and a gap is recorded, never hidden. Check: `node --test tests/watch-desk.test.mjs`.
- **Output shaping is the tool's job.** Every result is kept by evidence handle; over `SHAPE_BUDGET` the model reads a
  digest and uses `zoom_evidence`, never "narrow the request". A new bulky payload kind gets an envelope and a case in
  `tests/output-shaping.test.mjs` (budget, handle, zoom back). run_code inner calls stay tapped (progress + handle).
- **Routing changes are measured.** Changing a group's ask/not/gate, a tool description or a playbook means running
  `node scripts/research/routing-eval.mjs <provider>` before and after; fix a confusion pair where it arises (the
  losing tool's or group's negative, or a playbook that preempts the map), and correct a case only when its expectation
  was wrong, with the reason in a comment. Baseline 2026-11-08 (codex): tool accuracy 0.80 → 0.92 after the first fixes.
- **Cross-thread recall is judge-gated, handoffs are packets.** Anything that brings another conversation into context
  passes the recall judge first (`recall-judge.mjs`); a context-threshold handoff carries handles, and a stance must
  cite a handle from its own conversation. Checks: `tests/recall-judge.test.mjs`, `tests/handoff.test.mjs`.
