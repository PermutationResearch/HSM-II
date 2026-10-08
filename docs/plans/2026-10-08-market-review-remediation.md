# Market review remediation — 8 October 2026

This change repairs reviewed command execution, database-target validation,
principal reads, gateway settlement, Radar persistence/authentication, SDK
transport/lifecycle, Console input/security boundaries, Hermes authentication,
sandbox cancellation and supporting diagnostic utilities. It does not clear a
market launch. Unrelated shared-session changes remain outside this commit.

The nested SDK commit is `3d764be`: transport deadlines, principal headers and
single-attempt chat mutations, with unrelated context API work preserved unstaged.

## Verification evidence

In the complete shared checkout before commit selection:

- Console: 533 tests passed, 16 opt-in live tests skipped; lint, TypeScript and
  production build passed. These results include preexisting shared edits and
  are not certification of the isolated selected commit.
- Rust default library check passed. Final `check --lib --tests` stopped with
  exit 75 at the disk safety floor: 773,316 KiB free versus 1,572,864 KiB required.
  Full routed Rust tests were not executed.
- Command runner: 22 active tests passed; core database-target tests: 6 passed.
- Disposable PostgreSQL migration replay and gateway SQL schema fixture passed.
- Radar real-module isolated harnesses passed; full scanner build remains
  unverified because the pinned Meteora dependency was unavailable offline.
- Hermes Python security/HTTP tests: 8 passed; Rust bridge: 5 passed.
- Sandbox fail-closed/cancellation tests: 5 passed.

Against the isolated selected index contents:

- SDK TypeScript build passed; 5 transport tests and 1 Python principal-header
  test passed. Nested staged secrets scan and diff whitespace check passed.
- Console security/parser/inventory regressions: 12 passed.
- Gateway transports: 26 passed.
- Architecture extraction/plugin-ring and capability graph contracts passed.
  Generated measurements and capability provenance were rebuilt from selected
  index contents, rather than projecting unrelated working-tree changes.
- Applicable local staged hooks passed; YAML/TOML hooks skipped without matching
  files. SDK has no installed commit hooks; root wrapper checked its Python files.
- Shared-tree doctor: zero fatal conditions, zero warnings.

## Integration and release limits

The selected tree's authorization inventory is not green. Its new scanner reports
7 classification errors and 1 undiscovered locking helper: configured helper
sites (`admit_tx_with_scope`, human approval admission, workflow-frame scoped
writes, trace human-approval admission) depend on other sessions' unstaged work.
The existing scanner also fails on that selected tree (8 classification errors
and 1 undiscovered helper, including false surface-helper detections repaired by
this change). The isolated inventory suite consequently has 30 failures; this is
not reported as passing. Integrate and verify the separately owned helper changes
before treating this as an independently green release candidate. No guard,
classification or hook was weakened to conceal the failures.

Live providers, authenticated workflows, independently approved restore/PITR,
shared-hosting isolation, production SLOs, billing, signed/notarized distribution,
update and soak proofs remain unverified. The tenant inventory has 481 scoped
tables: 214 enforced, 264 structural-only and 3 derived. Release provenance still
requires a clean reviewed candidate; the shared checkout remains dirty.
