# Papercut remediation — 2026-10-13

All **24 requested follow-up observations** were reviewed. **Both failing source gates passed.** The next pass examined the remaining 18. One historical stale run is accounted for by its dead-letter receipt, and an explicit healthy build cache compiled native tests, leaving **16 with authority or runtime-verification work**. Partial fixes and evidence limits are explicit below.

The snapshot covers **690 observations**: 688 pre-existing entries and two recorded during the first pass. [inventory.json](inventory.json) preserves original source lines, fingerprints, summaries, first-pass dispositions and every follow-up. Original logs and failed-gate evidence were preserved.

## Follow-up changes

### Third-pass evidence

MCP and console semantic typechecks passed. The complete mutation-auth adversarial suite passed **43/43**; its [log](mutation-auth-tests-round3.log) supersedes the earlier focused-only limit. Exact task SELECTs were tested on isolated PostgreSQL 16.14 with UUID, timestamptz and original ANY parameter binding: the preserved before queries failed 10 cases, and the corrected queries passed **27/27**. This remains SQL proof, not Rust/SQLx/HTTP engine verification. [Results](postgresql-projection-round3.json) and [portable harness](task-projection-postgresql-proof.py).

The installed human principal-discovery function omits identities that the read-only authentication function accepts. A minimal forward candidate passed **129** isolated baseline, fresh-function and upgrade-function checks with restricted roles, signed tenant context and unchanged token rows. The integration owner subsequently reported that its canonical 20261008020000 migration already contains equivalent predicates, so this older-branch candidate needs no duplicate port. Our untracked migration is frozen and has never been applied to the operating database. Full migration replay, HTTP scope enforcement and deployment remain separate. [Proof](auth-sql-proof-round3.json) and [candidate](human-principal-discovery-candidate.sql).

Exact live receipts establish that run 91b2e43c ended in a dead-letter error; its historical indefinitely-running report is closed without claiming successful execution. Other live reads reproduced stale task projections and verified current worker progress. Identity uncertainty for other old incidents remains explicit in the [runtime report](runtime-followup-round3.json).

The user explicitly approved recovery of repo company 0af683d6, including up to 30-day owner authority and tenant-policy restoration. One supported issuer request returned 200; the private credential expires November 12. Exact owner, company, workspace and saved-executor authentication checks passed. After the live watcher lock refused refresh, one identity-verified failing watcher was terminated; the existing lock/CAS refresh changed only the principal value. Company, executor, other fields and mode were preserved. Actual fresh CLI binding check passed. No API/supervisor/build restart, permanent device grant, heartbeat, claim or close occurred. Supervised workers may still inherit the old environment; their reload and settlement are unverified. [Recovery receipt](recovered-repo-maintenance-result-round3.json).

Native Pi regressions now have actual compiled proof: original source **18 passed / 4 failed**, corrected source **22 passed / 0 failed**. Ignored model selection, wrong-provider identity, lost queued-switch terminals and missing billing classification were red before correction. Positive default, canonical slash-ID and existing contracts remain green. This is public fake-peer RPC coverage, not the original governed pi-acp broker/UI smoke. [Proof](pi-model-guard-proof-round3.json).

Other builds were inspected and their files/caches preserved. The user authorized coordination with the integration owner, who requested exclusive compiler/filesystem priority. Our root checker was stopped and joined with our own Ctrl-C; it is incomplete, not passed. No new compiler or cache copies will start before explicit release. Last disk snapshot: 5.1 GiB root and 100 GiB external. Earlier native exits 143 and cache-lock waits are retained. Scoped patches, HEAD/index blob IDs, SHA-256 and proof limits are in the [review bundle](delivery-round3/manifest.json); no commits were created.

### Second-pass source corrections

- Runtime inventory: all seven remaining findings reconciled, 63 package-qualified binaries, zero failures and 33 focused tests passed. Documented downward dependencies were reconciled; forbidden boundaries and ratchet budgets remain enforced.
- Mutation authorization: 520 routes, zero classification errors, scope gaps or guard-held routes; baseline remains zero. Route/namespace/delegation/template discovery and protected authority evidence corrected. Applications release the central lock during host dispatch while retaining token-bound transactional authorization.
- Signing authority: coherent Ed25519 keys and effective overrides validated before dispatch. Eight tests and 14 existing local-auth tests passed; the saved pair passed a read-only check. No rotation.
- Task projections: canonical terminal status/finished_at read only for the exact company/task/run whose snapshot remains running. Isolated query proof improved from 10 failures to 27 passing cases. Rust, SQLx, PostgreSQL and HTTP proof pending.
- Native ACP: requested-model rejection is fatal in governed sessions. Syntax parsing passed; observed Pi identity and billing-error delivery unverified.
- Native catalog diagnostic: 10 authenticated mock tests passed. Current live probe: IPC ready, Company OS 50 models, Codex 9 models, optional Hermes absent without losing required results. Catalogs do not establish quota, replies or historical startup cause.
- Beads binding: explicit read-only check and local-only refresh preserve company/executor/unknown fields and refuse invalid credentials, redirects, unsafe files and concurrent edits. Initial 33 tests passed; health-header regression was red before correction and eight targeted tests passed afterward. Final live check: accepted transport, principal 401, no refresh. Owner/admin renewal and executor admission remain required.

[Follow-up checks](fixes-round2.json), [runtime reconciliation](runtime-inventory-reconciliation-round2.json), [mutation reconciliation](mutation-auth-reconciliation-round2.json), [binding evidence](binding-followup-round2.json), [native evidence](native-followup-round2.json), [projection evidence](projection-followup-round2.json), [read-only runtime results](live-readonly-round2.json). First-pass 12 recurring repairs and checks remain in [fixes.json](fixes.json).

## Second-pass evidence limits and preservation

Mutation fixtures initially passed 42 cases and failed one mis-targeted new adversary. Correcting the exact-function fixture passed its focused check; the full 43-case suite was not repeated. Separate source-filter test passed. No scanner or authority rule was weakened to satisfy a test.

Existing supervisor tests passed 20 cases; device/interface tests 10, device installer contracts 4, and isolated current stdio/scope contracts 7. Initial incorrect invocations and corrections are retained in [tool friction](additional-tool-friction.md).

Other builds remained active. Free disk fell below 1 GiB and one evidence-write attempt failed ENOSPC. Owned source integrity was checked; only this task’s disposable MCP fixture was removed. No Rust compilation, application/service restart, paid model request, credential issuance, device/membership grant, shared cache cleanup, staging, commit or push occurred. Native edits belong to the independent nested desktop repository.

The [replanner SQL simulation](replanner-runtime-order-proof.sql) and [task query simulation](task-projection-query-proof.py) are not engine coverage. Replay the task proof with: python3 tasks/papercut-remediation-2026-10-13/task-projection-query-proof.py /private/tmp/projection-proof.json --source src/company_os/http_tasks.rs. Its preserved before queries produce 10 failures with --queries-dir tasks/papercut-remediation-2026-10-13.

## All 24 follow-up outcomes

| ID | Current disposition |
| --- | --- |
| global-128 | Pi RPC proven; governed ACP/broker/UI proof pending |
| global-181 | Saved binding recovered; Console/worker reload pending |
| global-249 | Live authority or investigation pending |
| global-256 | Accounted for in current source/behavior |
| global-258 | Verified scoped fix |
| global-295 | Live authority or investigation pending |
| global-301 | Live authority or investigation pending |
| global-327 | Accounted for in current source/behavior |
| global-343 | Accounted for in current source/behavior |
| global-376 | Implemented; engine verification pending |
| global-379 | Live authority or investigation pending |
| global-405 | Live authority or investigation pending |
| global-409 | Live authority or investigation pending |
| global-416 | Implemented; engine verification pending |
| global-417 | Verified scoped fix |
| global-419 | Live authority or investigation pending |
| global-424 | Exact historical run ended in dead-letter error |
| global-633 | Accounted for in current source/behavior |
| global-660 | Saved binding recovered; supervised workers still 401 |
| global-676 | Live authority or investigation pending |
| global-677 | Live authority or investigation pending |
| global-678 | Explicit healthy cache compiled native Pi tests |
| global-679 | Live authority or investigation pending |
| tasks-004 | Source gate passes; compilation blocked |

The exact remaining action for each observation is in inventory.json. In particular, the rejected saved company principal needs existing owner/admin authorization. The known attractor borrow, TTSR digest and native fixture fields are already corrected in source; their compiled tests were not run. Current IPC/catalog readiness passed, while historical startup, Pi identity, typed denial, old run settlement and server-parity causes retain their separate proof requirements.

## Current snapshot dispositions

| Disposition | Count |
| --- | ---: |
| operator-mistake | 153 |
| external-constraint | 364 |
| addressed-in-current-source | 118 |
| historical-resolved | 23 |
| fixed-with-scoped-verification | 16 |
| needs-investigation | 13 |
| needs-runtime-verification | 2 |
| verification-blocked | 1 |

## Safe diagnostics

Use node scripts/sync-br-bv-company-os.mjs --check-binding for transport/principal/workspace diagnosis. A rejected token cannot renew itself; the supported owner/admin path is documented in [Governed Beads operations](../../docs/company-os/GOVERNED_BEADS_OPERATIONS.md). Refresh accepts an existing valid credential and changes only the local binding.

Use node scripts/company-os-run-capability-keygen.mjs PRIVATE_KEY_FILE PUBLIC_KEY_FILE --check-only to validate saved/effective authority without creating keys or changing permissions. Do not print key material or infer an already-running process loaded the same authority.

Use the [native catalog diagnostic](../../external/company-os-desktop/scripts/catalog-readiness.md) with explicit required/optional harnesses and bounded deadlines.

## Local checks

Scoped check-only wrappers passed applicable merge, case, large-file, JSON, Gitleaks and Rustfmt hooks; native diagnostic also passed Ruff. Unmatched YAML, TOML, ShellCheck and Console Oxlint hooks were skipped. Final artifact checks are recorded in inventory.json. Shared-tree doctor reports zero fatal conditions and two existing untracked-migration warnings. Final integrated scoped drift guard passed. The earlier projection-only nearby-test warning remains recorded because the query simulation is not a Rust engine test.
