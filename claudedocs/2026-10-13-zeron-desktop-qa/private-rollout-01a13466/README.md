# Matched Finder rollout: private configuration plan

Do not run `--apply` until the final candidate's full integration gate passes.
This artifact is outside the frozen candidate and contains no credential values.
It does not install the app, start the API, query or modify the operating DB,
rotate keys, change binding files, or relocate history.

## Code and state

- Exact code root: `/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout`.
- Exact reviewed staged tree: `586a7c7c5b53ca9ec3781624b30b68c831702a0e` (C1–C7).
- API state and auth roots: existing `/Users/cno/.hsmii`.
- Existing runtime target: `/Users/cno/.company-os-desktop/runtime-target`.
- Preserve parent app `HSMII_HOME` and bundle `hsmii-home` as the tested code root.
  The generated private `.env` deliberately omits `HSMII_HOME`; C6 translates
  `HSM_COMPANY_OS_STATE_HOME` to `hsm_console --config`.
- Typed wrappers must compile from this exact code root, and the installed API
  must come from the verified candidate build. Existence of the current runtime
  target binary in this plan is not evidence that it has already been replaced.

## Review and apply seam

```sh
node prepare-runtime-config.mjs --plan
```

The plan reads only selected settings from the original launcher's three env
files in their contract order. Its parser accepts literal values and already
resolved named references, executes no shell configuration, and rejects dynamic
expressions. The secret-free receipt records four local role-separated DB lane
identities, file ownership/modes, key-pair correspondence, configured variable
names and blockers. Passwords, tokens and key values are never printed.

The retained bearer, signing/private and verifying/public files and envelope
key must already exist as owned, non-symlink mode-600 files. Inline signing or
envelope material unmatched to those files blocks application. A stale inline
transport token is reported as a warning: `company-os-local-auth.sh` overwrites
it from the retained bearer file before starting the API. The inline value is
omitted from the new configuration. Root must compare the effective live API
PID's issuer/bearer settings at cutover without printing those values.

After the full gate, the parent may invoke the reviewed helper with `--apply`.
It requires the final candidate manifest, unchanged staged/working source tree,
owned mode-600 `verification.json` with `integration_verified` and matching
tree/base/picks and all gates passed, a matching complete post-forward operating
ledger receipt, no blockers, absent `.env`, and no unexpected later overriding
candidate env files. Exclusive creation writes only an owned mode-600 ignored
`.env` in that checkout. It cannot replace an existing file. It writes only:

- Four runtime/executor/reconciliation/read-only DB URLs.
- Empty migration-owner URL and `AUTO_MIGRATE=0`.
- Existing state/auth homes and existing key/bearer FILE paths.
- `SKIP_BUILD=1`, explicit existing runtime target and Cargo target.
- Exact reviewed private migration-version allowlist.
- Existing explicit RTK recall DB path, only if configured before rollout.
- Protected `COMPANY_OS_BROKER_ENV_FILE` reference to the original owned
  mode-600 `/Users/cno/hyper-stigmergic-morphogenesisII/.env` provider config.
  C7 resolves this reference for environment-cleared provider processes, loads
  only the existing provider-setting allowlist, and neither sources that file
  nor imports Company OS authority settings. The MCP sidecar skips the reference.

No bearer/principal/provider token values, inline issuer material,
migration-owner connection, or history content are copied.

The minimal private allowlist is `20261013010000,20261013110000`. The helper
records exact local cached-origin `620af442047f0ec55d92662dff030c8c1ad85940`
SQL blob equality: 492 candidate files match, none differ, and only those two
versions are absent. `20261006210000` already matches that cached origin and
is excluded. This is local cached-ref evidence, not a publication refresh.

## Operating migration ledger procedure for the parent

Read the existing `HSM_COMPANY_OS_DATABASE_URL` runtime connection through the same
allowlisted parser without printing it. Parse its connection into child-only
`PGHOST`, `PGPORT`, `PGDATABASE`, `PGUSER`, `PGPASSWORD`; do not put a credential
URL on command argv. Clear unrelated `PGSERVICE`, `PGSERVICEFILE`, `PGPASSFILE`,
`PGROLE` and source migration-owner settings. Set
`PGOPTIONS=-c default_transaction_read_only=on`, then run:

```sh
psql --no-psqlrc --set=ON_ERROR_STOP=1 --file=operating-ledger-query.sql
```

The SQL uses `BEGIN READ ONLY; SET LOCAL ROLE hsm_company_runtime`, reports
server/database/LOGIN/effective role and read-only
transaction state, returns applied version/description/success/hex checksum,
then rolls back. If the read-only role lacks permission to select the migration
ledger, record the permission failure; do not silently switch to an owner.
The observed readonly LOGIN cannot select this pre-existing ledger. Runtime
LOGIN is intentionally NOINHERIT; the explicit already-granted runtime
capability role makes this read-only metadata inspection work without new
grants. The existing actual receipt has 493 matching baseline rows.
Compare the returned ledger to `candidate.json` baseline and candidate
checksums, and explicitly inspect versions `20261006210000`, `20261013010000`,
`20261013110000`. The conflicting canonical assignment migration is not to be
rewritten. Before any separately authorized single forward migration, retain
the complete secret-free ledger receipt and determine applied/pending status
and checksum compatibility. This plan has not executed that operating query.

`read-operating-ledger.mjs` packages that procedure for root's later explicit
execution; it accepts only the reviewed local runtime LOGIN/database, assumes
the fixed runtime capability inside a read-only transaction, supplies
credentials only in a cleared child environment, never uses an owner fallback,
and exclusively creates an owned mode-600 QA JSON receipt:

```sh
node read-operating-ledger.mjs --read-ledger /absolute/path/to/psql /absolute/QA-directory/operating-ledger-before.json
```

After root verifies the existing 493 rows against candidate checksums and
separately applies only the reviewed `20261013110000` forward migration, run
the same read-only procedure into `operating-ledger-after.json` beside the
configuration helper. `--apply` requires that receipt and rejects unknown or
duplicate ledger versions, unsuccessful rows, checksum mismatches and missing
candidate versions. No all-pending migration command is part of this helper.
See `forward-and-install-plan.md` for the prepared exact single-forward SQL and
root-owned application seam; neither was executed during preparation.
