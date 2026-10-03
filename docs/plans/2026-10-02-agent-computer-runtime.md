# Agent computer runtime: per-bot workspace, terminal, browser, and tools

Status: runtime wiring implemented; database-backed end-to-end verification
remains outstanding. Worker dispatch now acquires and
activates a durable lease before starting the worker, attaches a stable bot-owned
workspace, lease-scoped Docker shell, and per-run browser, installs a trusted
task-local identity, and reconciles resources at terminal settlement and by a
startup supervisor. Executor grants and safe Console status are wired through
the lease. This does not claim a live Kitesurf or Executor connection.

The lease identity is `(company_id, company_agent_id, task_id, run_id,
dispatch_generation, lease_id)`. A bot has one live lease at a time because its
durable workspace is reused across sequential runs; the database fences
concurrent leases for that bot. Native worker reclaim may reuse `run_id`, so
lease rows are unique by run generation.

### Implementation and verification status

- `http_worker.rs` acquires and activates the lease before dispatch; all worker
  tool registry calls check the active lease context. Bash additionally checks
  that its workspace root matches the lease and runs only through the isolated
  Docker shell provider.
- `workspace_lease.rs` provisions a durable root keyed by company and bot.
  Concurrent workspace tests cover two bots writing independently, rejecting
  foreign paths, and retaining the other bot's data after one scope exits.
- `browser_tools.rs` supports authenticated Cloudflare Kitesurf CDP sessions,
  per-lease session binding, bounded calls, fail-closed unsupported capability
  checks, and cleanup that treats a missing ephemeral socket after host restart
  as already closed. It does not claim a remote Cloudflare delete API.
- Executor discovery, describe, and calls receive a short-lived signed lease
  assertion across the HTTP boundary. Discovery is filtered to exact lease
  grants, and dispatch rechecks the active lease and grant. Grant names and
  cleanup state appear in the Console agent Computer panel; provider handles
  are never projected.
- A supervised reconciler handles cleanup-pending leases and stale generations
  after restart. Cleanup failures stay pending with a reason for retry.
- A library `cargo check` passed during development. Focused Rust unit tests
  have not completed; the root test binary compile was interrupted. No live
  database migration, Kitesurf session, or Executor call was exercised.

## Goal

Give each Company OS bot a separately owned, inspectable computer environment:

- a durable bot workspace with isolated writable state;
- a governed terminal attached only to that workspace;
- a browser session assigned to that bot/run, using Cloudflare Kitesurf on
  Workers where compatible;
- a bot-specific allowed-tool set backed by Executor, with Company OS retaining
  identity, approval, effect admission, and receipts.

The resource owner is a stable `(company_id, agent_id)` bot identity. Every
active lease additionally binds one task/run generation. A task/run may not
reuse another bot's lease, even within the same company. Child bots get a
separate workspace and tool ceiling; they do not inherit desktop or browser
session IDs from their parent.

## What already exists

- `bash` runs Company OS commands in a disposable Docker copy, with source
  mounted read-only; governed file tools own edits and publication.
- Company workspace file APIs and agent directories provide durable company
  files. TTSR subagents can receive a broker-managed copy-on-write VCS workspace
  through `workspace_lease`.
- Browserbase tools create/reuse explicit browser `session_id`s. BaseLayer has
  a browser-session provider contract and `baselayer_browser_session` tool.
- Company OS has an Executor MCP bridge for `tools/list`, optional tool-catalog
  sync, `tools/call`, connection handoff, and redacted connection projections.

These are separate seams today. The database-backed run capability and tool
admission remain the authority; a provider session or catalog entry alone does
not grant a bot access.

## Gaps this plan closes

1. No single durable lease binds bot identity, run generation, workspace,
   terminal, browser session, and cleanup disposition.
2. Existing workspace and browser lifecycle proofs do not establish a complete
   per-company/per-run computer lifecycle. The Hermes parity ledger explicitly
   records the missing browser lifecycle E2E.
3. The Browserbase client is not a Cloudflare Browser Run client. Kitesurf's
   CDP endpoint and stateless task model need a provider adapter and explicit
   compatibility/fallback handling.
4. Executor tools are synced at company scope. A company catalog is a discovery
   pool, not a per-bot grant. Each run needs an admitted, bot-specific tool
   ceiling before dispatch.

## Resource and lifecycle contract

Add a canonical worker-environment lease record keyed by company, bot, and run
generation. The record should contain only provider-neutral resource identity
and state:

- `company_id`, `agent_id`, `task_id`, `run_id`, and dispatch generation;
- lease ID, state, creation/expiry timestamps, heartbeat, and terminal reason;
- workspace provider + opaque workspace handle + immutable source revision;
- terminal provider + opaque terminal handle;
- browser provider + opaque session handle + browser capability profile;
- the digest of the bot's admitted tool allowlist and policy revision.

Provider credentials stay in environment/vault/provider storage. Never place
Cloudflare API tokens, Executor credentials, cookies, or terminal secrets in the
lease row, prompts, tool output, or browser artifacts.

Acquisition permits exactly one dispatcher to insert a lease for a run
generation. A duplicate acquisition is refused so it cannot provision or clean
up the first dispatcher's resources.
Acquire must fail closed if another active lease owns that identity or if the
current run capability lacks the required workspace, shell, browser, or tool
permissions. Terminal settlement first fences further calls, then releases
provider resources, and records cleanup success/failure. A failed cleanup is a
visible nonterminal reconciliation item, not a silently successful release.

## Provider choices

### Workspace and terminal

Use the existing company workspace/VCS broker as the immutable source. Materialize
a bot-owned writable copy-on-write workspace for the lease. Run shell commands
inside the existing isolated command runner with that leased workspace as its
only writable mount. Keep publication separate and use the existing governed
workspace-write/effect path. The current disposable shell is a useful execution
primitive, but its scratch files disappear at cleanup; the leased workspace is
the durable per-bot filesystem.

### Browser

Implement Cloudflare Browser Run as an explicit browser provider. Kitesurf is
selected with `browser=kitesurf` on the CDP/MCP endpoint and should be created
for one lease/run. Keep its Browser Run token server-side. Refuse requests that
ask Kitesurf for long-lived authenticated state, video, WebGL, or bot-challenge
handshakes; route those only to a separately configured compatible Chromium
provider. Do not imply that the Kitesurf page session is the bot's terminal or
filesystem.

### Integrations

Continue using the Executor MCP bridge for provider transport and OAuth. Import
the discovered catalog as company-level metadata, then intersect it with the
run capability's bot-specific allowlist before exposing tools to that bot.
Mutation-capable calls continue through Company OS effect admission, approval,
idempotency, and settlement. “Thousands of tools” is a possible ecosystem
reach, not a verified bundled catalog size or an access grant.

## Delivery sequence

1. **Lease contract and storage:** add the typed environment-lease record,
   migration, state transitions, owner checks, and stable receipts.
2. **Workspace + terminal binding:** provision/finalize bot workspaces and bind
   command execution to the exact lease; demonstrate that parallel bots cannot
   read/write each other's scratch or durable files.
3. **Kitesurf provider:** add Browser Run acquisition, bounded CDP/MCP calls,
   explicit session-to-lease binding, close/reconcile, and documented fallback.
4. **Executor bot grants:** project company Executor connections through a
   capability-filtered bot tool set; reject a tool outside the signed grant.
5. **Console and proof:** show each bot's workspace, terminal availability,
   browser status, granted integrations, and cleanup state. Add an end-to-end
   run proving two bots stay isolated under concurrency and after one fails.

## Acceptance criteria

- Two concurrent bots under one company receive different writable workspace,
  terminal, and browser lease identities.
- Every tool call is checked against the exact company, bot, run generation,
  and active lease; guessed or cross-bot handles are refused.
- A terminal run can edit only its leased workspace. Publication is separately
  admitted and evidenced.
- Kitesurf browser calls use an explicit per-run session and close/reconcile at
  terminal settlement. Unsupported persistence requirements fail closed or use
  a configured Chromium provider.
- A bot sees only its allowlisted Executor tools. An admitted mutating call has
  the normal Company OS approval and settlement evidence.
- Restart, timeout, cancellation, and provider cleanup failure remain visible
  and reconcilable; no lease is reported released without evidence.

## Source references

- `docs/company-os/connectors-sessions-and-triggers.md`
- `docs/company-os/INTEGRATIONS_DISCOVERY.md`
- `docs/company-os/PLUGIN_RING.md`
- `docs/company-os/DESKTOP_COMPUTER_CONTROL.md`
- `src/tools/browser_tools.rs`
- `src/tools/shell_tools.rs`
- `src/company_os/workspace_lease.rs`
- `src/company_os/executor_bridge.rs`
- `config/hermes-hsm-parity.v1.json`
- Cloudflare: <https://developers.cloudflare.com/browser-run/kitesurf/> and
  <https://developers.cloudflare.com/browser-run/cdp/>
- Executor: <https://executor.sh/docs> and
  <https://executor.sh/docs/concepts/integrations>
