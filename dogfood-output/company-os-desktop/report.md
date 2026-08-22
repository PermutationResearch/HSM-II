# Dogfood QA Report

**Target:** Native Zeron-based Company OS Desktop (`external/company-os-desktop`)
**Date:** 2026-08-16
**Scope:** Native launch, Company OS ACP admission, principal/scope enforcement, policy denial, governed prompt execution, provider evidence, interruption, persistence, viewport authority boundaries, approval/evidence/diff projection contracts, two-device sync, and failure behavior
**Tester:** Codex (automated tests plus headed macOS exploratory QA)

---

## Executive Summary

| Severity | Fixed | Open |
|----------|-------|------|
| Critical | 0 | 0 |
| High | 2 | 0 |
| Medium | 2 | 0 |
| Low | 1 | 0 |
| **Total** | **5** | **0** |

**Overall assessment:** All five defects found during dogfood are fixed. Authorized ACP turns now deliver assistant text; the committed E2E smoke uses the rebranded desktop artifact, validates dependencies, watches child processes, and passes the real two-device flow; the shell fallback no longer panics; and the macOS desktop build is clean of the legacy Objective-C cfg and future-incompatibility warnings. The trust-boundary results remain intact: missing or insufficient authority fails closed, the client exposes no local approval action, cancellation prevents terminal provider completion, receipts contain hashes rather than prompts or credentials, and cache/projection contracts pass. The untested signed-approval/ledger/packaging areas below still prevent this report from certifying a governed production release.

No production Company OS task, approval, financial action, or destructive mutation was performed. Testing used an ephemeral QA company/principal handoff and safe no-tool prompts. The QA app and temporary E2E processes were stopped after testing.

## Company OS Policy Results

| Contract | Result | Evidence |
|----------|--------|----------|
| Viewport cache is not authority | PASS | `cargo test -p company-os-viewport`: 10 passed, 0 failed; coverage includes rejection of local authority claims and stable projection IDs. |
| Tokens are excluded from projection payloads | PASS | Viewport contract tests passed; headed and provider journals contained no bearer/API token fields. |
| Missing authority fails closed | PASS | Headed launch rendered “Authorization required” and ended `interrupted`; no local Approve action was exposed. |
| Wrong scope fails closed before provider admission | PASS | `company_os:tools` was rejected for governed task work; run journal ended `interrupted`; provider journal gained no new intent. |
| ACP lifecycle and scope propagation | PASS | `scripts/company-os-acp.test.sh` passed; focused `hsm-agent-cli` ACP tests passed 8/8. |
| Operator cancellation | PASS | The visible stop control ended the selected turn as `interrupted`; its provider record has intent only, with no accepted/finish record. |
| Provider evidence privacy | PASS | Provider journal keys are limited to schema/kind/session/turn/attempt/idempotency key and request/response SHA-256 hashes. |
| Cross-device cache/sync path | PASS | The repaired committed smoke synchronized space/chat data, remote command queueing, host execution, assistant result, and working-to-idle status through the local edge. |
| Restart persistence | PASS | Relaunch restored the prior prompts, policy failures, interrupted runs, and blank completed-response states from the same local journal. |
| Approval/evidence/diff presentation contracts | PASS in tests only | Viewport tests cover approval panels without local Approve, evidence/diff mapping, redaction, and governance-first ordering. No live signed approval re-entry was performed. |

## Issues

### Issue #1: Authorized turns complete but assistant output is discarded

**Status:** Fixed and regression-tested on 2026-08-16.

| Field | Value |
|-------|-------|
| **Severity** | High |
| **Category** | Functional |
| **Surface** | Native Company OS policy chat |

**Description:**
With a complete ephemeral `company_os:tasks` authority handoff, safe prompts reach the provider. The provider journal records `provider_intent`, `provider_accepted`, and `provider_finish`, while the desktop run journal records `sessionStarted`, `assistantMessageCompleted`, and terminal `done/completed`. No `textDelta` is written, and the headed UI leaves the assistant area blank. This reproduced on three completed prompts and persisted across restart.

The read-only code trace identifies the seam precisely: `ProviderTurnExecutor` returns the non-empty final message; the core emits it only as `RunCompleted.final_message`; the ACP worker emits chunks only for `AssistantDelta` or `AssistantMessage`. It never maps `RunCompleted.final_message` to an ACP chunk.

**Steps to Reproduce:**
1. Launch the native desktop with a verified company, principal, and `company_os:tasks` scope.
2. Submit a safe prompt such as “Return exactly: COMPANY OS DESKTOP AUTHORIZED PATH OK.”
3. Wait for the run to finish.
4. Compare the provider evidence, desktop journal, and rendered chat.

**Expected Behavior:**
The provider's non-empty assistant message is emitted as an ACP content chunk, journaled as text, and rendered in the chat.

**Actual Behavior:**
The provider and desktop both mark the turn complete, but the UI and desktop journal contain no assistant text.

**Evidence:**

MEDIA:/Users/cno/hyper-stigmergic-morphogenesisII/dogfood-output/company-os-desktop/screenshots/02-authorized-response.png

Relevant code:

- `crates/hsm-agent-transport/src/executor.rs:395` returns `response.message`.
- `crates/hsm-agent-core/src/agent.rs:383` places it in `RunCompleted.final_message`.
- `crates/hsm-agent-cli/src/lib.rs:800` reads only `content`/`text` and emits only `AssistantDelta`/`AssistantMessage`.

**Resolution:** The ACP observer now reads `RunCompleted.payload.final_message`
and emits it as an `agent_message_chunk` when no assistant text was already
streamed. The real ACP stdio regression test proves the provider's exact text
arrives before `end_turn` and preserves delta/full-message deduplication.

---

### Issue #2: Committed E2E smoke still builds and launches the old `zeron` binary

**Status:** Fixed and regression-tested on 2026-08-16.

| Field | Value |
|-------|-------|
| **Severity** | High |
| **Category** | Functional / Developer Experience |
| **Surface** | `external/company-os-desktop/scripts/e2e-smoke.sh` |

**Description:**
The package and binary are named `company-os-desktop`, but the committed smoke script still runs `cargo build -p zeron` and launches `target/debug/zeron`. After dependencies were installed, the smoke failed at this stale package name. A manual corrected invocation using `company-os-desktop` passed the full two-device scenario, proving the underlying flow works and isolating the defect to the script.

**Steps to Reproduce:**
1. Install the edge package dependencies.
2. Run `bash scripts/e2e-smoke.sh` from the desktop fork.
3. Observe Cargo fail to find package `zeron` (or the script later look for `target/debug/zeron`).

**Expected Behavior:**
The committed smoke builds and launches the rebranded `company-os-desktop` package/binary.

**Actual Behavior:**
Lines 94 and 96 use the obsolete package and executable names.

**Evidence:**

No UI screenshot; command failure and source inspection. Relevant lines: `external/company-os-desktop/scripts/e2e-smoke.sh:94` and `:96`.

**Resolution:** The smoke and adjacent demo now build and launch
`company-os-desktop`. They derive the actual artifact directory from Cargo
metadata, so a parent workspace target override cannot produce a false
“executable not found” failure. The committed smoke passed the complete real
two-device scenario.

---

### Issue #3: E2E smoke does not preflight edge dependencies and waits after Wrangler has already failed

**Status:** Fixed and regression-tested on 2026-08-16.

| Field | Value |
|-------|-------|
| **Severity** | Medium |
| **Category** | Functional / Developer Experience |
| **Surface** | Packaged E2E smoke |

**Description:**
On the clean fork checkout, the smoke started Wrangler without installed edge dependencies. Wrangler immediately failed to resolve `jose`, `loro-protocol`, and `loro-crdt`, but the script continued polling `/health` until timeout instead of detecting that the edge process had exited and reporting the dependency problem immediately.

**Steps to Reproduce:**
1. Use a checkout without `edge/node_modules`.
2. Run `bash scripts/e2e-smoke.sh`.
3. Observe the edge process fail on unresolved imports while `wait_for` continues until timeout.

**Expected Behavior:**
The smoke either installs dependencies as part of its documented setup or fails immediately with a direct dependency/process-exit error.

**Actual Behavior:**
The failure is delayed and presented as a health timeout.

**Evidence:**

No UI screenshot; Wrangler import errors and the polling loop at `external/company-os-desktop/scripts/e2e-smoke.sh:61-70`.

**Resolution:** The smoke validates required commands and `edge/node_modules`,
uses `npx --no-install wrangler`, and watches the edge and engine PIDs while
waiting for health/IPC. Missing dependencies and early process exits now fail
immediately with direct diagnostics.

---

### Issue #4: Harness login-shell fallback test panics deterministically

**Status:** Fixed and regression-tested on 2026-08-16.

| Field | Value |
|-------|-------|
| **Severity** | Medium |
| **Category** | Functional / Test Reliability |
| **Surface** | `zeron-harness` shell environment resolution |

**Description:**
`cargo test -p zeron-harness` consistently reports 44 passed and 1 failed. `shell_env::unix::tests::falls_back_when_interactive_attempt_hangs` panics at `shell_env.rs:330` by unwrapping `None`. An isolated rerun with backtrace failed identically, so this is deterministic rather than sandbox noise.

**Steps to Reproduce:**
1. Run `cargo test -p zeron-harness`.
2. Observe the fallback test wait for the simulated interactive-shell timeout.
3. Observe `Option::unwrap()` panic at line 330.

**Expected Behavior:**
After the interactive attempt times out, the non-interactive fallback returns `/zeron-test/fallback/bin:/bin` within five seconds.

**Actual Behavior:**
The fallback returns no snapshot path and the test panics.

**Evidence:**

No UI screenshot; deterministic test output and `external/company-os-desktop/crates/harness/src/shell_env.rs:318-340`.

**Resolution:** The shell probe invokes `/usr/bin/env` absolutely, so login
startup files may replace `PATH` without preventing environment capture. The
previously failing fallback fixture and the full harness suite now pass.

---

### Issue #5: macOS build emits substantial warning and future-incompatibility noise

**Status:** Fixed and regression-tested on 2026-08-16.

| Field | Value |
|-------|-------|
| **Severity** | Low |
| **Category** | Console / Build Quality |
| **Surface** | Native workspace build |

**Description:**
The full native workspace test run (with the deterministic shell fallback test skipped) passed, but emitted 34 `unexpected cfg cargo-clippy` warnings from macOS Objective-C macros, one unused `Result`, one unused test variable, and future-incompatibility warnings for `block 0.1.6` and `proc-macro-error2 2.0.1`.

**Expected Behavior:**
The supported macOS build is quiet enough that new actionable warnings are visible and dependencies do not carry known future-incompatibilities.

**Actual Behavior:**
Warning volume obscures new signal and points to future compiler upgrade risk.

**Evidence:**

No UI screenshot; native workspace test output.

**Resolution:** The UI crate now declares only the legacy `objc` macro's
`cargo-clippy` cfg as expected, preserving validation for every other cfg. The
archived `block 0.1.6` and `proc-macro-error2 2.0.1` sources are replaced by
revision-pinned, source-compatible forks containing the exact compiler-guided
compatibility fixes. The macOS warning contract and a clean desktop build pass
without either warning class.

## Issues Summary Table

| # | Title | Severity | Status | Surface |
|---|-------|----------|--------|---------|
| 1 | Authorized turns complete but assistant output is discarded | High | Fixed | Native policy chat / ACP |
| 2 | Committed E2E smoke uses old `zeron` names | High | Fixed | E2E script |
| 3 | E2E smoke lacks dependency/process preflight | Medium | Fixed | E2E script |
| 4 | Harness fallback test panics deterministically | Medium | Fixed | Harness |
| 5 | macOS build warning and future-incompatibility noise | Low | Fixed | Native workspace |

## Verification Record

| Command / probe | Result |
|-----------------|--------|
| `cargo test -p company-os-viewport` | PASS: 10 passed, 0 failed. |
| Full `hsm-agent-cli` suite | PASS: 18 passed, 0 failed, including the new ACP stdio/provider regression. |
| `cargo test -p zeron-harness` | PASS: 77 passed, 9 ignored, 0 failed, including the former fallback panic. |
| `env RUSTC_WRAPPER= cargo test --workspace -- --skip shell_env::unix::tests::falls_back_when_interactive_attempt_hangs` | PASS across the native workspace after excluding the known panic; approximately 858 tests passed and 17 credential/network/benchmark tests were ignored. |
| `bash scripts/company-os-acp.test.sh` | PASS. |
| `env RUSTC_WRAPPER= bash scripts/cargo-reliable.sh test -p hsm-agent-cli acp:: --lib` | PASS: 8 passed, 0 failed. |
| `bash scripts/e2e-smoke.sh` before edge install | FAIL: missing `jose`, `loro-protocol`, and `loro-crdt`. |
| `bash scripts/e2e-smoke.sh` after `npm ci` | FAIL: stale `zeron` package/binary names. |
| `bash scripts/e2e-smoke-contract.test.sh` after repair | PASS. |
| `bash scripts/e2e-smoke.sh` after repair | PASS: distinct devices, space/chat sync, remote command queue, host execution, assistant result sync, working-to-idle round trip. |
| `bash scripts/macos-warning-contract.test.sh` | PASS: no legacy Objective-C cfg or future-incompatibility warning. |
| `RUSTC_WRAPPER= CARGO_TERM_COLOR=never cargo build -p company-os-desktop` | PASS with zero warnings. |
| `git diff --check` (root and desktop fork) | PASS. |
| `node scripts/shared-tree-doctor.mjs --attribute` | PASS with 0 fatal issues and 4 pre-existing untracked-migration warnings. |
| `bash scripts/agent-red-squigglies.sh` | Exit 0 with one browser-harness reminder from concurrent onboarding/public-front-door changes outside this repair scope; no fresh browser smoke is claimed. |
| Headed missing-authority probe | PASS (fail closed). |
| Headed wrong-scope probe | PASS (fail closed before provider intent). |
| Headed authorized prompt | FAIL: completed with no assistant content displayed or journaled. |
| Headed stop-control probe | PASS: terminal `interrupted`; no provider accepted/finish receipt for cancelled turn. |
| Headed restart/persistence probe | PASS: conversation and terminal states restored. |

The first full-workspace attempt inside the sandbox was not a product failure: `sccache` access and loopback binding were denied. It was rerun outside the sandbox with `RUSTC_WRAPPER=`; the result above is from that rerun.

## Testing Coverage

### Tested

- Native launch and visible recovery UI.
- Missing, complete, and insufficient authority handoffs.
- Company/principal/scope propagation and fail-closed admission.
- Absence of a desktop-local approval action.
- Safe authorized provider dispatch and durable hashed receipts.
- Completed, denied, errored, and interrupted terminal states.
- Stop-control cancellation and provider-side non-completion evidence.
- Local journal persistence across restart.
- Viewport redaction, cache-only authority, stable projection IDs, approval/evidence/diff mapping, and governance-first ordering through tests.
- Full native workspace behavior, focused harness tests, root ACP tests, and two-device sync.

### Not Tested / Evidence Gaps

- Real Company OS login or principal-token verification. The authorized headed run used ambient `HSM_ACP_VERIFIED_*` values to exercise the trusted-host contract; it does not prove authentication end to end.
- Real PostgreSQL ledger-backed company/task projections in the desktop.
- Real signed approval creation and re-entry from the Company OS authority.
- Live evidence, receipt, exception, and proposed-diff events produced by actual governed tool work.
- Destructive, financial, external-message, or other high-risk mutations.
- External authenticated agent CLIs.
- iOS client behavior.
- Packaging, signing, notarization, installation, update, and rollback flows.
- Accessibility semantics and keyboard traversal beyond prompt entry/Return; the webview did not expose its internal controls through the macOS accessibility tree.
- Sustained performance, memory pressure, offline recovery, and network partition chaos testing.

### Remaining Evidence Blockers

- A real signed approval flow requires the running Company OS authority and an explicitly scoped QA task; this test intentionally did not fabricate or bypass that authority.
- Real ledger-backed projections, packaging/signing/notarization, accessibility, sustained performance, and network-partition behavior remain unverified as listed above.

## Additional Evidence

Missing-authority fail-closed UI:

MEDIA:/Users/cno/hyper-stigmergic-morphogenesisII/dogfood-output/company-os-desktop/screenshots/01-launch.png

Cancellation terminal state:

MEDIA:/Users/cno/hyper-stigmergic-morphogenesisII/dogfood-output/company-os-desktop/screenshots/09-cancelled-run.png

Restarted persisted conversation:

MEDIA:/Users/cno/hyper-stigmergic-morphogenesisII/dogfood-output/company-os-desktop/screenshots/10-relaunch-persistence.png

Wrong-scope fail-closed UI:

MEDIA:/Users/cno/hyper-stigmergic-morphogenesisII/dogfood-output/company-os-desktop/screenshots/11-wrong-scope-denied.png

## Notes

- The provider evidence journal contained four intents, three acceptances, and three finishes after headed testing. The unmatched intent is the deliberately cancelled run. The wrong-scope denial created no provider intent.
- The native run journal retained both old launch failures and later authorized results. This is useful audit evidence, although the UI surfaces stale historical error cards prominently after restart.
- The engine logged that it dropped a harness-emitted `InputRequested` with an unknown ID for Company OS authorization. The visible link/text recovery path still failed closed, and no local approval was exposed.
- `edge/node_modules` was populated with `npm ci` for testing. No dependency manifest or lockfile change was made.
- Final drift checks: `git diff --check` passed; the shared-tree doctor reported 0 fatal and 4 pre-existing untracked-migration warnings. `agent-red-squigglies.sh` exited 0 with one warning that onboarding/public-front-door changes elsewhere in the shared worktree require a browser harness smoke; this dogfood task did not edit those surfaces, so no unrelated browser smoke is claimed.
