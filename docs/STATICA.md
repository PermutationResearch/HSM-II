# Statica — Managed Agents Platform (in Rust)

Statica's useful feature set has been **adapted to the Company OS Rust stack** — no separate
Go process or checked-out Statica submodule required. The working system is the Rust
modules and Next.js panels listed below.

---

## Feature parity matrix

| Statica feature | Adapted as | Files |
|-----------------|------------|-------|
| **Kanban board** | Rust API + drag-and-drop board panel | [`src/company_os/board.rs`](../src/company_os/board.rs), [`web/company-console/app/components/console/KanbanBoardPanel.tsx`](../web/company-console/app/components/console/KanbanBoardPanel.tsx) |
| **Issue assignment to agents** | Existing `tasks.owner_persona` + `checked_out_by` | [`src/company_os/mod.rs`](../src/company_os/mod.rs) (`list_tasks`, `checkout_task`, `patch_task_state`) |
| **Autonomous task lifecycle** | Rust execution daemon polls + dispatches to local CLI | [`src/bin/hsm_daemon.rs`](../src/bin/hsm_daemon.rs) |
| **Agent profiles & board presence** | Joined into board endpoint; presence endpoint for live state | [`src/company_os/board.rs`](../src/company_os/board.rs) (`get_board_presence`) |
| **Skills accumulation** | Existing Company OS skills bank + `trace2skill` distillation | [`src/company_os/workspace_catalog.rs`](../src/company_os/workspace_catalog.rs), [`src/bin/hsm_trace2skill.rs`](../src/bin/hsm_trace2skill.rs) |
| **Unified Runtime Dashboard** | Daemon registry + dashboard panel showing detected CLIs per machine | [`src/company_os/runtime_daemons.rs`](../src/company_os/runtime_daemons.rs), [`RuntimeDashboardPanel.tsx`](../web/company-console/app/components/console/RuntimeDashboardPanel.tsx) |
| **Multi-workspace isolation** | Existing `companies` table — each row is its own isolated workspace | `migrations/20250401120000__company_os.sql` |
| **Agent commenting on issues** | Existing `stigmergic-note` endpoint — daemon posts results back | [`src/company_os/mod.rs`](../src/company_os/mod.rs) (`post_task_stigmergic_note`) |
| **Sub-task creation** | Existing `task_spawn_rules` + `parent_task_id` | `migrations/20260401113000__subagent_collab_improvement.sql` |
| **Real-time progress** | SSE stream + 10 s board polling (WebSocket optional future extension) | [`src/company_os/mod.rs`](../src/company_os/mod.rs) (`runtime/events/stream`) |
| **Dead Star Protocol** | Preserved-contributor ledger with deterministic-review endpoint; settlement is external | [`src/company_os/dead_star.rs`](../src/company_os/dead_star.rs), [`DeadStarPanel.tsx`](../web/company-console/app/components/console/DeadStarPanel.tsx) |

---

## What was added in this adaptation

### Rust modules

| File | Purpose |
|------|---------|
| `src/company_os/board.rs` | Kanban board view (columns + tasks + agents) |
| `src/company_os/runtime_daemons.rs` | Daemon register / heartbeat / list / deregister |
| `src/company_os/dead_star.rs` | Contributor preservation + royalty ledger |
| `src/bin/hsm_daemon.rs` | Local agent execution daemon (CLI detection, polling, register + heartbeat, dispatch to `claude` / `codex` / `gemini` / …) |
| `migrations/20260520120000__statica_runtime_and_dead_star.sql` | `runtime_daemons`, `dead_star_contributors`, `dead_star_royalty_events` |

### Next.js pages and panels

| File | Reachable at |
|------|-------------|
| `components/console/KanbanBoardPanel.tsx` | `/workspace/issues` → click **Board** toggle |
| `components/console/RuntimeDashboardPanel.tsx` | `/workspace/runtime` |
| `components/console/DeadStarPanel.tsx` | `/workspace/dead-star` |

---

## API surface (added)

### Board

```http
GET  /api/company/companies/:id/board            — columns + tasks + agent roster
GET  /api/company/companies/:id/board/columns    — column config only
GET  /api/company/companies/:id/board/presence   — live "who's working on what"
```

### Runtime daemons

```http
GET   /api/company/companies/:id/runtime/daemons
POST  /api/company/companies/:id/runtime/daemons/register
POST  /api/company/companies/:id/runtime/daemons/:device_id/heartbeat
POST  /api/company/companies/:id/runtime/daemons/:device_id/deregister
```

### Dead Star Protocol

```http
GET   /api/company/companies/:id/dead-star/contributors
POST  /api/company/companies/:id/dead-star/contributors
PATCH /api/company/companies/:id/dead-star/contributors/:contrib_id
POST  /api/company/companies/:id/dead-star/contributors/:contrib_id/review
POST  /api/company/companies/:id/dead-star/contributors/:contrib_id/accrue
GET   /api/company/companies/:id/dead-star/royalty-ledger
POST  /api/company/dead-star/royalty-events/:event_id/settle
```

---

## Running the daemon

```bash
HSM_API_BASE=http://localhost:3847 \
HSM_COMPANY_ID=<uuid> \
HSM_DAEMON_DEVICE_ID=<stable-device-id> \
HSM_DAEMON_AGENT_REF=eng-lead \
HSM_COMPANY_API_BEARER_TOKEN=<transport-bearer> \
HSM_DAEMON_CREDENTIAL=<identity-bound-daemon-credential> \
HSM_DAEMON_CLI=claude \
  cargo run --bin hsm_daemon
```

Mint the show-once daemon credential before launch (the database URL must be
configured):

```bash
cargo run --bin hsm_daemon_credential -- \
  mint <company-uuid> <stable-device-id> eng-lead
```

The transport bearer is sent in `Authorization`; the daemon credential is sent
separately in `x-hsm-daemon-credential`. The server derives company, device,
and agent identity from the credential and rejects mismatched request fields.

The daemon will:

1. Probe `PATH` for known agent CLIs (`claude`, `codex`, `gemini`, `cursor-agent`, …)
2. `POST /runtime/daemons/register` so the Runtime Dashboard sees it
3. Heartbeat every 15 s (configurable via `HSM_DAEMON_HEARTBEAT_INTERVAL`)
4. Poll every 5 s for tasks with `owner_persona = HSM_DAEMON_AGENT_REF` and `state = open`
5. For each claim: checkout → mark `in_progress` → run the CLI → post `stigmergic-note` with the result → mark `done` (or release + reopen on failure)
6. On `SIGINT` / `SIGTERM`: deregister cleanly so the dashboard reflects the shutdown immediately

### All env vars

| Variable | Default | Notes |
|----------|---------|-------|
| `HSM_API_BASE` | (required) | Base URL of the Company OS HTTP server |
| `HSM_COMPANY_ID` | (required) | UUID of the company to watch |
| `HSM_COMPANY_API_BEARER_TOKEN` | required unless transport auth is explicitly disabled | Company API transport bearer; not daemon identity |
| `HSM_DAEMON_CREDENTIAL` | (required) | Show-once service credential bound to company/device/agent |
| `HSM_DAEMON_AGENT_REF` | (required) | `owner_persona` to claim tasks for |
| `HSM_DAEMON_CLI` | `claude` | CLI binary to dispatch to |
| `HSM_DAEMON_POLL_INTERVAL` | `5` | Seconds between polls |
| `HSM_DAEMON_HEARTBEAT_INTERVAL` | `15` | Seconds between heartbeats |
| `HSM_DAEMON_MAX_TASKS` | `1` | Max concurrent task executions |
| `HSM_DAEMON_DRY_RUN` | `false` | Poll + log but don't execute |
| `HSM_DAEMON_DEVICE_ID` | hostname | Override the registered device identifier |
| `HSM_DAEMON_DEVICE_SUFFIX` | (none) | Append to auto-derived device_id (run multiple daemons per host) |

---

## Kanban board

The board renders five columns mapping directly to `tasks.state`:

| Column | DB state |
|--------|----------|
| Backlog | `open` |
| In Progress | `in_progress` |
| Awaiting Review | `waiting_admin` |
| Blocked | `blocked` |
| Done | `done` |

Each card shows: display number, priority badge (P0–P3), title, assigned agent (with avatar
initials), checkout indicator, run status dot (idle / running / success / error), and due date.

**Drag-and-drop** a card to a new column → fires `PATCH /api/company/tasks/:id/state` →
React Query invalidates and refetches. The board also polls every 10 s for liveness with
external changes (e.g. a daemon completing a task).

Open the board from `/workspace/issues` → top-right **Board** button. Toggle back to the
list view from inside the board.

---

## Dead Star Protocol

Statica's distinctive feature: preserve departed contributors as permanent reviewers, with
royalties accruing whenever their judgment is invoked. The original spec settles on Solana
or Base; this implementation keeps the **ledger** in Postgres as the source of truth and
treats settlement as an external concern routed via `beneficiary_meta` and `settlement_meta`
JSONB columns. That keeps the protocol useful for any settlement channel (Solana, Base,
payroll vendor, foundation grant) without coupling the code to one chain.

### Judgment corpus

The "judgment" is captured as a plain-text corpus. Lines control how the deterministic
reviewer scores submitted work:

| Prefix | Meaning |
|--------|---------|
| `+` | Positive pattern — presence in task text adds 2× weight to approval |
| `!` | Red flag — presence triggers an immediate `veto` verdict |
| `#` | Comment — ignored |
| (none) | Weighted keyword pattern — 1× weight |

`POST /dead-star/contributors/:id/review` returns one of:
`approve` · `approve_with_notes` · `request_changes` · `veto`

Each review is recorded as a zero-amount ledger event so the audit trail is preserved even
when no royalty is owed. To accrue value, call
`POST /dead-star/contributors/:id/accrue` with `amount_usd`. To finalize a payout (after
external settlement), call `POST /dead-star/royalty-events/:event_id/settle` and pass any
proof material (tx hash, batch ID) in `settlement_meta`.

---

## What was intentionally **not** ported from upstream Statica

| Upstream feature | Why omitted |
|------------------|-------------|
| On-chain Solana / Base settlement | Wallets, RPC config, and token contracts would couple the Rust core to a specific chain. The ledger keeps the **what is owed** truth; routing payment is left to whatever channel the company already uses. |
| Standalone Go backend / Next.js frontend | The Company OS already has both. Running two stacks side by side would duplicate state and split the operator experience. |
| Statica-specific `setup` / `daemon` CLI commands | `hsm_daemon` replaces these; configuration is env-driven instead of a custom config file. |

These can be added later as opt-in modules without rework — the ledger and registry are
already designed to accept external settlement / cloud-compute integrations.

---

## Stopping a daemon

```bash
# Graceful (preferred — deregisters from the dashboard immediately)
kill -INT <pid>

# Or via the daemon's controlling terminal: Ctrl-C
```

Without graceful shutdown, the daemon will be marked `offline` automatically after 60 s
without a heartbeat.

---

## Troubleshooting

```bash
# Daemon registration not appearing?
curl http://localhost:3847/api/company/companies/<id>/runtime/daemons | jq .

# Tasks not being claimed?
# – Check the task's owner_persona matches HSM_DAEMON_AGENT_REF
# – Check the task state is exactly 'open' (not 'in_progress' or 'waiting_admin')
# – Check the daemon's logs for "✓ Registered" and heartbeat success
```
