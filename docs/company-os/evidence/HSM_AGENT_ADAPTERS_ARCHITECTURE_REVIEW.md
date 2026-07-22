# HSM Agent Adapters — Independent Architecture Review

Bead: `hsm-th1.4`

Reviewed HEAD: `5f45792`

Final verdict: **APPROVE — no blocking findings**

## Review history

The review rejected two earlier revisions before approval:

1. `d88104a` matched completed/in-flight effects by authority, effect ID, and
   input digest but did not require the exact session/turn scope and action.
   That could replay evidence across a changed operation.
2. `e8e593b` fixed exact scope/action matching but the execution fake still
   trusted caller-constructed matching receipts/leases and a caller-supplied
   digest. Forged evidence, payload substitution, and double dispatch were not
   mechanically excluded.

Both blockers are repaired in `5f45792`.

## Approved evidence

- The facade re-exports the existing canonical provider
  `Service<ProviderAttempt>`, tool `Tool`/`Tools`, context `CompactionGate`, and
  kernel `TurnExecutor` seams. It defines no parallel provider, tool, context,
  or turn trait.
- Memory, persistence, governance, and execution contracts are outside
  `hsm-agent-core` and carry opaque authority/session/turn scope.
- Effect replay requires exact full scope, action, and canonical input digest.
  Authority keys isolate identities; an issued lease transitions atomically
  from `Claimed` to single-use `Dispatched`; only a dispatched lease settles;
  completed exact claims replay; ambiguous or conflicting claims reconcile.
- Governance sees the exact typed input and its canonical SHA-256 binding.
  Execution verifies the issued receipt and lease against shared authority
  ledgers, exact lease generation, payload digest, and unused dispatch state.
  Forged, substituted, unbound, mismatched, or consumed evidence fails before
  call recording.
- The inventory contract proves the facade has exactly four inward workspace
  dependencies, four adapter-owned public traits, and no scanned concrete
  product/provider/store coupling. Gate 3 docs explicitly defer caller
  convergence and terminal parity to Gate 4.

## Verification observed by the reviewer

- `hsm-agent-adapters`: 14/14 contract tests
- Focused Clippy with `-D warnings`: passed
- Runtime inventory/dependency contract: passed with 51 rows / 8 categories
- `git diff --check`: passed

## Non-blocking follow-ups

- Add interoperable cross-language canonical-digest golden vectors before
  Gate 4 bindings depend on the encoding.
- Consider an input-predicate option in `FakeGovernance` for richer policy
  composition tests; current tests prove argument binding and action policy.
