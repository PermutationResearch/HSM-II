# Private phase-two candidate

Status: both actual core no-run builds and four pure history tests passed. PostgreSQL, app install, operating read/write/backup, push and real publication remain unrun.

Candidate: `/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-legacy493-01a134ae/checkout`

Base: `87fe357078e4dde637c627cb5c3c8f1c936a1227`

Frozen tree: `c4b9090e9a995b53f98a7e6fd8304e9f9750ed94`

The 28-path exact patch is `implementation-profile-phase2.patch`; the paths, file SHA-256 values, original+override registry and counts are in `proof/private-implementation-phase2.json`. All542 original canonical migration files and every493 original filename/checksum pair remain unchanged. The exact independently pinned Native UI forward is copied verbatim. Four known-unapplied profile overrides use their own original+override pins; two UI copies retain the Native strict catalog checker verbatim and each creates/checks only its own table.

Counts: canonical544, legacy545, baseline493+52 pending, exact approved494+51 pending, publication553 sources. Only the independently pinned UI forward may precede the ordered backfill sequence; arbitrary holes still fail.

AUTO_MIGRATE=1 requires the explicit migration lane before any connection/DDL. AUTO_MIGRATE=0 may retain four validated capability lanes without owner credentials. The new owner-installed STABLE SECURITY DEFINER function exposes only version/checksum/success. Runtime EXECUTE is allowed; executor/reconciler/readonly EXECUTE and direct ledger SELECT remain denied. Its read uses the same SQLx advisory lock, validates full history/provenance/completeness, and detaches/closes the connection on success/error/cancel. Missing seam on493/494 fails closed until an approved owner upgrade installs it.

Static evidence: `proof/phase2-static.json`.

- Local hooks:6 passed,5 skipped,0 failed. Merge/case/large-file/shellcheck/gitleaks/rustfmt passed; YAML/TOML/JSON/ruff/oxlint skipped because no applicable files.
- Drift guard passed; private shared-tree doctor0 fatal/0 warning.
- Node publication verifier15 passed/0 failed/0 skipped; both actual local-fixture release verifiers passed. These are private Git fixtures, not real publication.
- Runtime guard11 passed/0 failed/0 skipped. The canonical fixture rejects literal upgrade_ui; a legacy generated fixture with its owned socket accepts routing and still requires real built artifacts.
- Meaningful red fixtures: old two-override verifier emits551 instead of553 and fails; old kind guard refuses valid owned upgrade_ui. Frozen source stayed unchanged throughout.

Prepared core driver: `core-compile-driver.py`. It performs only two no-run core builds (actual new integration target plus library), then the three preserved pure history tests and one new exact494 history test. It uses the parent's existing external target/TMPDIR, jobs1, incremental0, raised2.5GiB floors, and600seconds total. It records actual process IDs, Cargo JSON executable paths and fresh executable SHA-256 values, and joins/cancels only its own process group. Actual core compilation joined successfully after one preserved exit101 stale build-recipe failure. The minimal build.rs self-tracking correction was refrozen and checked; no cache was deleted and no OUT_DIR file was injected. Both actual Cargo JSON/executable/SHA receipts and four passing pure-test logs are in proof/core-build. The shared20:26:01→20:36:01 deadline and2.5GiB floors were retained.

Data tests prepared but not executed: five genuine role-separated logins; fresh545,493+52 and494+51; protected public SQL issuers for Desktop/CRM authority; retained IDs, UI input and refresh outcomes through real committed SQLx prefixes; original compatibility regressions; idempotence; member/revoked/expired/readonly refusals; pre-DDL poisoned old-owner refusal; all five role ACLs; actual four-lane success and checksum/dirty/unknown/incomplete/missing-seam refusals; missing owner lane when auto-migrating; joined owner/runtime cancellation while holding the shared SQLx lock. The four-lane old-code red/green run remains pending an actual compiler/database slot.

Full public app and Native gates remain pending. The optional `--app-build-receipt` seam is implemented and statically checked. It requires actual hsm_console Cargo artifact/exit0/SHA tied to this frozen tree, plus an actual production Console BUILD_ID, artifact hash set, successful log and compatible Git source subtree. It runs all three legacy fixtures through the existing public runtime gate after core data tests. Legacy app children receive four capability credentials and must diagnose migration URL UNSET; the five-role SQL probes remain outside the app. Artifact hashes are checked before/after gates; application success requires every public gate and owned cleanup. Canonical app fixtures remain strict. See the exact receipt contract in the candidate's LEGACY493_PROFILE.md. Operating backup/restore/clone, profile publication and maintenance cutover remain separately governed and require concrete approval after private verification.
