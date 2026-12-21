# Interactive workbenches: restart handoff

The user authorized a graceful Mac restart, then asked to finish all interactive research workbenches in the Thalex style, fix the visual issue, test with real data, and make the result live. Restart may interrupt the current Codex session; resume from this checkpoint after sign-in.

## Candidate and safety

Candidate checkout: `research/interactive-workbench-candidate-20261113`, based on `00731e3d7`. Its Git object alternates point to `/Volumes/LaCie/research-integration/archive-source-20261113`; keep that external drive mounted. Candidate changes are uncommitted and preserved there. Its untracked node_modules entries are symlinks to existing dependencies; do not stage them. The main checkout is shared and contains unrelated dirty changes; preserve them. Another session owns HIP-4 wallet work in the main checkout: do not overwrite or integrate it without review.

Read `docs/company-os/SESSION_INTEGRATION.md` before integrating sessions or promoting. Create explicit, reviewed candidate commits and verify fresh and upgrade databases as required; never broadly stage shared changes. The running research chat was at port 4318 from `/Users/cno/.market-desk/releases/research-00731e3d7` before restart. Do not assume it or its collectors restarted; inspect actual service state.

## What exists

The candidate corrects expiry categories in chart shape selection, exposes the volatility workbench control to the model, and adds an inline editable payoff workbench. It also adds seeded sample paths and a native simulation chart with editable inputs; the simulation samples are modeled reference-forward paths, not observed prices. This is partial work, not full Thalex-style parity. Generic controls, other workbenches, the visual issue, and the real-data simulation verification still need attention. The HTML evidence gate has previously rejected actual SVG geometry and axis numbers; investigate the false positive without weakening evidence safety.

Before restart the candidate passed its focused shape, grounding, agent, workbench, simulation and browser-fixture tests, red-squigglies, and shared-tree doctor. A real candidate ETH payoff test changed a leg from one to two contracts and recalculated the chart and evidence. The new simulator was NOT tested on real data: the candidate loaded a BTC options chain but the run was stopped when disk space fell below 1 GiB. Some other old live workbenches were exercised on real data, but that does not establish full coverage. Check current files and rerun proportionate verification after further edits.

## After restart

1. Check `df -h`, `sysctl vm.swapusage`, candidate Git status, mounted external drive, running services, and shared-tree state. macOS manages swap; never delete active swap files. Avoid deleting user databases or active rehearsal data. Previously observed PostgreSQL rehearsal directories in `/private/tmp` belonged to running user workflows; verify current ownership and activity before considering cleanup.
2. Inspect remaining native interactive views and implement the user-requested chart-plus-controls experience using actual supported data and calculations, including options, volatility, backtest, hedging, OI/max-pain, carry, and other supported stock, forecast, memecoin and pool views. Report real source gaps honestly; do not substitute fabricated data.
3. Test each supported workbench and changes with real data and interactive controls, including the simulator, and fix the chart layout/visual problem. Record any unavailable data and failed checks accurately.
4. Follow the repository integration policy, run applicable checks, promote only the reviewed integrated release, restart the research chat and required services, and verify the live app and actual data paths. Do not claim completion before those checks.
