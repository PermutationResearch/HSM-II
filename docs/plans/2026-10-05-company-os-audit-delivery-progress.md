# Company OS audit-to-delivery progress

Date: 2026-10-05, America/Toronto  
Status: in progress; this is implementation evidence, not a release approval.

This records execution slices of the [audit-to-delivery plan](../../.hermes/plans/2026-10-05_120000-company-os-audit-to-delivery.md). The supplied review ends at section 230; sections 231–238 remain unavailable.

## Candidate snapshot

- Source revision: `565e66874b1660d4ffa50a5e1c238ba6cd8b2ab2`.
- The `company-os-sdk` nested repository is at `f1b663bdbc59737a7f4e18c67064b1760d753f05` with this slice uncommitted inside it; the root gitlink has not advanced. Review its diff with `git -C company-os-sdk diff` and its two new tests with `git -C company-os-sdk status --short`.
- Current migration head: `20261005010000__company_surface_event_recovery.sql`. The audit’s earlier migration inventory is stale for this checkout.
- The active deployment profile, model/provider identity, and runtime lanes for Velora have not been recorded or exercised. No candidate is certified.
- Existing unrelated working-tree edits are preserved in `docs/company-os/COMPANY_SURFACE_RUNTIME.md`, `scripts/company-os-gateway-postgres-schema-e2e.sh`, and `tests/fixtures/company_os_surface_runtime_live_e2e.sql`.
- The Rust dependency cache was verified and moved to `/Volumes/HSMAuditBuildCache/deps`, backed by `/Volumes/LaCie/hsm-audit-build-cache-20261005/cache.sparsebundle`. `target/debug/deps` is a symlink to that mounted APFS volume. The full copy check passed for 10,636 files: identical path inventory, types, modes, modification times, symlink targets, and SHA-256 content. The verification manifest is on the LaCie volume. Keep the image mounted for Cargo builds.

Relevant candidate digests (SHA-256):

| File | Digest |
|---|---|
| `src/company_os/agent_oversight.rs` | `bc2c2bd86f046585cc268df2f0f19b300cea6579d44e0b3b6dc52c53788019e0` |
| `company-os-sdk/openapi/company-os.openapi.yaml` | `ad061f8e3348dff7c3b39bf96d34a435d64dc78f438e0d8a67983e3958a77489` |
| `company-os-sdk/python/company_os_sdk/client.py` | `30d4b4e4842f0aa4618fb10d8fb2bbbeea125e061ff443ba4de99e4031a38c7d` |
| `company-os-sdk/typescript/src/index.ts` | `d5ef5136784e0d1ec78810ff7c9b2e2207465505c0b69dda18e9dc562fdbe11a` |
| `services/company-os-mcp-server/src/client.ts` | `0ba7c5c2afc0553258f4b6d402a0f8399693cd9619aa8d6c5b621e95296c4740` |
| `services/company-os-mcp-server/src/tool-definitions.ts` | `d3e310fd0802adab439a6d13ad3b4d41c26e02cae7bc34c0ff722a09187c03ef` |
| `src/company_os/external_adapter.rs` | `afa8d3bf7c13201be2d4a5e75ce252fec75e7454dcc2a187bca630f9ae265f3a` |
| `src/company_os/tool_call_approvals.rs` | `68fa44c383bd37260c915474b0258c0abb2bd5ca4a8aa19c5deb8645b07b75d0` |
| `src/company_os/tool_call_approvals/authority.rs` | `446598432ba75b5cd111583354775e7103ca400897d859b6e27a21edb820fe83` |
| `src/company_os/tool_call_approvals/authority_tests.rs` | `fdd84e9506c99022e32684fd44c910af81341c06138244b6a227616917822776` |
| `src/communication/mod.rs` | `932c434140ef921b4d95f8b9c997ff2612c51da7fd2c853e9c2ef15327929808` |
| `web/company-console/scripts/run-story-surface-contract.test.mjs` | `cb17253dff4538ee8cac0da1831b19166f1b51ac8c0412c43f7a7e43ef745da6` |
| `config/company-os-canonical-authority-matrix.v1.json` | `fca9b25b15e36803e095af805d8f1c4d18ceee569a775c32bcca980dbc0662b8` |
| `config/company-os-service-objectives.v1.json` | `e8c4ae6d49c70bb7a849c46c02ff14dd761e89c7786eea30fc497faed714aba6` |
| `packs/gestion-velora-property-management/BOARD_MINUTES_HANDBOOK.md` | `73d069eababe3a65eea374c62db96b829f1182ba3287d69d8d153e13100defe4` |

## Revalidated findings and changes

Runtime direction is settled: keep the event-oriented `RuntimeSession` as the thin canonical reference runtime, with ordered events, cancellation/draining, a single driver-owned terminal, and typed-result agreement. Company OS owns the surrounding authority, context, effects, and receipts; authenticated adapters let other harnesses consume those contracts. This aligns the delivery plan with audit sections 69–70 and [One Runtime API](../company-os/ONE_RUNTIME_API.md); it is not an open option to revisit during this delivery.

Approval consumption rechecked grant expiry and exact-call identity, but did not recheck whether its human decider had become model-driven or had lost a declared owner role. The current slice reuses the existing principal and owner policy checks when consuming the grant. A grant that fails revalidation is expired, a reason-coded `tool_call_approval_grant_refused` event is written in the transaction, and the call receives a fresh pending approval. The replacement request preserves its prior `required_authority`, so refreshing cannot widen who may decide it.

This does not establish universal membership or token-revocation revalidation. Request creation still does not derive owner restrictions for every effect class. The new Rust regressions cover loss of owner standing and a human principal becoming model-driven; neither test has executed yet.

Cancellation is present in several runtime lanes. The external-runner event path now checks `agent_runs.cancel_requested_at` under its existing run lock before admitting a fresh claim. A stopped claim returns a conflict without acquiring ownership, and the caller records a reason-coded task refusal receipt after the failed transaction has rolled back. Taskless runs use a governance refusal receipt. The guard applies only to new claims so already-dispatched runner reports retain their settlement path. A focused SQLx regression asserts the refusal, unchanged claim owner, and receipt; execution remains unverified until the test harness runs.

`src/communication/mod.rs` also had a unit test that included `src/main.rs`, which is absent from `HEAD`, and asserted for a legacy simulator route absent from current source. That obsolete assertion prevented the root test crate from compiling and was removed; the current Company OS/AgentChat boundary test remains.

The already-mounted `GET /api/company/companies/:company_id/context/resolve` operation is now described in public OpenAPI and accessible through `resolve_context` (Python), `resolveContext` (TypeScript), and the read-only `company_os_resolve_context` MCP tool. These clients forward only `task_id`, `query`, and `phase`; the server derives actor role and applies its policy budget. The MCP adapter uses the existing company-bound principal client and refuses a mismatched company before HTTP. Its tool is available in the standalone MCP catalog; this slice does not expand the remote broker's default scope. The SDK and MCP transport tests use mocked responses, so they do not prove live HTTP authorization, resource ACLs, revocation, or context sufficiency.

The SDK now includes `examples/python_context_and_story.py`, a read-only script that retrieves bounded context for an existing task and, when given an existing governed run ID, reads its server-authored run story. It requires an explicit API token. This demonstrates the client handoff points but does not execute a harness or prove a receipt was produced in a live run.

The context route previously used a principal resolver that could fall back to an unscoped actor under an explicit company policy opt-out. It also read the policy role from a missing governance field, making the role effectively `worker`. The route now requires a live company-agent token, checks `company_os:memory` for search and both `company_os:tasks` and `company_os:memory` for a task projection (which includes shared memory), and obtains the role from the authenticated active agent. A route regression was added for missing, unscoped, cross-company, and revoked tokens, plus successful scoped task context. This is company/delegation-scope enforcement; there is no canonical per-task or per-memory ACL to claim. Authentication and retrieval still use separate transactions, and live cache behavior remains unverified.

## Verification evidence

| Check | Result |
|---|---|
| Console run-story model and surface tests | **13 passed.** A temporary mutation bypassing production disposition validation made the unknown-disposition test fail with “Missing expected rejection”; the production file was restored and the suite passed. |
| `python3 company-os-sdk/scripts/check_contract.py` | **Passed:** 45 important operations covered. |
| Current-slice SDK contract and TypeScript build/typecheck | **Passed:** 46 important operations covered; TypeScript build and typecheck passed. OpenAPI YAML parsed with Ruby. |
| Python and TypeScript context transport tests | **Passed:** 3 Python and 3 Node tests including existing defaults. Changing each client's context path to an invalid path made its new request test fail; the route was restored and tests passed. |
| Read-only context/run-story example | Python bytecode compilation and `--help` passed. No live run or credentialed request was exercised. |
| MCP context transport and package suite | **Passed:** focused client, operating-contract, and tool-contract suite 54/54; full package suite 206/206 with local loopback access. Changing the MCP context path to an invalid path made the new client test fail, then the route was restored and the suite passed. The first full-suite attempt in the sandbox failed because HTTP tests could not bind `127.0.0.1` (`listen EPERM`); it was rerun with loopback access. |
| `node scripts/gestion-velora-lighthouse.mjs --validate` | **Passed:** 10 cases, 3 arms. This validates preparation only, not customer value. |
| `bash scripts/cargo-reliable.sh check --lib` | **Passed** in 4m15s. |
| Current-slice `bash scripts/cargo-reliable.sh check --lib` | **Passed** in 3m55s with external-cache write permission. The first sandboxed attempt failed with `Operation not permitted (os error 1)` while writing through `target/debug/deps`. |
| Context admission `bash scripts/cargo-reliable.sh check --lib` | **Passed** in 8m32s with mounted-cache write access. The first sandboxed attempt could not write a dependency file through `target/debug/deps` (`Operation not permitted`). |
| `bash scripts/cargo-reliable.sh check --lib --tests` | **Interrupted, exit 130.** The root test-target compile remained active for over 20 minutes without a diagnostic or completion; it was stopped. It did not establish that the new test compiles. |
| `bash scripts/agent-red-squigglies.sh` | **Passed.** |
| `node scripts/shared-tree-doctor.mjs --attribute` | **Passed:** 0 fatal issues, 0 warnings. |
| `git diff --check` | **Passed.** |
| Current-slice diff, drift, and shared-tree checks | Root and SDK `git diff --check` passed; shared-tree doctor found 0 fatal/0 warning. The drift guard exited 0 with one warning about `services/companyos-durable/README.md` using npm in a bun workspace, an unrelated concurrent edit. |
| Focused Rust authority and external cancellation tests | **Not run.** Earlier authority-test attempts found and then removed a stale `src/main.rs` include, but the monolithic root test link remained active for over 30 minutes without reaching SQLx tests; those attempts were stopped with exit 143. An external `TMPDIR` did not shorten the link. This turn's compile-only test check also did not complete. The Rust regressions and remove-fix/red/restore/green proof remain outstanding. |
| Context authorization route regression | **Test target compiled** as part of `bash scripts/cargo-reliable.sh check --lib --tests` in 34m18s, with 31 crate warnings and no errors. The SQLx route test itself did not run: the local PostgreSQL service had no response on its configured socket or TCP port, and the Docker daemon was unavailable. Red/green proof remains outstanding. |

No live Company OS smoke, disposable external-effect sink probe, customer experiment, release gate, or Beads mutation was run. Source observations and passing preparation checks do not certify those behaviors.

## Remaining gates

- Run the two focused SQLx approval regressions and prove each fails with consumption revalidation removed, then restore the implementation and rerun.
- Run the focused external-runner cancellation regression, including remove-fix/red/restore/green proof. Verify the admitted HTTP route as well as the pool wrapper when a runnable Rust test harness is available.
- Run the context authorization SQLx regression on a disposable PostgreSQL cluster, prove it fails with the new admission gate removed, restore the gate, and rerun. Verify context resolution through live authenticated HTTP and the selected SDK/MCP adapter against populated allowed, forbidden, revoked, and cross-company data. Define and enforce any required per-resource ACL, then check cache freshness and policy-budget behavior before claiming M2 complete. Run the read-only example with a real governed harness run and inspect its receipt once the supported lane and credentials are pinned.
- Record the actual Velora profile, provider/model, supported runtime lanes, operator, private cases, reviewer, credentials, and disposable sink before the customer comparison.
- Independent release verifier and backup/on-call owners remain unassigned. Shared hosting and packaged desktop qualification remain closed until their separate tenant, lifecycle, recovery, security, and operational gates are evidenced.
- Reconcile the missing audit sections 231–238 when supplied.

No Beads issue was closed or mutated. Continue implementation sequentially; do not treat these local compile and preparation results as a release candidate.

## M0 revalidation — 2026-10-06

Static source reading of the working tree on `integrate/p0-consolidation` (6 commits ahead of `main`). Nothing was built or run. The winning P0 lineages `fix/cos-delta-p0s`, `fix/cos-review-gaps-2026-10-01`, `fix/red-ci-gates` and `fix/cli-human-grants` are all ancestors of HEAD. Key lines were spot-checked by hand after subagent reads.

| P0 | Status | What holds | Remaining gap |
|---|---|---|---|
| P0-1 human decides | PARTIAL | Tool-call decisions now require a live, device-authorized `human_membership` token; the exact token and membership are rechecked at consumption from the immutable decision receipt. Self-approval is refused by requester identity. | `required_authority` still has no production writer derived from effect class (only copied from a prior grant). Other approval tables still need their own positive human-membership audit. |
| P0-2 sends need approval | CLOSED for `external_mutation` | Catalog derives the effect class from the target (`tool_catalog.rs` `native_tool_contract`; `integration_executor.rs`), and `governed_effect.rs:371` sends `external_mutation` through `admit_approval_tx`, the same core as the native path. | Gate is an exact-string match: `notification`, `code_execution`, `unclassified_mutation` rely on `registry.execute`, whose ledger use depends on `model_gateway::peek_active()` (unverified on the HTTP route). |
| P0-3 humans grant autonomy | PARTIAL | Override and preference writes refuse model-driven principals; preference updates are limited to the owning principal (`hitl_scheduler.rs:472`, `:789`, `:905-929`). | Learned flips still apply after three overrides without a propose/approve step. Unsigned human overrides remain accepted by default. |
| P0-4 reviewed instructions | PARTIAL | Only promoted overlays render (`agents.rs:2566-2579`); generic notes reject reserved labels (`http_tasks.rs:843`); promotion needs a recorded proposal, digest match, distinct verifier, and now refuses model-driven company-agent verifiers. | The route still identifies the reviewer through a company-agent token rather than a human-membership identity, so it cannot establish person-level separation across identity types. |
| P0-5 stop means stop | PARTIAL (remote enforcement) | One primitive: `run_cancellation.rs` stamps `cancel_requested_at` over run trees or the company; the kill switch (`admission_control.rs:647-696`) cancels all live runs in one transaction with one receipt. External adapter rejects fresh claims and returns `cancel_requested` on accepted progress/completion so dispatched work can settle. | A remote runner can ignore the stop signal; Company OS cannot recall an effect it already performed. |

Smallest open slices, in the order recommended:

1. **P0-3 learned autonomy** — add a propose/approve step before learned preference flips and decide whether overrides require device-signed human evidence.
2. **P0-4 human identity** — accept a human-membership verifier and establish person-level separation from the recorded proposer.
3. **P0-1 authority derivation** — derive `required_authority` from effect class and extend the positive human-membership audit to the remaining approval families.

Beads read (no mutation): `hsm-th1.8` open, blocked by `hsm-b3he` (CI billing), `hsm-verified-local-identity-ledger-convergence-tbh`, `hsm-first-observed-si-cycle-9soq`. `hsm-th1.8.3` (Velora) is blocked by `.8.1` (smoke green) and `.8.2` (eval matrices). `hsm-harness-known-gaps-tmdw.7` (one cancellation tree) is blocked by `tmdw.1`, `tmdw.3` and `hsm-live-session-attach-8d9e`; this revalidation suggests most of its lane work has already landed.

Velora external prerequisites (none are in Git): ten selected board-meeting records in private storage with stable input refs; a frozen bundle (language, prompt, rubric, case order); one operator per arm; one blind reviewer who ran no arm; pinned model/settings, budgets and retry policy matched across agent arms; the Company OS arm path (`company_os_attended_external_runner` or `company_os_native_codex`); approved credentials; a disposable distribution sink. `node scripts/gestion-velora-lighthouse.mjs --validate` passed (10 cases, 3 arms) on 2026-10-06; this checks the definition only.

Blocker for every Rust gate on 2026-10-06: the internal disk was at 127–238 MiB free with swap at 9.1–9.2 of 9.7 GiB, while two peer sessions were compiling `external/company-os-desktop`. The test Postgres on 5499 was not running.

## 2026-10-06 implementation continuation

- Tool-call approval decisions require a live human-membership token, active membership and identity, active device authorization, and a matching authorization version. The immutable approval receipt preserves the token ID; consumption rechecks the same authority and any declared owner role. Grants without qualifying receipt evidence expire and require a new decision.
- Harness-overlay promotion rejects model-driven company-agent verifiers. Membership identities are not yet accepted by this route, so the distinction is only as strong as the company-agent identity model.
- External-runner cancellation already matches its documented contract: new claims are refused after stop; accepted progress/completion carries `cancel_requested` while dispatched work settles. No code change was needed for that lane.
- The continuation edits have not been compiled or tested. Local formatting, shared-tree, and drift checks remain; PostgreSQL-backed behavior remains unverified.
