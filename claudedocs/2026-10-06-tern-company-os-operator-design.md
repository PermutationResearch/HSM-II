# Company OS in Tern: operator design review

2026-10-06. Status: proposal, nothing here is implemented yet. Inputs: a read-only
inventory of Tern 0.5.0 (`tern plugin types` API definition, `tern --help`,
docs.stencil.so/tern), the Company OS docs/CLI/MCP/console/desktop surfaces, the
Beads ledger (`br`, `bv`, governance scripts), and the verification of the two
Codex Tern sessions (2026-10-04/05).

## Verdict on what exists

The current plugin (`integrations/tern-companyos/`) is a launcher plus a
readiness card: 8 palette actions, one read-only "cockpit" block (`companyos
status`, `br stats`, `br ready` top 5, manual refresh), and `companyos chat`
opening the governed OMP TUI in a tab. It covers one of the operator's daily
jobs (talking to agents), and that one has never completed a governed turn
with a settled receipt. Nothing serves "what needs my decision", "what are my
agents doing", receipts, or real project management. The AgentChat status-bar
chip was deleted, not fixed.

## Principles

1. **Cockpit, not a second control plane.** Tern reads state and *launches*
   governed actions. It never decides, approves, claims, or closes anything
   itself. Every mutation runs as the existing governed command in a visible
   pane, where the human reads the server-rendered proposal and types the
   confirmation (`companyos approval decide`, `node scripts/br-governed.mjs`,
   `python -m velora_mailops approval-decide`).
2. **The plugin is trusted code, so keep it thin.** Tern has no sandbox for
   plugins: they run with the user's full file, process and network rights.
   The plugin must hold no tokens. Read through the `companyos` CLI (which owns
   the 0600 refresh envelope), not `tern.fetch` with a bearer token. Never
   write credentials to `tern.kv`.
3. **Agent content is untrusted.** Anything an agent publishes (TSP surfaces,
   run output) renders as agent content. Approve/execute controls come only
   from server readback, never from an agent-published node or label.
4. **"Needs you" first.** The operator's scarcest resource is attention. The
   first thing Tern shows is the short list of decisions only the human can
   make.
5. **One number, one source.** Beads tools disagree today (blocked 31/39/27;
   ready 54/75). Each count names its source, and one ranker is canonical.
6. **Never block the terminal.** Status formatters are pure and read a cache;
   all IO happens in timers/process callbacks. (The 4 ms budget disabled the
   last attempt.)
7. **Honest receipts.** A chat turn shows "receipt settled" only when the host
   returned one; otherwise it says "unsettled" or "not an accountable run".

## Operator jobs → Tern surface

| Job (frequency, risk) | Tern surface | Governed action path |
|---|---|---|
| Decide what needs me (daily, human-only) | **Inbox block** + status count | Opens pane: `companyos approval show <id>` → `approval decide` (human types) |
| Talk to / steer agents (daily, gated) | `companyos chat` tab (exists) | Server-governed run; receipt shown on exit via `command_finished` hook |
| See what agents are doing (daily, read) | **Runs block**; `companyos events <run> --follow` pane | `companyos run pause/resume --confirm` in pane |
| Project management (daily) | **Work block** (Beads) | Guided `br-governed.mjs` claim/comment/close; gates run before close |
| Review evidence (daily–weekly, read) | Receipt detail in Runs block; lens on `companyos receipt show` | `companyos receipt verify` |
| Obligations & deadlines (daily brief) | Inbox section + daily brief | Close only with evidence (existing skill rule) |
| Email ops (daily, approval-only) | Inbox section (counts + oldest waiting) | MailOps `approval-decide` in a pane |
| Incidents / kill switch (rare, critical) | Palette "Pause all agents" + status tone | `companyos run pause --confirm`; see gap G6 |
| Spend (weekly) | Status segment tone + brief line | read-only |
| Funding, sales/CRM (weekly) | Daily brief lines; link out | Existing propose → human approve → executor |
| Traces waterfall, dependency graph, passport, credentials, email bodies/PDFs, policy editing | **Link out** to Console/desktop | GUI is the right tool |

## The surfaces

### Status segment (always visible)
`● Acme · 3 need you · 2 running`, tone red/amber/green from health and
overdue items; click opens the Inbox block. Implementation: a window-half
`tern.timer` runs `companyos status --json` (and the inbox count) via
`tern.process.run` callbacks, writes `tern.kv`, calls `tern.chrome.refresh()`;
the `tern.chrome.status` formatter only reads kv. Needs a prototype to confirm
window-half timers survive without an open block (blocks do not run unless
open).

### Inbox block ("Needs you")
Sections, each sorted by age/risk, each item with one primary key action:
- Pending approvals (server-rendered summary + digest; `enter` opens the decide pane).
- Tasks and beads waiting on the human (owner = operator, `OPERATOR` beads, `requires_human` tasks).
- Obligations due or at risk (from `obligations_brief`).
- Mail cases awaiting a decision (count + oldest).
- Unsettled or failed runs (e.g. the two runs stuck in `running`).
Empty state says "Nothing needs you" and when it last checked.

### Work block (Beads)
- Tabs: **Next** (canonical ranker: `br scheduler --json`; show score evidence on demand), **Mine**, **Needs human**, **In progress**, **Blocked** (`br blocked`), **Stalled** (coordinate.py idle-hours heuristic), **Epics** (`br epic status` progress bars).
- Row: short id, title, P-badge, assignee/owner, age, unblocks-N. `enter` shows `br show` (acceptance criteria, deps, comments).
- Actions open a prefilled pane, never run silently: `c` claim (`br-governed.mjs update <id> --claim --actor <me>`), `m` comment, `x` close → runs `beads-verification-gates.mjs record` for the bead's required gates first, then `br-governed.mjs close <id> --reason …`.
- `g` opens the graph in bv / the tldraw map (GUI job).
- Counts carry their source label; ignore `br` stderr (`RUST_LOG=error`).

### Runs block
Running and recent runs (`companyos ps --json`): agent, task, state, age, spend. `enter` → run story (`what`/`why`); `f` follow in a pane; `r` receipt + verify; `p` pause (confirm in pane). Delegated children show their log reference (run + high-water seq) from the durable child-log work.

### Lenses (cheap wins)
Manifest lenses for `companyos ps|approvals|receipt show` and `br ready|list` turn their JSON/text output into native tables in place, raw output still available.

### Daily brief
On first window of the day (or a Carly scheduled task): obligations due, new funding matches, mail queue, stalled beads, spend vs budget, failed runs. Read-only text with links into the blocks.

## Gaps that need Company OS changes, not Tern code

- **G1 Receipt settlement unproven (P0).** No governed chat turn has settled a receipt; the `run_capability_evidence.rs` fix is uncompiled and the running `hsm_console` predates it. Everything else is decoration until this works.
- **G2 No unified "needs you" read.** Approvals, human-required tasks/beads, obligations and mail decisions live in four CLIs/MCPs. Add one read endpoint + `companyos inbox --json` so Tern (and Console/desktop) render the same list.
- **G3 Domain ops lack `companyos` verbs.** MailOps, obligations, funding and sales have no `companyos` subcommand; Tern would otherwise shell out to three tools with different auth.
- **G4 Beads PM signal quality.** Pick `br scheduler` as the canonical ranker and label bv/flywheel as advisory; add a needs-human filter; fix stale-claim detection (16 claims reported neither fresh nor stale while some are idle for weeks; comments reset `updated_at`); assign or label the 86 unassigned / 97 unlabeled beads.
- **G5 One binary.** The plugin uses both `~/.local/bin/companyos` and the checkout's `scripts/company-os`; it ignores `HSM_COMPANY_OS_REPO`; `terminal-chat-client.ts` hardcodes `127.0.0.1:3847`. One resolved binary and one configured API base.
- **G6 Kill switch.** Global safe mode refuses new mutations, but the worker kill switch is env-only and nothing interrupts in-flight LLM runs (AUTHORITY_AND_AGENT_GOVERNANCE_REVIEW_2026-09-15 B6). A Tern "pause everything" is only honest once this exists.

## What Tern must not do

- Use `cx.agents.start` (or any non-`companyos chat` launch) for Company OS work: it would create ungoverned agent runs.
- Render approve/close buttons that act directly, or that come from agent-published surfaces.
- Store tokens in `tern.kv`, plugin files, env injected by the spawn filter, or toasts.
- Do IO in chrome formatters or `available()` checks.

## Order of work

1. **Make what exists honest.** G1 (compile + test the receipt fix, controlled `hsm_console` restart, one settled turn), clear the two stuck runs, G5, fix the README contradictions, rebuild the status segment as a cached pure formatter.
2. **Inbox + Work blocks** with guided governed actions, plus lenses. Inbox starts with approvals + human-required beads/tasks (available today) and grows as G2 lands.
3. **Runs block** + `command_finished` receipt toast + daily brief.
4. **Domain ops** (mail, obligations, funding, sales) in the Inbox once G2/G3 exist.

## Open questions for the owner

- Is Tern the primary daily surface, or a terminal companion to the desktop app? (Changes how much to build in Tern vs link out.)
- Who is "the operator" in Beads terms (`cno`)? Needed for Mine / Needs-human filters.
- Should the closed-beta Tern API be a dependency for core operator flows, or stay an optional add-on?
