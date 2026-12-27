# Company OS command registry

The Company OS command registry makes `scripts/` a governed compatibility and launcher surface. Script filenames remain stable while durable behavior moves behind typed Rust, TypeScript, or Python package boundaries.

The machine-readable contract is [`schemas/company_os_command_registry.v1.json`](../../schemas/company_os_command_registry.v1.json). The checked-in inventory is [`config/company-os-command-registry.v1.json`](../../config/company-os-command-registry.v1.json). Validate both the typed contract and filesystem coverage with:

```bash
bash scripts/company-os registry validate
```

Validation fails when a matching script is missing from the registry, a registered path is stale or duplicated, required policy metadata is absent, a typed target or parity test does not exist, or the reproducible inventory count changes.
The market-readiness workflow runs this validator as its first recorded gate.

## Inventory boundary

Registry v1 recursively discovers files under `scripts/` whose **basename** begins with one of:

- `company-os`
- `company_os`
- `companyos`

The checked-in inventory records the expected count. A new matching file
must be registered in the same change. See the [generated architecture
report](COMMAND_ARCHITECTURE.generated.md) for current ownership and coverage.

## Required command contract

Every entry declares its stable id and version, path, capability, classification, owner, inputs and outputs, side effects, authority, approval class, timeout, retry policy, idempotency behavior, receipt schema, test tier, deprecation state, and typed-migration evidence.

Each capability also owns exactly one command for every standard verification
kind: `unit`, `contract`, `integration`, `e2e`, `replay`, and `parity`.
Registry validation rejects missing or duplicate kinds and missing evidence
paths. Unit through e2e describe resource scope; replay and parity are separate
recovery and compatibility proofs.

`delegated` is an explicit transitional state: the script or the implementation it launches still owns that decision. `none` is an explicit statement that no receipt schema currently exists. Neither value is proof that the concern has been migrated. They expose migration debt without inventing authority or evidence.

## Offline artifact evidence

The training exporter, PRM scorer, training dry run, voice scenario converter
and review-only policy builder retain their existing CLI names. Their typed
Python implementations live in `scripts/meta-harness/harness_artifacts/`. Each
runs once with a 300-second deadline on macOS and Linux. Outcomes are written
to `runs/harness-receipts/` or `HSM_HARNESS_RECEIPT_DIR`. The [receipt
schema](../../schemas/harness_artifact_receipt.v1.json) records the command
name, invocation ID, start time, duration and exit result. It excludes file
paths, arguments, inputs and output. Each run produces a distinct receipt,
including failures. A receipt write failure also fails the invocation.

These local file transforms do not activate policy or expose a dispatch
operation. Promotion remains a separate governed mutation. The promotion
tool rejects self-approval and direct activation. The OpenCode environment
helper only configures the sourcing shell and checks the binary version.

The diagnostic, benchmark and isolated acceptance entries use their existing
versioned reports as evidence. Check each report's outcome before using it.
Only the execution ledger can authorize or attest a dispatched operation.
Local reports and artifact outcomes are kept separate from that ledger.

## Typed execution operations

An inventory entry may expose an `execution` list. Each operation has a
semantic command id and version, a typed argv prefix, and a complete executable
policy. The `company-os-command-runner` resolves these operations and refuses
to run an operation with delegated timeout, approval, retry, idempotency, or
receipt behavior. The compatibility path is therefore only an argument and
exit-code adapter; it cannot become a second policy owner.

The runner is not a second authority either. It composes a `CommandLedger`
whose contract lives in `company_os_core::command_ledger`:

- **Admission** settles keyed idempotency as an atomic claim and verifies any
  approval reference in the same transaction. An approval is authority only if
  it is a live `approved` row in the existing `company_approval_requests`
  ledger with `action_type = command_operation` and a `subject_id` equal to the
  exact command input digest, decided by someone other than the acting
  principal. Admission consumes it (`status = consumed`) exactly once, mirroring
  the native-action doorbell. A held claim without a durable receipt yields
  `reconciliation_required`, never a silent retry; a held claim with different
  inputs is refused.
- **Receipts** are appended to `company_command_execution_receipts` when the
  Company OS database lanes are configured. Without them the runner falls back
  to an immutable JSON file ledger under `runs/command-receipts` (override with
  `HSM_COMMAND_RECEIPT_DIR`), which has no approvals authority: approval-gated
  operations are refused there, and the refusal is receipted.
- **Preparation and execution are both bounded.** The executor applies the
  registry timeout to the typed-target build and to the built executable. The
  receipt's execution timestamp remains tied to the executable process, while
  a build that exceeds the deadline is recorded as a timeout before any target
  attempt.

The command receipt schema is
`hsm.company_os.command_execution_receipt.v1`. Receipts contain the operation
identity, legacy path, task/run identity, authority, input and result digests,
the consumed approval id, duration, attempts, exit status, declared/observed
side effects, cost, and failure state. Captured stdout and stderr each retain
at most 4 MiB; excess is drained, stdout is hashed across the full observed
stream, and `stdout_truncated` / `stderr_truncated` make loss of retained
output explicit. Unix process deadlines remain active until the child and
pipe readers have finished, including pipes inherited by descendants.

Surfaces pass references, not authority: `HSM_COMPANY_ID`, `HSM_COMMAND_ACTOR`,
`HSM_COMMAND_APPROVAL_ID`, `HSM_COMMAND_IDEMPOTENCY_KEY`, `HSM_TASK_ID`, and
`HSM_RUN_ID` are labels the ledger checks; none of them can admit a command on
its own.

## Authorized backup/restore drill

`scripts/company-os-backup-restore-test.sh` requires two distinct disposable
clusters and a separately migrated approval/receipt ledger. Supply
`HSM_COMMAND_LEDGER_DATABASE_URL`, `HSM_COMPANY_ID`, `HSM_COMMAND_ACTOR`, and
an executable `HSM_BACKUP_TEST_APPROVAL_COMMAND` in addition to the disposable
cluster URLs and `HSM_BACKUP_TEST_DISPOSABLE_CLUSTERS=1`.

The approval executable receives positional arguments: company UUID, acting
principal, `company_os.database.restore`, then the exact `--input` dump path
and `--target` URL. It requests the canonical `command_operation` approval
for the exact `command_execution` input digest and waits for a distinct
authorized approver. Its stdout must contain only the approval UUID; use
stderr for operator interaction. The drill never creates an approved row.

The script passes that reference and a unique idempotency key to the governed
restore wrapper, repeats the identical input, and checks the consumed approval
and durable completion/replay receipts. A refused or missing approval fails
the drill. Running its source-contract tests does not establish a live restore
or independent approval result.

## Surfaces

Every surface reaches the same runner through one seam. `Dispatcher` (in
`company-os-command-runner`) owns registry loading, validation, and resolution;
no surface re-implements any of it.

| Surface  | Entry                                                        | Notes                                                                                                                        |
| -------- | ------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------- |
| CLI      | `company-os-command-runner dispatch`                         | Owns its tokio runtime; falls back to the file ledger when the database lanes are unset.                                     |
| HTTP API | `POST /api/company/companies/{company_id}/commands/dispatch` | Handler-owned admission under `company_os:tools`, then dispatch with the pool released, then a governed attribution receipt. |
| MCP      | `company_os_dispatch_command`                                | Calls the HTTP route. Mutating, so it is not in the remote read-only set.                                                    |
| SDK      | `dispatchCommand` / `dispatch_command`                       | TypeScript and Python clients; covered by the SDK contract check.                                                            |
| ACP      | `company_os_dispatch_command` via the broker allowlist       | ACP executes tools through its MCP broker, so the tool name in `DEFAULT_COMPANY_OS_MCP_TOOLS` is the wiring.                 |
| Worker   | `company_os_command` tool                                    | A sandboxed worker never runs `scripts/company-os*`; it asks the host to dispatch and receives the receipt.                  |

The `surface` field is a provenance label recorded on the receipt. It is drawn
from a closed set and never grants authority: the admitted principal and the
ledger decide what runs, identically on every surface. The worker tool fixes its
own label so a caller cannot relabel itself.

Identity flows one way. A surface passes _references_ (`company_id`, an
approval id, an idempotency key, task and run ids); the Company OS ledger
decides whether the approval is live, bound to this exact command input, and
decided by someone other than the actor. No surface can mint authority by
setting a header or an environment variable.

Outcomes map to HTTP as: 200 for `succeeded` and `replayed`, 409 for `refused`
and `reconciliation_required`, 502 for `failed`, `timed_out`, and `cancelled`.
A refusal is a receipted outcome, not an error to be retried blindly.

## Migration ratchets

`node scripts/command-ratchet.mjs` enforces the ceilings in
[`config/company-os-command-ratchets.v1.json`](../../config/company-os-command-ratchets.v1.json).
Every value is a ceiling: lowering one is a migration improvement, raising one
requires a reviewed change.

The delegated ceilings (`delegated_authority`, `delegated_timeout`,
`delegated_approval`, `delegated_idempotency`, `implementation_managed_retry`)
count only commands that are **not** operation-migrated. A compatibility wrapper
that resolves to typed operations is supposed to read `delegated` at the wrapper
level: it is an argument and exit-code adapter, and registry validation already
forbids delegated timeout, retry, idempotency, authority, and approval on every
typed operation. Counting those wrappers as unresolved delegation made the
ceilings blind to the migration the protocol asks for — a fully migrated command
still scored in five of eight categories, so operation-level progress could never
move a number.

The report also carries a `coverage` block (`operation_migrated_commands`,
`typed_operations`). Those are progress signals, not gates: `compareRatchet`
only inspects keys present in the baselines.

## Migrated commands

| Command                         | Typed target                 | Operations                    |
| ------------------------------- | ---------------------------- | ----------------------------- |
| `scripts/company-os-pack`       | `crates/company-os-pack-cli` | 6 pack operations             |
| `scripts/company_os_backup.sh`  | `crates/company-os-db-cli`   | `company_os.database.backup`  |
| `scripts/company_os_restore.sh` | `crates/company-os-db-cli`   | `company_os.database.restore` |

The database family was migrated as one unit because backup and restore shared
one invariant. Both carried a verbatim copy of the canonical cluster role graph
— eleven roles, their eight `pg_roles` attributes, five membership grants with
their options, and the DDL that ships inside a backup artifact — in shell.
Three copies of a security-relevant invariant is three chances for them to
disagree. The graph is now defined once in
`company_os_core::cluster_roles`, and the DDL written into an artifact is
generated from the same definition that verifies a cluster before capture and
after restore. A unit test asserts that generated DDL is byte-identical to the
artifact the shell produced, so an older backup and a newer one still restore
the same cluster.

Two behaviors changed deliberately, and both are hardening:

- **The dump is owner-only again.** `pg_dump` truncates an existing `--file`
  rather than recreating it, so the shell pre-created it at mode 600. A typed
  implementation that let `pg_dump` create the file would apply the process
  umask and publish every company's data world-readable. The CLI pre-creates
  both artifacts owner-only, and a test pins that a truncating writer cannot
  widen the mode.
- **Restore is approval-gated and keyed.** The shell accepted a `--yes` flag
  and discarded it, so there was no confirmation at all. `company_os.database.restore`
  declares `approval_class: required` and `idempotency: keyed`, so the runner
  refuses it unless the caller supplies an approval reference the ledger can
  verify against this exact input and an idempotency key that claims the run.

`scripts/company-os-database.test.sh` proves the contract against a scratch
database rather than the live ledger: artifact invariants do not depend on dump
size, and a full ledger dump is multiple gigabytes.

## Generated architecture view

Regenerate the compact ownership, dependency, risk, migration, test-command,
deprecation, and receipt-coverage view with:

```bash
node scripts/command-architecture.mjs
```

CI runs `node scripts/command-architecture.mjs --check` and rejects drift in
[`COMMAND_ARCHITECTURE.generated.md`](./COMMAND_ARCHITECTURE.generated.md).
The checked-in report excludes mutable local receipts so it is deterministic.
For a live receipt-backed compatibility usage view without changing the
generated file, run:

```bash
node scripts/command-architecture.mjs --live-usage
```

## Dependency direction

New durable behavior follows this direction:

```text
scripts/ compatibility command
  -> typed command/application service
    -> domain and policy rules + ports
      <- database/provider/filesystem/process adapters
```

Business logic, provider routing, retry decisions, ledger mutations, and policy decisions must not be newly added to compatibility wrappers. Side-effect adapters implement typed ports; domain code does not import adapters or shell implementations.

## Incremental migration protocol

For one command at a time:

1. Freeze the public script path and record its current contract in the registry.
2. Add a typed implementation in the owning capability package or service.
3. Keep the script as a thin argument/environment/exit-code adapter.
4. Add parity or replay coverage comparing the compatibility path with the typed path.
5. Set `migration.status` to `typed-implementation` and record `typed_target` and `parity_test`.
6. Gather usage evidence before deprecating or deleting the old implementation.
7. Record the replacement and usage evidence in the registry; remove the old implementation only after callers no longer depend on it.

The first checked-in proof is `scripts/company-os-pack`: it calls the shared
runner, which resolves six typed operations and delegates to
`crates/company-os-pack-cli`. `scripts/company-os-pack.test.sh` checks exact
output parity between the compatibility route and the typed CLI for the three
read-only operations, and verifies that receipts are recorded for a succeeded
command, a command that failed inside the typed CLI (`failed`), and an
approval-gated command refused by policy (`refused`).
