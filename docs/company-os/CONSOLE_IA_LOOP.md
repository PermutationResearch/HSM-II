# Console Information Architecture: Operating Loop and Everyday Shortcuts

The workspace nav preserves the ordered operating loop, Chat → Work → Proof →
Operate, with three bounded everyday shortcuts for one-click access.
Guarded by `web/company-console/scripts/vocabulary-diet-contract.test.mjs`.

## Primary nav (exactly seven)

| Item | Route | What lives here |
|---|---|---|
| Chat | `/workspace/start` | The front door. Tell the company what needs to happen. |
| Work | `/workspace/issues` | One task ledger. Family tabs: All tasks, Your tasks, Approvals, Beads. |
| Beads | `/workspace/beads` | Task graph, dependencies, and ready work from the same task ledger; not a second work system. |
| Proof | `/workspace/quality` | Evidence. Family tabs: Quality, Run receipts, Trust trail. |
| Agents | `/workspace/agents` | Team roster and agent workspaces. |
| Connectors | `/workspace/credentials` | Connected accounts and integration credentials. |
| Operate | `/workspace/operate` | Everything admin, grouped by job: automation (daemons), access & governance, team, data & memory, spend & system. |

Family tabs render centrally in `ConsoleAppShell` (`FamilyTabStrip`) — sibling
pages need no per-page tab code. Every de-listed surface stays routable; it is
listed in `WORKSPACE_SURFACE_DIRECTORY` (single source of truth, exported from
`ConsoleAppShell.tsx`) and rendered by the Operate hub
(`app/workspace/operate/page.tsx`). New surfaces go into the directory, not
into the primary nav. Beads, Agents, and Connectors are the only three shortcut
exceptions; the four operating-loop entries retain their order.

## Vocabulary canon (enforced)

- **Work = "task"** — banned labels: Issues, My work, Work packages. **Beads**
  is permitted only for the exact `/workspace/beads` task-graph route, including
  its Work-family tab and directory link. It must describe the same task ledger;
  using Beads for another work surface remains banned.
- **Evidence = "receipt"** — banned labels: Results, Verified runs.
- **Automation = "daemon"** — banned labels: Routines ("Daemon runs"),
  Workflows/Flows ("Daemon flows"), Playbooks ("SOPs"), Automations
  ("One-click tasks"), Mission Control ("Guardrails").

The ban applies to user-facing labels (nav, breadcrumbs, tabs, hub links) —
not prose or code identifiers.

## The agent is the navigation

Chat tool receipts deep-link to the surface that owns the result
(`app/lib/tool-surface-links.ts`; behavior test
`scripts/tool-surface-links-behavior.test.mjs`). Governance denials outrank
per-tool mapping and link to `/workspace/governance`.

## Automation is automatic (backend counterparts)

- `src/company_os/daemon_scheduler.rs` — 60s tick fires due schedule-kind
  daemon trigger subscriptions via the shared wake path (actor
  `daemon-scheduler`); watermark `company_trigger_subscriptions.last_fired_at`.
  Disable with `HSM_DAEMON_SCHEDULER=0`.
- Company creation auto-seeds an `owner` agent + first principal token
  (`work_package_api::bootstrap_owner_principal`; token shown once in the
  creation response; batch imports seed the owner only).
- A succeeded/partial sync run refreshes quality checks and analytics signals
  in the same request (`business_data::record_sync_run` → `auto_refresh`).
