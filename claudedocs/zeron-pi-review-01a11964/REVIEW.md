# Zeron / Pi Durable integration review — 2026-10-08

## Canonical main integration — completed

Backend canonical main is now `7864f6fe4de5fe3a4ff981ada628eb5c843b56ff` and contains reviewed commit `6733a1aa` as an ancestor. Native canonical main is `7b291b2f2bb4bb7a3e3914387996cd20f9be49b5` and contains reviewed commit `74c229be` as an ancestor. Both canonical checkouts are clean. Their paths are `/private/tmp/hsm-market-integration-20261008` and its `external/company-os-desktop` child. The original dirty shared checkouts remain on their existing branches with their edits preserved. No push or deployment occurred.

Backend integration preserved main's newer TOML-aware formatter and authority classifications. The inventory now traces the exact live-human `true` wrapper through the shared SQL and its expiry parameter; the separate standing-grant expiry policy cannot prove a new write. The focused public CLI regression passed with the fix and failed with main's previous checker. The complete inventory reports exactly main's existing single application-route lock-lifetime finding, zero additional findings and zero undiscovered locks; the full inventory test suite remains blocked by that existing baseline finding.

Final Pi Durable suite: **104 tests across 10 files passed**, zero failures/skips. Typechecking passed. Initial integration runs reached stale governance/world response assertions; these were corrected to describe the refused call while preserving earlier completed receipts. No production Rust changes were needed: all 19 previously verified source/harness hashes remain identical. This run used the preserved task-owned dependency cache (Cloudflare Vitest plugin 1.3.6); main's package/lockfile declaring 1.3.7 were preserved unchanged. A fresh locked dependency installation was not run.

Backend merge hooks passed merge conflicts, case conflicts, large files, TOML, gitleaks and rustfmt. YAML, JSON, Ruff, shellcheck and console oxlint were skipped for no applicable files. Doctor passed with zero fatal/warning findings. Drift guard exited zero; console TypeScript was skipped for absent dependencies. The earlier Rust/full-feature verification limits below still apply; no new whole-product Rust build was run for this merge.

Native main already contained equivalent controls and routing plus newer fixes. Its integration records ancestry and preserves main's exact source tree `b81beeba984a510f5998776e818adbabc2c2339d`; all hooks were skipped because the merge changed no files. No rebuild was run for that identical tree. An initial merge based on the older feature parent exposed formatter failures in 14 existing main files; it was aborted without modifying those files. Integration was then based on main and had an empty file delta, with normal commit hooks and no bypass.

## Completed integration

Zeron bot and team rooms dispatch Company OS tasks. Each selected bot executes its own assigned task/run through the Pi Durable adapter. Its Durable Object uses immutable company and agent UUIDs. Pi Durable owns checkpoints and OptChat memory; Company OS owns live identity, assignment, cancellation, oversight and effect policy. Human owners configure existing bot bindings; owners/admins can read the tenant roster without exposing private adapter configuration.

Native World permissions provides bounded grants, budgets, exact approvals and eligible undo. Reads and simulation can run automatically; writes require a matching grant or exact approval. Approved continuations revalidate authority and resume the same run. Completed approved calls replay stored receipts; ambiguous effects stop for review. Forged continuation flags are stripped before dispatch. Pending approvals do not create inference spend.

## Cache preservation

Stable bot identity preserves SQLite history, the summary tree and saved OptChat view across rename, reconnect and team changes, provided the Durable Object namespace and deployment identity remain stable. Legacy name-keyed histories remain intact in their original lane; they are not silently migrated into UUID-keyed objects.

Provider prompt-cache reuse remains conditional on matching model/account, instructions, tools and prefix, and provider retention. Durable memory is not a persisted provider KV cache. The reviewed implementation does not fully implement Taelin's reference algorithm: documented gaps include context ceilings, pair aging, compactor context/tools, cache markers and concurrent-request coordination. No live cache-hit measurement was performed. See docs/company-os/OPTCHAT_CACHE.md and ZERON_PI_DURABLE_BOTS.md in the backend commit.

## Commits

- Earlier policy/cache: cb55bd715f117800aed31a10c6e912ce9d2cde68.
- Backend/Pi: 6733a1aaa3a49b8a1f027d0a468fd5cecbb2ee48, branch codex/tiered-world-call-grants, /private/tmp/tiered-world-call-review. 34 files, 3594 additions / 83 deletions.
- Native Zeron: 74c229be771a08439772dde3b9acb62f171e3d1d, branch codex/zeron-pi-bot-controls, /private/tmp/zeron-native-own-commit-01a11964. Seven files, 891 additions / 26 deletions.

Both commits isolate this work from unrelated shared-checkout edits. Reviewable binary-capable patches are preserved in the parent claudedocs directory. No push or deployment occurred.

## Verification

- Final public PostgreSQL HTTP suite: **24 passed, zero failed or ignored**, using the supported core + living-world + external-adapters + execution-lanes composition. Scoped compilation passed. All 19 frozen source/harness hashes remained unchanged.
- Counterfactual guard removals reached seven intended failures in group A and five in group B. Additional forged-flag and outbound-continuation assertions also went red. Exact source restoration was verified before the final green run. An incorrect private-config assertion was corrected; it is not counted as a regression proof. A temporary restoration collision was detected and repaired from frozen source bytes.
- Default/full library typecheck: **incomplete**, stopped only its owned processes when storage crossed the required reserve after reaching root typechecking. Full-product code-generation attempts stopped at the unchanged disk guard before tests. Neither is reported as a pass.
- Pi Durable: full suite **101 tests across 10 files passed** before the final receipt-replay changes. Afterwards, **seven focused approval tests and typechecking passed**, with seven red/green proofs.
- Native Rust 1.97 engine/UI compilation passed. Two focused production transport tests passed and passed again from the preserved binary. Full desktop crate test attempts stopped at the disk guard before execution.
- Mutation-auth inventory: scoped correction removed three Pi wake classification errors; the complete inventory still fails with **22 unchanged errors outside this scoped change**.
- Shared-tree doctor passed: zero fatal conditions and zero warnings. Drift guard exited zero with one warning; Company Console TypeScript was skipped because that isolated checkout lacks its dependencies.
- Backend hooks passed: merge conflicts, case conflicts, large files, TOML, shellcheck, gitleaks and rustfmt. YAML, JSON, Ruff and console oxlint were skipped for no applicable staged files.
- Native hooks passed: merge conflicts, case conflicts, large files, gitleaks and rustfmt. YAML, TOML, JSON, Ruff, shellcheck and console checks were skipped for no applicable staged files.

No live desktop-to-Worker end-to-end run or live provider call was performed. Logs, source-hash reports, counterfactual reports and transport provenance are preserved in verification/ beside this report.

## Space cleanup

Only verified task-owned scratch was removed or relocated. Stopped owned PostgreSQL fixtures and an inactive dedicated native Cargo cache were removed after ownership/liveness checks. Native source, harness, provenance and executable evidence were preserved before cache removal. An inactive prior backend executable was relocated with matching SHA; the old path remains an alias. Obsolete owned metadata was removed with recorded ownership checks. Active runtime caches, unrelated builds, shared history and unrelated dirty files were preserved. Concurrent builds and swap make aggregate free-space attribution uncertain.
