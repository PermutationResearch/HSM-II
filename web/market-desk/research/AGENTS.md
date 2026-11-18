# AGENTS.md — Research host

Apply the root and `web/market-desk/AGENTS.md` first. The research chat itself moved to `web/research/` on 2026-11-08:
`core/`, `sources/<id>/`, `ui/` and its own tests. Its rules are in `web/research/AGENTS.md`; read them before
changing anything it imports.

This folder is the desk's side of the research chat:

- the workspace server (`local-workspace-server.mjs`), which serves `web/research/ui/` and wires host tools in;
- the Hearth MCP shell (`hearth-mcp-server.mjs`) and the bundle build scripts (`build-registry.mjs`,
  `build-mcp-app-host.mjs`, `build-workspace-app.mjs`), which write into the package;
- the monitor and installers (`workspace-monitor.mjs`, `install-workspace-monitor.mjs`, `install-desk-collectors.mjs`,
  `monitor-alerts.mjs`, `source-heartbeat.mjs`, `thelma-pipeline-health.mjs`, `thelma_outcomes.py`). Installed launchd
  agents run these by absolute path, so moving one breaks the installed job until it is reinstalled;
- the desk-specific studies: Ironflow, Pine, Polymarket monitors, forest and threshold audits, and the common-research
  engine;
- order flow: `pinechart-flow.mjs` runs Pinechart's own `src/orderflow/` code from the operator's Pinechart project
  through its tsx, with every engine file fingerprinted. It takes bars from the Pinechart core when that is running
  and from Binance klines otherwise; it never starts the core and never re-implements the delta, profile or footprint
  arithmetic. `flow-screener.mjs` screens the most traded pairs after each closed bar, records only crossings, and
  makes each one a trigger hit. Checks: `node --test tests/pinechart-flow.test.mjs tests/flow-screener.test.mjs` and
  `node tests/flow-cards-browser.test.mjs`.

- the turn gate (`turn-gate.mjs`): answer, clarify, decline or escalate before the research loop runs. Rules settle orders
  and transfers (escalate: the desk is research-only), chatter and full questions; a short message gets one typed
  low-effort call. Anything invalid or failed answers, because refusing or asking back too often is a measured failure
  mode. Check: `node --test tests/turn-gate.test.mjs`. Answer feedback is posted to `/feedback`
  (`tests/answer-feedback-browser.test.mjs`).

- pinned workspace data (owner, 2026-11-10): each `research_workspace` call stores the mapped dataset it scored in
  `research_workspace_snapshots` (`research-jobs.mjs`, keyed by the SHA-256 of the source selection and the stored bytes,
  with the hash of the mapping code, `common-data.mjs` and `common-engine.mjs`) and returns `snapshot.id`. A
  follow-up passes `snapshot_id` and scores those rows; a different product or source selection, an unknown id or
  changed bytes are refused, never re-read from the source. Snapshots are retained as research history; a database
  trigger also preserves them against older clients' pruning statements. New snapshots respect the disk reserve. Check:
  `node --test tests/workspace-snapshot.test.mjs` (from `web/market-desk`).

- a fresh install is quiet (owner, 2026-11-18): anything the workspace would start, offer or spend on without being
  asked gets a switch in `desk-defaults.mjs` that is off unless its variable is `1` or `RESEARCH_OWNER_DESK=1`. That
  covers background loops, tools that run the learning loop, and a move to a per-token API key. Measured on a scratch
  home over 20 s: 0 outbound requests by default, 459 with `RESEARCH_OWNER_DESK=1`. The start line never puts the
  workspace token in a log file. Checks: `node --test tests/desk-defaults.test.mjs tests/provider-fallback.test.mjs
  tests/research-start-line.test.mjs tests/research-desk-defaults-integration.test.mjs tests/crash-record.test.mjs`.

Code here may import the package. The package must never import anything here: if a package module needs a host
capability, pass it in as an argument.
