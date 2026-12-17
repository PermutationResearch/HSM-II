# Exact root-owned cutover seam (prepared, not executed)

Final source: `/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout`,
tree `586a7c7c5b53ca9ec3781624b30b68c831702a0e`.

The existing read-only receipt uses LOGIN `company_runtime_login`,
`SET LOCAL ROLE hsm_company_runtime` inside `BEGIN READ ONLY`, then `ROLLBACK`.
All 493 versions/checksums/success flags match the final candidate baseline.
The readonly LOGIN has no ledger SELECT; do not add a grant or switch to an owner
for this inspection. `verify-ledger.mjs` accepts this exact role contract and
requires exactly 493 before and 494 after; unknown/duplicate/changed/failed rows
are refused. Synthetic 494 acceptance tests are not an operating application.

After the exact final full integration gate passes, root must stop/join the
operating desktop/API supervisors before this one forward migration. There is
no all-pending migrator in the application helper. The command is:

```sh
node apply-single-forward.mjs --apply-forward /opt/homebrew/opt/postgresql@16/bin/psql
```

It verifies the final tree/base/picks/complete `integration_verified` receipt
and generated SQL hash before reading the original protected migration LOGIN
connection. Credentials go only into a cleared child PG environment, never argv
or output. No runtime/admin fallback is allowed. The SQL:

1. Begins a transaction and assumes the existing migration-owner capability.
2. Takes the same advisory key SQLx computes for `hsm_company_os`, then an
   exclusive ledger lock, with bounded lock/statement timeouts.
3. Rechecks exact live 493-row baseline under that lock, including every version,
   success flag and checksum; refuses changed, missing or extra rows.
4. Applies only the hash-verified original `20261013110000` SQL. Its own schema,
   owner/RLS/index/policy/privilege checks remain intact.
5. Inserts one SQLx ledger row using SHA384 and SQLx's actual leading-space
   description ` desktop ui state recovery`, then verifies 494 rows and commits.

Generated SQL and receipt are `sole-forward-20261013110000.sql` and
`sole-forward-preparation.json`. The generated guard/bookkeeping SQL has not yet
been executed; the underlying forward SQL is part of the candidate's schema
verification. Failure before commit leaves an aborted transaction; closing the
connection rolls it back. A timeout near commit requires a fresh read-only
ledger inspection before any retry. After commit, keep the additive tables,
ledger and history: no automatic DROP or ledger deletion is a rollback.

Capture the actual post-application receipt:

```sh
node read-operating-ledger.mjs --read-ledger /opt/homebrew/opt/postgresql@16/bin/psql /Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/private-rollout-01a13466/operating-ledger-after.json
node prepare-runtime-config.mjs --plan
```

Then root may run the reviewed `prepare-runtime-config.mjs --apply`; it requires
the actual complete matching 494-row post-forward receipt. It exclusively
creates the ignored mode-600 candidate `.env` and cannot replace one. State and
auth remain `/Users/cno/.hsmii`; the provider file is referenced, not copied;
parent app code root remains the tested immutable checkout.

## Matched installer inputs

Invoke the installer **from the final candidate checkout** so its `HSM_ROOT`
and installed `Contents/Resources/hsmii-home` are that exact source. Explicitly
provide all of these root-owned inputs:

| Installer variable | Exact source |
| --- | --- |
| `COMPANY_OS_DESKTOP_SOURCE_ROOT` | `/Users/cno/hyper-stigmergic-morphogenesisII/external/company-os-desktop` (verify the tested desktop package/assets/version before packaging) |
| `COMPANY_OS_DESKTOP_BINARY` | Root's final tested owned desktop executable; do not select a similarly named unverified target. |
| `COMPANY_OS_CONSOLE_BINARY` | Final candidate's actually verified `checkout/target/company-os-commands/debug/hsm_console`; root must compare the final build receipt/hash. |
| `COMPANY_OS_RTK_BINARY` | Existing `/Users/cno/Applications/Company OS.app/Contents/Resources/bin/rtk` |
| `COMPANY_OS_RTK_LICENSE` | Existing `/Users/cno/Applications/Company OS.app/Contents/Resources/licenses/rtk/LICENSE` |
| `COMPANY_OS_RUNTIME_TARGET_DIR` | `/Users/cno/.company-os-desktop/runtime-target` |
| `HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS` | `20261013010000,20261013110000` explicitly; do not inherit the installed historical list. |

Run `bash <final-checkout>/scripts/install-company-os-desktop-app.sh --update`
with those exact environment settings. It stages and signs the bundle, compares
the staged API binary, then retains both old app and API as rollback artifacts
before publication. It does not prepare Node/MCP dependencies or typed wrappers;
those must already exist at the tested frozen code root. No install was run here.

Verify installed API/app hashes, code-root resource pointer, exact migration
allowlist, mode-600 private configuration, retained state/auth/key correspondence,
then launch through Finder and run native UI/core harness QA. A binary rollback
after ledger 494 is not proven compatible by retaining old files: revalidate old
binary migration provenance and the new allowlist first. Do not revert applied
history or claim the old binary opens until that compatibility is demonstrated.
