# Company OS + Zeron macOS Release Program Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Produce and publish one reproducible, signed, notarized macOS arm64 Company OS Desktop release candidate whose guided first run and complete install/recovery/upgrade/rollback/uninstall lifecycle are evidenced, then—and only then—promote the supported capabilities and release gate.

**Architecture:** The native Zeron/GPUI app remains the sole desktop shell. Postgres Company OS and `hsm_console` remain authoritative; the desktop talks to its engine through token-authenticated loopback RPC and supervises the canonical stack through a typed, user-repairable lifecycle boundary. Release evidence is generated from the exact immutable app/DMG pair that is published, and the capability ledger consumes that evidence rather than inferring readiness from source or credentials.

**Tech Stack:** Rust 1.97/GPUI/Tokio/WebSocket RPC, Bash and Node.js release tooling, macOS launchd/codesign/notarytool/stapler, CycloneDX/SPDX SBOM tooling, Docker-based Company OS stack, JSON evidence manifests.

---

## Release invariants

- Work in vertical TDD slices: one observable failure, one minimal implementation, one passing check.
- Preserve all unrelated dirty files in the shared checkout and nested desktop repository.
- The test seams are the public RPC handshake, desktop/CLI lifecycle commands, UI first-run state machine, signed artifact verifier, and clean-user lifecycle harness.
- Never put provider, operator, principal, Apple, or publication secrets in process arguments, logs, bundles, evidence, or Git.
- `docs/company-os/supported-capabilities.json` stays `releaseGate: "blocked"`; every baseline capability stays `must-prove` until Tasks 1–18 pass against the same candidate digest.
- `web_interface/downloads/manifest.json` stays unpublished until the signed/notarized candidate and lifecycle evidence have been independently verified.
- Missing Apple credentials, rejected notarization, unavailable clean-machine runner, failed lifecycle step, or digest drift is a release stop—not a reason to weaken a gate.

## Task 1: Preserve the deterministic macOS icon/package fix

**Objective:** Keep the completed Zeron installer repair and prove packaging inputs are deterministic.

**Files:**
- Create: `external/company-os-desktop/scripts/build-icns.mjs`
- Create: `external/company-os-desktop/scripts/build-icns.test.mjs`
- Modify: `external/company-os-desktop/scripts/package-macos.sh`
- Modify: `scripts/install-company-os-desktop-app.sh`
- Modify: `scripts/install-company-os-desktop-app.test.sh`

**Steps:**

1. Run `node --test external/company-os-desktop/scripts/build-icns.test.mjs`; expect the PNG-backed ICNS fixture to pass byte-structure validation.
2. Run `bash scripts/install-company-os-desktop-app.test.sh`; expect a clean idempotent install and identical runtime copy.
3. Run the focused Node release tests listed in Task 16; retain their output as pre-candidate evidence.

## Task 2: Make every local engine client authenticate

**Objective:** Ensure UI, `status`, and `sync` all read the current data-dir token and no production engine path uses the tokenless dialer.

**Files:**
- Modify: `external/company-os-desktop/crates/rpc/src/auth.rs`
- Modify: `external/company-os-desktop/apps/zeron/src/auth_cli.rs`
- Modify: `external/company-os-desktop/apps/zeron/src/main.rs`
- Modify: `external/company-os-desktop/crates/ui/src/state.rs`

**Step 1: Write the failing public-seam test**

Add an RPC test that starts a token-authenticated loopback listener, writes the token in a temporary data directory, and proves the data-dir dial helper succeeds while missing, malformed, wrong, and rotated tokens fail before an RPC frame is accepted.

**Step 2: Verify red**

Run:

```bash
cargo test -p zeron-rpc auth::tests::engine_client_reads_current_data_dir_token -- --exact
```

Expected: FAIL because the data-dir dial helper does not exist.

**Step 3: Implement the smallest shared client helper**

Expose one helper equivalent to:

```rust
pub async fn connect_engine_ws(url: &str, data_dir: &Path) -> Result<RpcClient, RpcError> {
    let token = read_token(data_dir)
        .map_err(|error| RpcError::Transport(format!("rpc-token unavailable: {error}")))?;
    connect_ws_with_token(url, &token).await
}
```

Use it from UI attach, `auth_cli::live_engine_scope`, and `sync_cli`; pass the resolved `EngineConfig.data_dir` to each caller.

**Step 4: Verify green and audit call sites**

Run:

```bash
cargo test -p zeron-rpc auth::tests -- --nocapture
cargo test -p company-os-desktop
rg -n 'connect_ws\(' external/company-os-desktop/apps/zeron external/company-os-desktop/crates/ui
```

Expected: tests pass; production local-engine call sites use the authenticated helper, with any remaining tokenless call explicitly limited to non-engine test/example servers.

## Task 3: Reject stale/replayed credentials and silent peers

**Objective:** Prove an old token, wrong token, browser Origin, and authenticated socket that sends no first frame all fail closed.

**Files:**
- Modify only if a failing test requires it: `external/company-os-desktop/crates/rpc/src/auth.rs`
- Modify only if a failing test requires it: `external/company-os-desktop/crates/rpc/src/server.rs`

**Steps:**

1. Run the existing tests `handshake_without_token_is_rejected`, `origin_still_rejected`, `token_file_is_0600_and_rotates`, and `idle_socket_closes_after_5s` separately.
2. If any test is red, make only the minimal handshake/deadline change and rerun that test.
3. Run `cargo test -p zeron-rpc` and record the exact result.

## Task 4: Define a packaged supervisor state contract

**Objective:** Represent attached, installing, healthy, degraded, stopped, and failed runtime states with safe repair actions and plain-language messages.

**Files:**
- Create: `external/company-os-desktop/apps/zeron/src/company_os_supervisor.rs`
- Modify: `external/company-os-desktop/apps/zeron/src/main.rs`
- Modify: `external/company-os-desktop/apps/zeron/src/Cargo.toml` only if a new dependency is strictly required

**Step 1: Write the failing state-machine tests**

Cover:

```text
missing Docker -> blocked + Install/Open Docker guidance
installer exits nonzero -> failed + Retry/View details
health timeout -> degraded + Restart/View details
healthy attached stack -> healthy + no ownership claim
owned source launcher exits -> failed + Restart
packaged service survives UI exit -> healthy service remains running
```

**Step 2: Verify red**

Run `cargo test -p company-os-desktop company_os_supervisor::tests -- --nocapture`; expect missing module/state failures.

**Step 3: Implement the typed supervisor**

Separate command execution and health probing behind injectable boundary traits. Never mock internal state transitions; tests use fake process/health system boundaries and assert only public status/actions.

**Step 4: Verify green**

Run the focused test, then `cargo test -p company-os-desktop`.

## Task 5: Package a durable runtime repair path

**Objective:** Let the shipped app start, stop, restart, and repair the canonical installed stack without requiring the source checkout or a terminal.

**Files:**
- Modify: `external/company-os-desktop/apps/zeron/src/company_os_supervisor.rs`
- Modify: `external/company-os-desktop/apps/zeron/src/main.rs`
- Modify: `external/company-os-desktop/scripts/package-macos.sh`
- Modify: `scripts/install-company-os-desktop-app.sh`
- Test: `scripts/install-company-os-desktop-app.test.mjs`
- Test: `external/company-os-desktop/apps/zeron/src/company_os_supervisor.rs`

**Steps:**

1. Add a red package contract test proving the app contains the immutable supervisor/install metadata needed on a clean machine and never embeds a developer checkout path as its only runtime location.
2. Add red supervisor tests for start → health, restart after killed runtime, and clean stop.
3. Bundle the minimum immutable metadata/helper needed to invoke the canonical stack installer or installed service; bind it to a release-manifest digest.
4. Route start/restart/repair through the typed supervisor and keep the stack alive when the UI exits.
5. Verify with `cargo test -p company-os-desktop`, the installer integration test, and a packaged-app smoke on macOS.

## Task 6: Expose supervisor recovery in the native UI

**Objective:** Replace launch-time terminal/log instructions with an in-app status and recovery surface.

**Files:**
- Create: `external/company-os-desktop/crates/ui/src/company/first_run.rs`
- Create: `external/company-os-desktop/crates/ui/src/company/recovery.rs`
- Modify: `external/company-os-desktop/crates/ui/src/company.rs`
- Modify: `external/company-os-desktop/crates/ui/src/lib.rs`
- Modify: `external/company-os-desktop/crates/proto/src/view.rs` if a typed projection is required

**Steps:**

1. Add a red UI state test for each supervisor state and legal action.
2. Implement a status card with `Retry`, `Restart`, `Open Docker`, `Open settings`, and `View details` only when applicable.
3. Ensure every message says what failed, what the app can do, and what data is preserved.
4. Verify `cargo test -p zeron-ui` and keyboard/accessibility navigation of all actions.

## Task 7: Build the five-step first-run state machine

**Objective:** Guide a clean user through company → identity → model → proof task → receipt.

**Files:**
- Create: `external/company-os-desktop/crates/ui/src/company/first_run.rs`
- Modify: `external/company-os-desktop/crates/ui/src/company.rs`
- Modify: `external/company-os-desktop/crates/engine/src/company_surfaces.rs`
- Modify or create focused modules under: `external/company-os-desktop/crates/engine/src/company_surfaces/`
- Modify: `external/company-os-desktop/crates/rpc/src/lib.rs`

**Step 1: Write one failing transition test**

Assert the only happy path is:

```text
CompanyPending -> IdentityPending -> ModelPending -> ProofPending -> ReceiptReady -> Complete
```

Each transition must be backed by a server projection/receipt, not a local checkbox.

**Step 2: Verify red**

Run `cargo test -p zeron-ui first_run::tests::guided_path_requires_server_evidence -- --exact`.

**Step 3: Implement one transition at a time**

For each stage, add one engine RPC projection/action, make the focused test green, then proceed to the next stage. Keep company and principal credentials in the engine.

**Step 4: Verify the complete path**

Run `cargo test -p zeron-ui first_run::tests` and `cargo test -p zeron-engine company_surfaces`.

## Task 8: Provide plain-language recovery for every first-run failure

**Objective:** Every error from the five-step flow has an in-app explanation and a safe action; none tells the user to run a command.

**Files:**
- Modify: `external/company-os-desktop/crates/ui/src/company/recovery.rs`
- Modify: `external/company-os-desktop/crates/ui/src/company/first_run.rs`
- Test: `external/company-os-desktop/crates/ui/src/company/first_run.rs`

**Failure matrix:**

| Stage | Required injected failures | Recovery actions |
| --- | --- | --- |
| Company | API unavailable, database unavailable, name rejected | Retry, restart runtime, edit name |
| Identity | missing/expired principal, permission refused | Sign in again, choose company, request access |
| Model | no provider, bad credential, unavailable local model, timeout | Connect provider, choose another model, retry test |
| Proof task | admission refused, provider failure, cancellation, lost connection | Review reason, retry safely, choose model, reconnect |
| Receipt | still running, delayed projection, terminal failure, missing evidence | Refresh, continue waiting, open activity, contact support with receipt/run ID |

**Steps:**

1. Add one red state test per failure row.
2. Implement typed recovery copy/actions without string-matching raw errors in the renderer.
3. Add an assertion that rendered recovery copy contains no backticks, shell commands, file paths, or “open Terminal”.
4. Run `cargo test -p zeron-ui first_run::tests`.

## Task 9: Add a deterministic first-run and lifecycle harness

**Objective:** Drive the real packaged app and authoritative APIs while recording redacted JSON evidence.

**Files:**
- Create: `scripts/company-os-desktop-lifecycle-smoke.sh`
- Create: `scripts/company-os-desktop-lifecycle-smoke.test.mjs`
- Create: `docs/company-os/DESKTOP_RELEASE_RUNBOOK.md`

**Steps:**

1. Write a red contract test requiring phases: clean install, launch, guided proof task, receipt, app restart, provider failure/recovery, upgrade, rollback, uninstall, purge uninstall.
2. Implement phase orchestration with a fresh temporary macOS user/data root where the platform permits; record timestamps, artifact digests, versions, run/receipt IDs, status, and redacted error summaries.
3. Fail on skipped phases, changed artifact digests, manual terminal intervention, or absent receipts.
4. Verify the contract test locally before running the destructive clean-machine drill.

## Task 10: Freeze one arm64 candidate

**Objective:** Build once and assign one immutable candidate ID to the app tarball and DMG.

**Files:**
- Modify: `external/company-os-desktop/scripts/package-macos.sh`
- Create/update generated evidence: `web_interface/downloads/company-os-desktop-<version>-macos-arm64-candidate.json`
- Existing verifier: `scripts/company-os-desktop-arm64-release-candidate.mjs`

**Steps:**

1. Require a clean, attributed source snapshot or a documented dirty-source digest; do not mutate sources after freezing.
2. Build with arm64 target, fixed version, locked dependencies, and `SOURCE_DATE_EPOCH` where supported.
3. Run the package script twice from identical inputs in isolated output directories; compare normalized app contents and explain unavoidable signature/notary differences before proceeding.
4. Run the arm64 candidate verifier and persist its digest/size evidence.

## Task 11: Run the complete clean-machine lifecycle

**Objective:** Pass all customer lifecycle phases against the frozen candidate without source checkout or terminal recovery.

**Files:**
- Evidence only: `runs/company-os-desktop-release/<candidate-id>/lifecycle.json`
- Evidence only: redacted logs/screenshots under the same directory

**Steps:**

1. Clean install the exact DMG.
2. Launch and complete company → identity → model → proof task → receipt.
3. Quit/relaunch and verify continuity.
4. Inject provider failure, use only in-app recovery, and produce a successful receipt.
5. Upgrade from the declared predecessor to the candidate.
6. Inject a failed update and prove atomic rollback to the predecessor/current good version.
7. Uninstall while preserving documented user data, then purge uninstall and prove removal.
8. Re-run the full lifecycle once more on the declared supported macOS/arm64 matrix.

## Task 12: Generate SBOM and immutable release manifest

**Objective:** Bind source, dependencies, app, DMG, update archive, signatures, notarization, and lifecycle evidence into one manifest.

**Files:**
- Create: `scripts/company-os-desktop-release-manifest.mjs`
- Create: `scripts/company-os-desktop-release-manifest.test.mjs`
- Generate: `web_interface/downloads/company-os-desktop-<version>-macos-arm64.sbom.cdx.json`
- Generate: `web_interface/downloads/company-os-desktop-<version>-macos-arm64.release.json`

**Steps:**

1. Add a red fixture test that rejects missing components, mutable URLs, digest mismatch, non-arm64 binaries, or evidence from another candidate.
2. Generate CycloneDX JSON from both Rust workspaces plus bundled binaries/licenses.
3. Generate SHA-256 files for app archive, DMG, SBOM, and lifecycle evidence.
4. Emit a canonical release manifest with candidate ID, version, git revisions, lockfile digests, Team ID, notarization status, stapler status, minimum macOS, exact artifact digests/sizes, SBOM digest, lifecycle digest, and rollback predecessor.
5. Verify the manifest from disk with no environment-derived trust claims.

## Task 13: Sign, notarize, and staple the frozen candidate

**Objective:** Obtain Apple acceptance for the exact already-frozen candidate contents.

**Files:**
- Modify only if verification exposes a defect: `external/company-os-desktop/scripts/package-macos.sh`
- Evidence: candidate JSON and release manifest from Tasks 10–12

**Steps:**

1. Confirm `CODESIGN_IDENTITY`, `COMPANY_OS_EXPECTED_TEAM_ID`, `NOTARY_KEY_PATH`, `NOTARY_KEY_ID`, and `NOTARY_ISSUER_ID` are available through secret-safe environment injection.
2. Sign nested executables first, then the app with hardened runtime and secure timestamp.
3. Submit the app archive and DMG to Apple and require accepted results.
4. Staple app and DMG.
5. Run `codesign --verify --deep --strict`, `spctl --assess`, `xcrun stapler validate`, `hdiutil verify`, and `node scripts/company-os-desktop-arm64-release-candidate.mjs ...`.
6. Stop if any digest no longer matches the frozen manifest; create a new candidate rather than rewriting evidence.

## Task 14: Consolidate the canonical install command

**Objective:** One documented command installs or upgrades both the Company OS stack and Zeron desktop, and provides rollback/uninstall through the same entrypoint.

**Files:**
- Modify: `scripts/company-os`
- Modify: `scripts/company-os-up.sh`
- Modify: `scripts/install-company-os-desktop-app.sh`
- Modify or create the published installer source selected by the release runbook
- Modify: `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`
- Modify: `docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`
- Test: `scripts/company-os-companion-install.test.mjs`
- Test: `scripts/install-company-os-desktop-app.test.sh`

**Steps:**

1. Add a red command-contract test proving install, upgrade, rollback, uninstall, and purge operate on both stack and app without a second command.
2. Make the current `bash scripts/company-os` development path and published installer share one argument/exit-code contract.
3. Ensure already-installed healthy components are reused and partial failure rolls both components back atomically.
4. Update docs to name exactly one customer command and keep low-level commands operator-only.
5. Run all installer/companion/command architecture checks.

## Task 15: Publish only the verified candidate

**Objective:** Publish the DMG, update archive, checksums, SBOM, and release manifest only when all preceding evidence matches.

**Files:**
- Existing publisher: `scripts/company-os-desktop-download-artifact.sh`
- Modify: `web_interface/downloads/manifest.json`
- Generated/download artifacts under: `web_interface/downloads/`

**Steps:**

1. Run publisher `--verify-only` and require a clean result.
2. Compare the candidate, lifecycle, SBOM, and release-manifest digests.
3. Upload immutable versioned artifacts; verify them again after download from the publication origin.
4. Only then run the publication mode that updates the tracked download manifest.
5. Confirm the public manifest says `published: true`, `signed: true`, and `notarized: true` from verifier evidence, never environment variables.

## Task 16: Run repository verification and drift guards

**Objective:** Prove release changes did not break either workspace or the governed command/document contracts.

**Commands:**

```bash
node --test scripts/company-os-desktop-arm64-release-candidate.test.mjs \
  scripts/company-os-desktop-download-artifact.test.mjs
bash scripts/install-company-os-desktop-app.test.sh
node scripts/command-architecture.mjs --check
bash scripts/agent-red-squigglies.sh
node scripts/shared-tree-doctor.mjs --attribute
```

From `external/company-os-desktop`:

```bash
node --test scripts/build-icns.test.mjs
cargo test -p zeron-rpc
cargo test -p company-os-desktop
cargo test -p zeron-ui
cargo test -p zeron-engine
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

Record every failure exactly; do not raise ratchet baselines to hide unrelated or existing failures.

## Task 17: Attach release evidence to the maturity gate

**Objective:** Make the maturity report mechanically consume the exact candidate’s evidence.

**Files:**
- Modify: `config/company-os-maturity-gates.v1.json`
- Modify or create evidence index under: `runs/company-os-maturity/current/`
- Modify only if required: `scripts/company-os-maturity-report.mjs`

**Steps:**

1. Add a red report test where one missing lifecycle phase keeps `customer_desktop_release` blocked.
2. Bind all four requirements to the signed release manifest and lifecycle evidence digest.
3. Run the maturity report; require every customer desktop release requirement to pass while unrelated gates retain their own truthful status.

## Task 18: Promote capability rows and release gate last

**Objective:** Change capability truth only after Tasks 1–17 pass for the published candidate.

**Files:**
- Modify: `docs/company-os/supported-capabilities.json`
- Modify: `config/company-os-maturity-gates.v1.json`
- Regenerate any derived capability/maturity documentation

**Steps:**

1. Add the immutable evidence IDs/digests to each baseline capability.
2. Change only capabilities genuinely covered by the candidate from `must-prove` to `release-supported`; any uncovered row keeps the release blocked.
3. Change `releaseGate` to `ready` only if no baseline `must-prove` row remains and the signed publication verification is green.
4. Run capability structural validation, maturity report, drift guard, and shared-tree attribution one final time.
5. Review the scoped diffs in both repositories and report exact artifact URLs, checksums, Team ID, candidate ID, lifecycle result, and any remaining non-release gates.

## Credential and authority stop points

- Task 13 requires Apple Developer ID/notary credentials. If absent, stop with an unsigned/unpublished candidate and report the exact missing inputs.
- Task 15 requires access to the intended publication origin. If absent, do not edit the public manifest or infer publication.
- A lifecycle test that changes a real installed app, Docker stack, or user data must use the dedicated clean test environment described by the runbook; do not repurpose the developer’s live installation without explicit confirmation.
- Capability promotion is forbidden if any artifact or evidence digest changes after verification.
