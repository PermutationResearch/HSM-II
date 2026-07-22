# hsm-agent-core Gate 2 Architecture Review

Date: 2026-07-22

Bead: `hsm-th1.3`

Reviewer: independent architecture-review agent (read-only scope)

Verdict: **APPROVE — no blocking findings**

## Reviewed boundary

- `crates/hsm-agent-core/`
- `crates/hsm-agent-transport/` as the first executor consumer
- `docs/company-os/AUTHORITATIVE_RUNTIME_INVENTORY.md`
- `scripts/runtime-inventory-contract.mjs`
- Gate 2 acceptance criteria

## Evidence

- The kernel owns explicit cancellation through `Turn::cancel`,
  `TurnCancellation`, `AgentError::Cancelled`, and the executor capability.
- The driver rejects a pre-cancelled queued turn before constructing or
  polling executor work and uses cancellation-first biased selection for an
  active race.
- The anti-vacuous lifecycle test proves active and queued cancellation, zero
  executor polls for the cancelled queued turn, and successful driver reuse.
- The public surface is frozen to thirteen documented types.
- Events retain a typed, versioned envelope and pinned wire names without
  concrete tool or provider types.
- The dependency contract permits only `serde`, `serde_json`, `thiserror`, and
  Tokio lifecycle primitives and scans for forbidden product, persistence,
  provider, HTTP, and concrete-tool coupling.
- The authoritative inventory makes the extracted kernel the sole canonical
  lifecycle owner; every other loop is an adapter, migration-only, research,
  or retirement path.

## Reviewer verification

- `hsm-agent-core`: 14/14 unit tests and 1/1 doctest passed.
- `hsm-agent-transport`: 4/4 unit and 8/8 integration tests passed.
- Runtime inventory/dependency contract passed.
- `git diff --check` passed.
- No scoped Company OS, Postgres, tenancy, Console, provider implementation,
  memory store, governance, or concrete tool-registry leakage was found.

## Non-blocking follow-ups

- Gate 5 may add a stable event-side cancellation code if stream-only
  consumers must distinguish cancellation from other `run.failed` outcomes.
- Repository-wide `br lint` still has seven unrelated legacy Bead-template
  warnings; they do not affect this architecture verdict.
