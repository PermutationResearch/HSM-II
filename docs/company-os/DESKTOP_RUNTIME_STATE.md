# Desktop runtime code and durable state

A tested desktop/API release may load code from an immutable checkout while
retaining the operator's existing state. The desktop `hsmii-home` resource and
parent `HSMII_HOME` select that checkout. Keep typed command runner, credential
resolver, broker, MCP distribution and API binary from the same tested source
tree; some wrappers embed their source root at compile time.

`scripts/company-os-up.sh` accepts `HSM_COMPANY_OS_STATE_HOME` to pass that exact
directory as `hsm_console --config`. It must be an absolute, existing directory
owned by the current user, with no symlink at the final component. Empty,
relative, missing, symlink and unowned selections fail before startup. The
launcher neither creates nor moves the selected directory and preserves it on
sandbox retries. When the variable is unset, the existing console argument
contract remains unchanged.

The API's `resolve_hsmii_home` in `src/personal/mod.rs` gives explicit `--config`
precedence over `HSMII_HOME`; `src/bin/hsm_console.rs` uses the result as its
state home. This does not change global code/profile loaders that separately
read `HSMII_HOME`.

## State settings to retain across code releases

| Setting                                                                                                                                                      | Meaning and source                                                                                                                                                                                                                                                                                                                |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `HSM_COMPANY_OS_STATE_HOME`                                                                                                                                  | Existing API state directory; launcher `--config` seam described above.                                                                                                                                                                                                                                                           |
| `HSM_COMPANY_OS_AUTH_HOME`                                                                                                                                   | Existing authentication directory, normally `~/.hsmii`. `scripts/company-os-local-auth.sh` resolves bearer, run issuer keys and credential envelope key here. `crates/company-os-credentials/src/lib.rs` resolves active tenant and desktop worker binding files here.                                                            |
| `HSM_COMPANY_API_BEARER_FILE`                                                                                                                                | Existing private transport bearer file; does not identify the human or worker principal.                                                                                                                                                                                                                                          |
| `HSM_RUN_CAPABILITY_SIGNING_KEY_FILE`, `HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE`                                                                               | Existing asymmetric run issuer material; keep the matching pair, not newly generated keys.                                                                                                                                                                                                                                        |
| `HSM_COMPANY_CREDENTIALS_KEY_FILE`                                                                                                                           | Existing encryption key for stored credential envelopes.                                                                                                                                                                                                                                                                          |
| `HSM_RTK_RECALL_DB`                                                                                                                                          | Existing RTK recall database. The launcher otherwise defaults to the authentication home under `rtk/recall.db`.                                                                                                                                                                                                                   |
| `HOME`                                                                                                                                                       | Real operator home. `scripts/provider-broker-implementation` captures it before temporary credential isolation; `scripts/provider-session-history.py` keeps history under `~/.hsmii/company-os/runs` and shared provider sessions under `~/.hsmii/company-os/sessions`. Workspace paths are provenance, not the storage location. |
| `HSM_COMMAND_RECEIPT_DIR`                                                                                                                                    | Optional file-ledger receipt directory for `crates/company-os-command-runner/src/main.rs`. Its unconfigured fallback is the compiled code root's `runs/command-receipts`; select a stable directory explicitly if this fallback lane is needed. A configured PostgreSQL ledger takes precedence.                                  |
| `HSM_COMPANY_OS_DATABASE_URL`, `HSM_COMPANY_OS_EXECUTOR_DATABASE_URL`, `HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL`, `HSM_COMPANY_OS_READ_ONLY_DATABASE_URL` | Existing runtime, executor, reconciliation and readonly databases, resolved by the `company_os_core::database` module. Code-root selection must not redirect business/chat/task history to a new database.                                                                                                                        |

The native desktop source is a separate checkout under
`external/company-os-desktop`. Its `apps/zeron/src/main.rs` supports
`COMPANY_OS_DESKTOP_DATA_DIR` and legacy `ZERON_DATA_DIR` for the engine's
existing store. Its helper/runtime directories otherwise use the real user's
`~/.company-os-desktop`; retain that existing directory.

The separate `services/companyos-durable/storage.mjs` runtime supports
`COMPANYOS_DATA_HOME`, `COMPANYOS_STORAGE`, `COMPANYOS_SESSION` and
`COMPANYOS_CWD`. Its default history is under
`~/.hsmii/company-os/pi-durable/sessions/<session-id>`. Retain the explicit
session identity and actual user workspace when moving code. These settings
do not themselves connect desktop Pi/OMP to the durable OptChat runtime.

## Private operational configuration

After synthetic verification, the operator may place an allowlisted, owned
mode-600 `.env` in the frozen code checkout, using the launcher's existing
`config/env-files.txt` contract. Set the code root to that tested checkout,
state/auth homes to their existing directories, `HSM_COMPANY_OS_AUTO_MIGRATE=0`,
and `HSM_COMPANY_OS_MIGRATION_DATABASE_URL=` explicitly. Include only the four
runtime database lanes; do not copy migration-owner credentials or token/key
contents into source configuration. Retain existing key file paths and verify
their presence before launch because the local auth helper initializes absent
material. Do not move, clear or silently replace history.

For an environment-cleared native ACP launch, `COMPANY_OS_BROKER_ENV_FILE` may
reference the existing provider configuration from the frozen checkout's private
`.env`. The broker requires both pointer and target to be owned, regular,
non-symlink mode-600 files and the reference to be a literal absolute path.
An explicit environment reference takes precedence. Only the existing named
provider-setting allowlist is loaded; neither file is sourced, authority values
are not imported, and target references are not followed recursively. The MCP
sidecar does not resolve the provider pointer or reconstruct provider secrets.

The launcher honors `HSM_COMPANY_OS_IGNORE_ENV_FILES=1`; the current API binary
also has its own dotenv loading. Keep operating `.env` files absent during
synthetic API checks, or verify against a separate clean candidate checkout.

Run the public launcher argument regression without a database, network or
real provider:

```sh
node --test scripts/company-os-state-home.test.mjs
node --test scripts/company-os-provider-config-reference.test.mjs
```

The fixture owns and joins its fake API process. It checks exact startup argv,
unchanged code root, sandbox retry behavior, unset compatibility and rejected
state selections; it does not claim native provider resumes or UI rendering.
