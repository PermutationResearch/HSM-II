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
  engine.

Code here may import the package. The package must never import anything here: if a package module needs a host
capability, pass it in as an argument.
