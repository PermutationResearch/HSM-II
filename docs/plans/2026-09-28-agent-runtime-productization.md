# Agent Runtime Productization Plan

**Goal:** Close the product gaps identified in the UFO Core comparison while keeping the Company OS ledger and authority model canonical.

**Architecture:** Reuse the existing device plane for accountless, local harness work; keep Postgres as the Company OS system of record; extend the current runtime, extension registry, and connector boundaries instead of adding parallel authorities. Hosted operation is a separate deployment track because it depends on external infrastructure and release evidence.

**Tech Stack:** Rust workspace, `companyos-device`, `hsm-agent-runtime`, Company OS Postgres migrations and APIs, `hsm-extension-sdk`, Company Console, existing install and release scripts.

## Current evidence

| Area | Existing foundation | Remaining product gap |
|---|---|---|
| Local operation | Offline device daemon, local policy, signed-bundle installer contract, and Claude Code/Codex process control | Published release artifacts and a verified clean-install experience; SQLite is intentionally not a Company OS ledger target |
| Terminal client | PTY-backed run/attach, byte input/output, resize, detach, reattach, Ctrl+C process-group interrupt, and process control are implemented in the device CLI | Runtime verification on supported Unix systems; Windows interactive PTY support remains absent |
| Turn recovery | Private tool-cycle journal, encrypted provider dispatch/accepted-response records, and replay of completed tool results are integrated in provider/tool paths; leased workers, auto-dispatch, and Ralph review now attach stable journal scopes; approved task-recovery executions are visible in the Console | Add operator controls for same-turn journal recovery; keep model-only one-shot helpers explicitly non-resumable |
| Extensions | Signed publisher manifest verification, immutable tenant registry, staged/review/trust lifecycle, artifact pointers, capability grants, a WASI component runtime crate, Store/inspection APIs, and a Console surface for staging and same-company Store discovery | No external catalog origin, reference publisher signing key, or published package is configured; production binding of the WASI hostcall runtime to the Company OS dispatcher and Console/API verification remain |
| Connectors | Company-scoped linked accounts, provider `user_ref`, OAuth credential vault, sessions, Executor bridge, and credential-safe event history | Authenticated member ownership, explicit agent grants, Console controls, and dispatch/credential rechecks are implemented; acceptance remains unverified |
| Hosted service | Self-host deployment architecture and controlled API preview posture | Managed infrastructure, operations, support, and production release evidence; source changes cannot supply these |

## Sequence

### 1. Local terminal client — implemented, unverified

Add `companyos harness run <adapter> --workspace <path>` and
`companyos harness terminal <session-id>` on top of the current device daemon.
The client must stream PTY output, forward terminal input as bytes, track event
sequence, propagate terminal size, and restore the user's terminal on every
exit path. The daemon must continue to apply its existing adapter, provider,
workspace-root, and credential policy. Session input remains represented only
by byte counts in the local event log.

**Acceptance:** a user can launch or reattach to an installed local harness,
interact with its real terminal UI, detach without stopping the session, and
stop it through the existing command. A session outside the configured
workspace policy still fails closed.

The CLI and daemon path now implement this contract, including raw-byte PTY
output in the local event stream, Ctrl+C delivery to the process group, and
direct stdin polling that leaves no input-reader thread behind after detach. No
build, terminal smoke, or policy probe has been run for this slice, so
acceptance remains unverified.

### 2. Local-first operating mode

Use the device plane as the local/offline entry point and make its setup path
discoverable from the canonical install. The installer and package layout
exist, but release-key configuration and published artifacts are not proven.
Keep the tenant Company OS ledger
Postgres-backed until a separate compatibility and migration plan proves that
the schema, locking, migrations, and authority model work on another database.
Do not describe the local device ledger as a SQLite Company OS runtime.

**Acceptance:** a clean local install can open the device CLI and run an
approved local harness without Docker, Postgres, enrollment, or telemetry
consent; company-governed tasks continue to use the authoritative service.

### 3. Durable same-turn recovery

Audit the existing `tool_cycle_journal`, provider-recovery broker, and tool
dispatch replay before adding any new record. Leased workers, auto-dispatch,
and Ralph review now attach stable journal scopes and reuse those seams.
One-shot MetaHarness generation helpers and `run_managed_model_turn` have no
Company task/run journal; they produce model-only outputs. Product decision:
keep them as non-resumable utilities while they return only model output;
workflows that need resumable progress must run as Company tasks with durable
task/run identity. Persist the accepted input
and provider binding with ordered model/tool operations and terminal result. Completed operations
must replay from stored outputs; unresolved external effects must reconcile or
fail closed. A resumed Company OS task still receives fresh authority and
receipts unless the workflow contract proves exact continuation.

**Acceptance:** a fault injected after a completed model/tool operation resumes
the same turn without repeating that operation, changing its provider binding,
or fabricating success.

The Workspace Recovery page reads approved recovery executions from the
existing tenant-scoped outbox, refreshes their status, and links to the related
tasks. It does not inspect private tool-cycle journals or initiate replay.
Unapproved recovery proposals continue through the existing task approval
flow. No Console build or runtime verification has been run for this page.

### 4. Installable extension ecosystem

Build on `company_extensions`, `company_extension_artifacts`, the existing
signature verifier, lifecycle routes, and `hsm-extension-sdk`. The server
already binds a signed publisher manifest to an immutable artifact digest and
separates requested from granted capabilities. A new Console surface stages
user-supplied signed packages, reviews tenant registry entries, saves explicit
capabilities, and drives the existing lifecycle. The external publisher
catalog and surfaced reference package remain to be added. Installation alone
must never establish trust or authority.

The new capability endpoint accepts only grants named by the immutable signed
manifest, only after review, and only at the expected generation. It advances
the generation and appends a governance receipt. The Console now supports an
optional listing in the tenant's Company Store; that Store exposes only
reviewed/trusted package versions explicitly marked for listing. It is not an
external publisher catalog. The repository has no vendor signing key or
published reference artifact to distribute, and the WASI runtime crate README
still identifies production dispatcher binding as separate work. No Console
build or runtime verification has been run for these changes.

**Acceptance:** one reference extension can be discovered, staged, reviewed,
enabled for explicit grants, invoked through the governed host, revoked, and
removed with receipts and rollback evidence.

### 5. Member-owned connector grants — implemented, unverified

The connector model now records human membership ownership separately from
provider `user_ref`, supports explicit member-to-agent grants in the Company
Console, and treats unowned legacy rows as company-shared accounts. Grant and
revoke requests require an authenticated, revalidated principal and emit
governed receipts. Agent visibility is filtered in connector reads and tool
descriptions, then checked again at dispatch and credential resolution.
Executor-owned secrets remain outside Company OS.

No tests, builds, or runtime checks were run for this slice, so acceptance is
not yet verified.

**Acceptance:** another agent or member cannot use a private account without a
current grant; revocation blocks the next dispatch; every grant and revoke has
an attributable durable receipt.

### 6. Hosted workspace

Turn the hosted API preview posture into an operated product only after the
runtime, tenant isolation, backups, credential ownership, billing, support,
incident, and release controls have named owners and production evidence.
Reuse the same deployment artifact and extension/connector contracts as
self-hosted installs.

**Acceptance:** a managed workspace can be provisioned, isolated, upgraded,
backed up, restored, metered, supported, and deleted under published controls.
This track requires deployment credentials, infrastructure, and an explicit
release decision; source changes alone cannot satisfy it.

## Working rules

- Complete the local terminal slice before starting a durable-turn migration.
- Keep Postgres, task/run authority, and security receipts canonical.
- Every capability remains policy-gated in the host; packages and local state
  do not create authority.
- Preserve concurrent working-tree changes and stage only owned files.
- Record which checks were not run. The current desktop task policy forbids
  running tests or verification commands unless the user asks for them.
