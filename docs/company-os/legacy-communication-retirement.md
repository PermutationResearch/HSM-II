# Legacy Communication Retirement (CommunicationHub / RooDB)

Status: **retired as a Company OS coordination surface** — retained only as an
isolated visual/simulation compatibility boundary.

Bead: `hsm-legacy-agent-communication-retirement-and`
Supersedes it as Company OS authority: `hsm-agent-coordination-channel-hsn`
(the durable Postgres agent channel).

## What was retired

The in-memory `CommunicationHub` (`src/communication/mod.rs`) and the
best-effort RooDB message insert were previously reachable as ambient
"coordination". They are no longer a Company OS transport:

- No company / task / run / attempt / principal / Bead identity flows through
  them. `CommunicationHub`'s `AgentId` is a simulation-local number.
- They cannot issue governance receipts, mutate Company OS state, or provide
  delivery / acknowledgement authority.
- Company OS coordination persistence, receipts, delivery cursors, and
  acknowledgements live exclusively on the durable Postgres agent channel
  (`src/company_os/agent_channel.rs`).

## Current isolation boundary

The legacy hub survives **only** for the visual/simulation binary, under
explicit, unambiguous naming so no path can mistake it for Company OS
coordination:

- Simulator dispatch: `send_legacy_simulation_message`
  (`src/main.rs`).
- Storage accessors: `insert_legacy_simulation_message` /
  `fetch_legacy_simulation_messages` (`src/database.rs`).
- HTTP surface: `GET /api/legacy-simulation/messages` (the former ambiguous
  `/api/messages` route is removed).
- Module doc (`src/communication/mod.rs`) states the simulation-only contract.

### Enforcing regressions

Two source regressions in
`src/communication/mod.rs::legacy_compatibility_boundary_tests` fail the build
if the boundary is breached:

- `company_os_and_agent_chat_do_not_route_through_legacy_communication` —
  asserts the Company OS surfaces (`http_api`, `http_worker`, `http_tasks`,
  `agent_channel`, `hsm_console`) and AgentChat (`agent-chat-server.ts`,
  `agent-chat-stream-server.ts`) never reference `CommunicationHub`, the
  `*_legacy_simulation_message` accessors, or the legacy route.
- `simulator_names_its_only_message_route_as_legacy` — asserts the simulator's
  only message route is the explicit legacy-simulation one and the old
  `/api/messages` route is gone.

## Removal condition (explicit)

The legacy simulation path is **deleted when the visual/simulation binary
(the `src/main.rs` simulator and `src/bin/hypergraphd.rs`) no longer depends on
it** — i.e., when that binary is retired, or its visualization is migrated onto
the durable agent channel or another supported surface. There is no separate
Company OS consumer to migrate; the boundary regressions already prove that.

Until that trigger:

- The path stays **frozen and simulation-only**. No new caller, identity,
  receipt, delivery/ack semantics, or Company OS route may be added to it.
- The boundary is **re-audited each major release** by running the two
  regressions above; if the simulator has by then dropped its dependency, the
  module and its RooDB accessors are removed in that release.

This is a condition, not a calendar date, because the hub's only remaining
consumer is the simulator, so its removal correctly follows the simulator's
lifecycle rather than an arbitrary deadline.

## Operational / migration notes

- No data migration is required: legacy simulation messages carry no Company OS
  identity and are never promoted into Company OS state, so there is nothing to
  backfill into the durable channel.
- Operators integrating agent coordination must use the durable agent channel
  API, never the legacy hub. See `hsm-agent-coordination-channel-hsn` and
  `src/company_os/agent_channel.rs`.
- Verification for this retirement: `cargo test -p hyper-stigmergy --lib
  communication::legacy_compatibility_boundary_tests`, plus `cargo check`,
  `bash scripts/agent-red-squigglies.sh`, `br lint`, and the dependency-cycle
  proof.
