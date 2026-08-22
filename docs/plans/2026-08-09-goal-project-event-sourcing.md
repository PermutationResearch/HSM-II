# Goal and project immutable aggregates

Status: implemented on 2026-08-09.

The `goals` and `projects` tables remain operational read projections. Their mutable business
state is now reconstructed from append-only event ledgers:

- `company_goal_events` stores title, description, status, hierarchy, ordering, and Paperclip
  snapshot fields.
- `company_project_events` stores title, description, status, ordering, hierarchy, and kind.
- Existing rows receive explicit `*.baseline.v1` events at the migration boundary.
- Inserts, business-field updates, and ordinary deletes append baseline, transition, or tombstone
  events. Company erasure remains the physical-retention boundary.
- Aggregate IDs and tenant ownership are immutable after creation.
- Replay functions and projection-drift reports provide deterministic readback and fail-closed
  predecessor/version checks.

The follow-up provenance migration adds nullable causation/correlation IDs for historical
compatibility, tenant-scoped idempotency keys for retries, and an append-only schema registry for
the four immutable task/goal/project event families. New writers can set transaction-local
`hsm.event_causation_id`, `hsm.event_correlation_id`, and `hsm.event_idempotency_key` until typed
command envelopes reach every route.

This is still a deliberately bounded hybrid system: the named Company OS aggregates now have
append-only history while their hot rows remain disposable projections. The later migration wave
extends the same contract to company-agent/org rows, DRI assignments, squads and memberships,
memory entries/edges, company configuration, run lifecycle, task-run snapshots, wait conditions,
workflow frames, run forks/intents, active-model adoption, tool execution, scheduler/liveness, and
review annotations. Projection timestamps remain operational metadata and are intentionally not part
of business snapshots. Coordination membership, connector/routine/policy state, and unrelated task
fields remain explicitly outside this boundary until their own complete contracts are approved.

Focused verification:

```text
RUSTC_WRAPPER= SQLX_OFFLINE=true cargo test --test goal_project_event_sourcing --no-run
DATABASE_URL=<isolated-postgres> target/debug/deps/goal_project_event_sourcing-* --test-threads=1
```

The isolated PostgreSQL run completed 4/4 tests, including provenance capture, duplicate retry
rollback, replay, drift, append-only protection, and tombstones.
