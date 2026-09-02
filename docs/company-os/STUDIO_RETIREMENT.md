# HSM-II Studio retirement

The simulation-era HSM-II Studio was retired on 2026-08-31. Company Console is
the sole supported operator UI.

## Why it was retired

Studio combined graph visualization, chat, code execution, council, simulation
state, federation, optimization, generated files, rewards, messages, and vault
operations in one unauthenticated legacy cockpit. Hardening its HTML and SQL
boundaries reduced immediate risk but did not make that runtime authoritative,
tenant-scoped, or coherent with the Postgres Company OS ledger.

The supported replacements already exist in Company Console:

| Retired Studio concern | Company Console replacement |
| --- | --- |
| Graph | `/workspace/graph` |
| Council | `/workspace/council` |
| Context inspection | `/workspace/context-canvas` |
| Runtime/component status | `/workspace/runtime` |
| Evidence, rewards, and quality | `/workspace/quality` |
| Run history and receipts | `/workspace/runs` and `/workspace/trace` |
| Operator chat and task work | `/workspace/dialogue` and `/workspace/issues` |

Studio-only simulation world state, federation controls, and simulator message
panels are not Company OS product capabilities and were not migrated.

## What remains

- `web_interface/viz/index.html` is an inert retirement notice with no scripts,
  forms, API calls, WebSockets, or product controls.
- `hyper-stigmergy` and `hypergraphd` retain default-off diagnostic APIs while
  the broader legacy runtime cutover remains open. Those APIs are not a UI.
- `hyper_graph.json` remains a diagnostic/export format and can be consumed by
  Company Console's graph fallback.
- The old macOS visualization launchers are compatibility redirects to Company
  Console and refuse when the canonical UI is not running.

Do not add capabilities, frontend dependencies, or operator documentation back
to `web_interface/viz/`. New operator work belongs in `web/company-console/`.
