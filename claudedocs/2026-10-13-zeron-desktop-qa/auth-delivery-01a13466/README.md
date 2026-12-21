# Auth delivery checkpoint — 01a13466

Parent task owns desktop installation, candidate API deployment, live SVG QA, and final integration. This directory contains source, synthetic test fixtures, receipts, and a prepared rollback. It contains no account credentials or executable binaries. Source snapshots include public synthetic test identities/key material only.

## Implementation

- Preserve selected human company binding. Execution uses device-issued worker authority with exactly `company_os:tasks` and `company_os:assignments`; existing authorized agent bindings retain their original path.
- Distinguish real device 401/403 refusal from unavailable/old/incompatible runtime. An old task-only exchange response asks for a Company OS update instead of mislabeling it as excessive authority.
- Model picker calls `ensure_current` before verified company-context discovery.
- Renew the existing live run using the same external run ID and omitted metadata. Verify new signature, current credential, immutable provider/model/company/principal/role/workspace/policy and all capability ceilings. Never issue a second model prompt as a retry.
- Publish renewed signed authority atomically in an owner-only broker/MCP grant file; the existing readers load it on each call. Session lifetime owns file cleanup.
- Proactive renewal is a future owned by the run and polled in the main ACP select. Shared receipt code requires the runtime to be Sync; its future uses an owned mutex container accessed exclusively through `get_mut`/`into_inner`. No lock guard crosses an await.
- Temporary network/429/5xx and the exact three-second Keychain timeout retry only while current signed authority is still live, at most fifteen seconds or remaining expiry. Genuine refusal, incompatible authority, and signature/identity mismatch remain final.
- Every next-prompt gate now selects cancellation and signed expiry around the same pending renewal. Zero remaining authority is rejected before polling an immediately-ready renewal. Cancellation emits Interrupted and settles cancelled.
- Keychain lookup now uses bounded async subprocess I/O, 128KiB stdout cap, suppressed stderr, a three-second budget, and `kill_on_drop`. Normal completion and its own timeout/error explicitly await/reap the child. Outer cancellation drops the guarded child; Tokio's kill/reaper path applies, so this is **not a claim of synchronous reap on outer cancellation**.
- Already-authorized native actions retain their original signed grant for settlement.

## Evidence and limits

`verification-status.json` is the current ledger. `CURRENT-SOURCE.sha256` identifies current source snapshots. `VERIFIED-50-SOURCE.sha256` identifies the **earlier** source associated with the fifty-test passing receipt; that receipt predates the final async Keychain/expiry gate/Sync-container repairs.

The earlier exact-source isolated auth suite passed 50/50. It included actual loopback HTTP admission/renewal/refusal/cache seams and the private grant-file lifecycle. Regression receipts show device error classification red/green (three failures before, four passes after), picker revoked-device behavior red/green, same-ID run renewal absent before the fix, and old-runtime scope compatibility red/green. The missing-renewal baseline uses a source-derived stub because the old API did not exist; it is not a full old-app runtime test.

Final actual production `zeron-harness` compilation passed with 21 warnings, mostly existing voice code and unused mutable bindings. Its first compile exposed a real non-Sync future error; `receipts/production-send-failure.log` preserves that failure. The subsequent structural Sync repair compiled.

The public production ACP test passed against the final current harness dependency, with synthetic external HTTP and ACP child seams. It observes two completed replies from the same child/session/run/model, renewed signed authority before the second prompt, exactly two same-ID admissions, omitted renewal metadata, joined HTTP/child shutdown and private-file cleanup. Its body is frozen in `standalone/original-acp_renewal.rs`; `entry-transformation.diff` changes only the entry attribute/name to run it as a production executable, avoiding the workspace dev-dependency Tokio test-util feature rebuild. Initial mock-setup failures (HEAD health probe and key encoding) are preserved; they do not count as auth/timer test success.

The same real public fixture failed with exit101 and `idle timer must renew before the second in-place turn: Elapsed(())` when only the proactive deadline was disabled. The precise expression was restored without reverting other shared edits, rebuilt, and the final current fixture passed with exit0. `receipts/timer-red-change.patch` and `receipts/final-public-receipt.json` preserve the mutation and final source identity. Failure cleanup cancelled/drained the child stream and joined the HTTP task before surfacing the assertion.

The final focused suite passed 57/57 in 4.01 seconds. It includes real external child timeout/reap and cancellation checks, bounded stdout, expiry/cancellation gates, exact Keychain timeout retry classification, and prior admission/auth/grant-file tests. The standalone source modules are exact production source; `company-auth-test-module-adaptation.diff` changes only nested module resolution, and `src/retry_policy.rs` preserves the extracted production policy/test. These are focused tests plus a real production ACP executable, **not the full workspace Cargo suite**. Private exact-source copies prove two additional regressions red: ignoring the Keychain budget fails after its owned child exits (30.12s); removing the explicit zero-expiry guard incorrectly admits an immediately-ready renewal. Restored source passed all57. Production source was not modified for those two private-copy reds.

The host stalled even tiny native executables before userspace. Owned tree-sitter build-script sampling showed `_dyld_start + 0`, 96KiB footprint, no loaded-image descriptions. Default and child-only `DYLD_SHARED_REGION=avoid` probes both timed out at eight seconds, produced no output, and were killed/joined. Both owned Cargo/build-script processes were stopped and verified gone. No host settings, signatures, security attributes, or live runtime credentials were changed. Parent later reported a tiny native probe recovering in 14ms without a restart/settings change. Gatekeeper and swap were not proven causes.

## Material remaining denial-status race

`external/company-os-desktop/crates/harness/src/acp/mod.rs:5398` captures the current signed grant in `record_observed_native_action`, and updates that captured grant while streamed tool input refines. A denial issued immediately before renewal can be observed/refined after renewal, so `settle_authorized_native_action` (line5978, status query6031) queries status using a different grant ID.

Server `src/company_os/run_capability_actions.rs` verifies the signature without an expiry check for immutable denial status, and filters the receipt by exact grant ID. A different grant ID yields HTTP404, not expiry/auth401. ACP emits `AgentEvent::Error` and ends with Errored Done as needed. This can abort a turn before useful assistant output; it is not a silent event-stream hang. Authorized allow receipts already preserve their original grant for settlement.

Do not broaden the server lookup or retry authorization under unrelated grants. Smallest follow-up: `.codex/hooks/company_os_governance_hook.py:919` adds its verified `context["claims"]["grant_id"]` to the denial result; `tools/omp-extensions/extensions/company-os-governance.ts:45` validates and forwards that field (the current whitelist drops it). Their respective tests are `.codex/hooks/test_company_os_governance_hook.py` and `tools/omp-extensions/tests/company-os-governance.test.ts`. Inspect provider packaging in `scripts/provider-broker-implementation:1402`/1423 so the correct hook/extension ships. ACP then resolves only a known historical verified signed grant captured for this admitted run, with explicit bounded retention until outstanding callbacks settle. Freezing the first streamed observation alone is insufficient because the opposite renewal/denial order also occurs. A focused external fixture must issue a denial under grant A, renew to B, deliver the delayed terminal denial, and show exact A verification with no re-execution or widened lookup; forged or unknown grant IDs must fail closed. Peer ownership is required for broker/governance files; this change is not implemented here.

## Resume verification

Run from the desktop workspace with pinned toolchain and the owned app target, after confirming enough disk space:

```sh
cd /Users/cno/hyper-stigmergic-morphogenesisII/external/company-os-desktop
CARGO_TARGET_DIR=/private/tmp/zeron-repair-01a13466-app \
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 \
CARGO_BUILD_JOBS=2 RUSTC_WRAPPER='' RUSTC_WORKSPACE_WRAPPER='' \
cargo +1.97.0 build --offline --manifest-path /Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/auth-delivery-01a13466/standalone/Cargo.toml
/private/tmp/zeron-repair-01a13466-app/debug/zeron-acp-production-renewal
```

The manifest imports real source paths. Source snapshots are evidence; do not silently replace live shared files with them. If the tmp cache is lost, allocate a fresh owned target with adequate space. Stop only the owned build at the parent's 500MiB floor. Parent owns API/UI builds; coordinate cache use.

The recorded public timer red/green is complete; do not leave red code active or rerun it simply to obtain more evidence. Full module tests after space permits:

```sh
cargo +1.97.0 test -p zeron-harness --test acp_renewal -- --nocapture
cargo +1.97.0 test -p zeron-harness --lib company_auth:: -- --test-threads=2
cargo +1.97.0 test -p zeron-harness --lib run_grant_file::
cargo +1.97.0 test -p zeron-harness --lib run_renewal::
cargo +1.97.0 test -p zeron-harness --lib live_run_renewal_retries_transient_failures_only_before_expiry
```

Full Cargo tests enable test-util dependency features and may rebuild a substantial graph. The production-executable fixture is real ACP behavior, but is not a claim that the full Cargo test suite ran.

## Migration rollback provenance

Parent applied exactly migration 20261013010000. We prepared, but never executed, the rollback in `migration-rollback/`. It guards exact checksum/applied-state definitions/ACLs/comments and newer migrations; refuses active desktop assignment delegation with row security disabled; restores only affected definitions/constraint and removes only the exact migration row. It must be reviewed against current state before use. It does not delete worker data or revoke live grants as a workaround.

Current scoped rustfmt and diff checks passed before delivery. Shared-tree doctor reported zero fatal/two existing untracked migration warnings. Red-squigglies reported TypeScript safety PASS (810 files/11 strict configs), exit0 with three warnings outside this auth edit scope. No commit/push was performed.
