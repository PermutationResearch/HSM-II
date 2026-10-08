# Local integration and market review — 8 October 2026

Scope: Claude and Codex work dated 7–8 October in America/Toronto, local branches,
recent chat records, the shared dirty checkout, SDK and desktop repositories.
This is an integration record, not market-launch approval.

## Root integration

The candidate started at local main `6f7645704`. All 16 recent non-merge root
commits absent from that main were reviewed and accounted for in ancestry:
`6ddbb4443`, `45cc2ebec`, `cb55bd715`, `feb9a9299`, `aab260304`, `9449c9569`,
`f6e1375ac`, `1de1c8dd3`, `8075b5676`, `cb45c5927`, `2f7930cd6`, `4a2bef125`,
`4477a8025`, `52760af9f`, `1f1b3d84e`, `3c4c0d449`.

Merged behavior includes review/security repairs, Beads blocker explanations,
bounded world grants and undo, durable conversation memory, host proof, Allow-only
execution admission, runtime-role grant issuance, and serialized compilation.
Two branches were recorded with the ours strategy after semantic review:
existing delegated-log tools already implement bounded event ranges and
high-water reporting; the older proposal-only steward implementation is
superseded by newer human-issued bounded world grants. No newer implementation
was replaced by those older branch snapshots.

Additional reviewed work includes the six staged UX files from the separate UX
checkout and the SDK's previously dirty typed resolve-context clients. SDK local
commit `a42b737` is pinned and preserved in the original SDK's object database.
Original shared checkouts and their unrelated dirty files were preserved.

Merge repairs preserve bounded legacy history APIs, newer UI surfaces, live human
authority checks, and build watchdog/zero-test behavior. Host-proof time skew now
uses overflow-safe abs_diff. Authorization inventory follows the actual SQL
issuer authority rather than requiring locks in runtime-role handlers that lack
UPDATE privileges. Regression checks must reject removed issuer locks/authority.

Two obsolete migration copies were byte-compared with their canonical versions
before deletion. Unique-version checks pass. Fresh-schema grant SQL tests passed;
existing database migration-ledger reconciliation and full upgrade proof remain
required. No operational migrations were applied by this integration.

## Verification in this session

| Check | Outcome |
|---|---|
| Console tests | 692 passed; 16 opt-in tests skipped; 0 failed |
| Console TypeScript | passed |
| Console lint | passed, 3 warnings |
| Console production build | compilation passed; interrupted during Next TypeScript step at <500 MiB free; incomplete |
| Host-proof extreme timestamp regression | added but not executed; separate build stopped to avoid concurrent compilation |
| Root Rust library check | stopped with exit 75: 1,316,968 KiB free below 1,572,864 KiB floor; incomplete |
| MCP tests/build/typecheck | 256 tests passed; build and typecheck passed |
| Pi Durable tests/typecheck | 83 tests in actual worker passed; typecheck passed |
| Gateway transport tests | 26 passed |
| Root JavaScript SDK tests | 11 passed |
| SDK resolve-context feature | TypeScript build, 8 JS tests, 4 Python tests, 46-operation contract passed; new client regressions proved red/green |
| Focused root architecture/distribution/gateway/SDK batch | 46 passed |
| World-grant adversarial SQL | passed in owned disposable Postgres cluster |
| Mutation authorization | 38 tests passed; 547 routes, 0 unexplained gaps, 0 held central guards; issuer regressions proved red/green |
| SQL bind arity | 8,979 decidable sites passed; undecidable dynamic sites reported |
| Build queue and mocked Cargo contracts | passed; no production compilation claimed |
| Canonical release spine | 3 passed with the existing desktop source available |
| Dependency boundaries | passed after reviewing launcher forwarding changes and updating its frozen fingerprint |
| Agent red squigglies | passed after initializing the SDK |
| Shared-tree doctor | 0 fatal, 0 warning |
| Operational run ledger | run_ledger_drift_count=0 |
| Terminal settlement report | gate-class checks passed; research snapshot disagreement=2; triage status/finished mismatch=1; triage missing non-success reason=123 |
| Browser smoke | unavailable; localhost:3050 refused connection |

Initial failures (including missing dependencies, sandbox loopback denial,
classification mismatches and formatter failures) were not treated as passes.
Final applicable staged hooks passed for committed integration slices: merge
markers, case conflicts, large files, JSON, Ruff, ShellCheck, gitleaks, Rustfmt and
console oxlint. YAML/TOML were skipped without matching files; other hooks were
skipped only in slices without matching files. Nested SDK Git hooks are absent;
applicable root checks and its explicit SDK tests ran.

Pre-push checks passed on the integration history and diff before the final SDK
pin/scanner report commit: hooks, history secrets scan, console TypeScript and both
touched TypeScript service checks. Nothing was pushed or deployed.

Console dependency patches: Next 16.3.8, sharp 0.35.5, source-map-js 1.2.2.
Console audit has no critical findings but retains 7 Tailwind toolchain findings
(5 high, 2 moderate). Pi dependency patch has zero audit vulnerabilities.

## Local publication

Local root and desktop main publication uses compare-and-swap
fast-forward from their recorded ancestors. The integrated SDK commit is locally
available in both SDK object databases. No remote push, merge or deployment was
performed. The original shared checkouts keep their existing branches and dirty
files; the clean main checkout is under `/private/tmp/hsm-market-integration-20261008`.

## Market blockers

A launch claim remains blocked by incomplete Rust and production-build checks,
unavailable authenticated browser/live-provider smoke, residual console tooling
advisories, full upgrade proof, and separately versioned desktop evidence.
Release maturity, fixed-budget evaluation, paired voice-runtime and customer
lighthouse artifacts are required and were not supplied. No placeholder evidence
or weakened release guard was used.

The shared root snapshot contained 275 dirty/untracked files excluding the SDK:
133 identical to the integrated tree, 77 differing, and 65 absent. Of absent
files, 61 were generated docs-site public artifacts, two were deliberately retired
runner files, and two were equivalent documentation/scratch patches. Differing
files include stale and superseded implementations; they were not copied blindly.
Unfinished or unrelated shared changes remain available in the original checkout.

## Independent desktop integration

A separate clean desktop candidate at `178625cc` preserves its original dirty
checkout and integrates the recent governed startup, visualization sizing,
code-map guidance, Bots/runtime prerequisites, and World branches alongside
committed goal UX and admission retries. Its original main was an ancestor of
the candidate; updating local main is a fast-forward, not a history rewrite.
The duplicate visualization branch was recorded as equivalent history.

39 of its 47 original dirty/untracked files are already exactly represented by
committed merged changes. Remaining differences were reviewed against newer
candidate behavior; stale source copies were preserved rather than imported.
The remaining corroborated authentication-status documentation was individually
imported. All nine recent desktop commit hashes are reachable from the candidate.
Offline Cargo metadata passed after placing the desktop checkout under the root's
external directory, so relative workspace dependencies resolve correctly.

Desktop staged and new integration-history secrets scans passed. Full-tree and
full old-main-to-candidate history scans failed on six preexisting findings outside
the changed files: public telemetry identifiers and synthetic fixture/research
credential patterns. No values are reproduced here and no scanner rule was
weakened. These baseline failures are not labeled as passed.

Desktop Rust parsing, scoped formatting, e2e smoke contracts and installer-sync
contracts passed. Installer static checks initially failed ShellCheck; equivalent
scoped fixes made the installer contracts pass. Runtime success-card testing was
skipped because the development signing key is absent. No desktop compilation or
live desktop launch was completed. Signing/notarization, published package/update
manifest and clean-machine lifecycle/authentication proof remain release blockers.

Disk and missing release artifacts remain explicit blockers; local integration
does not clear production release. Full logs are under
`/private/tmp/hsm-market-audit-20261008` and the focused integration log paths
recorded in this chat. Original shared dirty checkouts were not reset or stashed.

The final clean root/desktop/SDK release manifest was generated successfully.
Strict maturity initially could not load an ignored Hermes plan. Its source
binding now uses the tracked desktop guide; release requirements and evidence
criteria are unchanged. Final strict maturity must still reject absent evidence.

Maturity verifier tests: 20 passed. Strict maturity reports 9 failed gates,
0 passed, with required evidence missing; no launch clearance is claimed.
Final pre-push checks passed after the SDK pin and authorization repairs.
