# Native Mac security control plane

The user requested policy sync, security telemetry and a dashboard while the
fixed Mac baseline is being completed. Package 0 acceptance remains mandatory;
this work does not enable native shell dispatch or grant network access.

1. Add closed native Mac desired-policy, sync-assessment and observation
   contracts. Preserve Linux v1. Scope configuration by company, workspace, host
   and revision; these references do not establish authenticated host identity.
   Uncompiled profile/proxy pins remain unknown. A reported acknowledgement is
   distinct from enforcement authority.
2. Persist immutable desired revisions with existing company policy admission,
   verified actor attribution, tenant RLS and governance provenance. Expose a
   bounded company snapshot of desired policy and real fixed-diagnostic server
   receipts. Keep host sync and collector status disconnected until authenticated
   native host/report transport exists. No operator-supplied observation can
   promote itself into trusted applied-policy evidence.
   The diagnostic view accepts only the four reserved server receipt kinds.
   Caller-appendable `dispatch_refused` records and inherited fork copies are
   excluded; a name prefix or actor label does not establish server provenance.
3. Show that snapshot in System health. Distinguish desired policy, unavailable
   acknowledgements, server-only observations and missing host telemetry. Link
   actual run receipts to the existing company run story. Reads and refreshes
   cannot activate a runtime. Company switching must clear the previous view.

Verification: closed-schema/public-core tests with mutation proofs, fresh and
upgrade database replay, tenant/append-only persistence checks, authenticated
public API refusals with receipts, Console parser/rendered tests and typecheck.
Use isolated candidates and private databases. Do not migrate the shared database
or activate operating runtime services from this task.

The server snapshot initially reports package 0 as pending unless that server
has loaded authoritative reviewed acceptance evidence. A successful diagnostic
receipt alone does not establish the six-role feasibility gate. Passing that
gate does not make policy sync, host telemetry or runtime integration connected.

## Authenticated host transport

Task `hsm-09l2.7` follows the reviewed Mac package 0 acceptance (Beads gate
record 26). It connects control-plane reporting while leaving native runtime
dispatch, network grants and activation disabled.

1. Add a separate host credential, issued and revoked only through authenticated
   owner/admin policy admission. Store its hash and bind it to one company,
   workspace and host. Use a bounded lifetime, mandatory authentication and
   tenant-scoped, append-only persistence. The shared API transport bearer or a
   caller-supplied host UUID alone cannot establish host identity.
2. Add authenticated host policy pull, report-only acknowledgement and bounded
   telemetry ingress. Check credential standing and scope in the same transaction
   as persistence, serialized with the existing company mutation lock used for
   credential revocation. Exact retries are idempotent; conflicting payloads are
   refused and receipted. Host reports cannot manufacture canonical server
   diagnostic receipts or prove kernel/proxy enforcement.
3. Add an opt-in foreground Mac client with private configuration and state.
   Cache validated desired policy, hash configured local artifacts independently
   before acknowledging, and retain pending deliveries for retry. Emit actual
   collector heartbeat/cache observations and explicit process/proxy coverage
   gaps. Do not install a persistent service or change PF/system proxy settings.
4. Add a separately versioned host-status projection and show it alongside the
   existing server receipts. Preserve the v1 snapshot contract and company-switch
   isolation. Show stale, mismatched and inactive-credential reports honestly;
   authenticated reporting is distinct from enforcement readiness.
5. Verify the actual client and APIs on private fresh and upgrade databases:
   positive round-trip; missing, invalid, expired, revoked and cross-scope
   credentials; stale/mismatched policy; idempotency and conflicts; forged server
   diagnostics; tenant/append-only role boundaries; refusal receipts; delivery
   failure/retry; dashboard parsing/rendering; owned-resource cleanup. Preserve
   failed attempts and bind the final receipt to the exact candidate tree.

Both the existing control-plane switch and a new host-transport switch must be
explicitly enabled for these routes. Runtime integration remains disabled
throughout these checks. This work does not migrate or replace the operating
Company OS database/server; any rollout uses the reviewed integration candidate
and the repository's release process separately.

## Owned process and proxy observers

The user requested this reporting extension after authenticated host transport
passed its local acceptance gate (record 33). That accepted source, evidence and
failed attempts remain historical. Runtime integration and activation stay
disabled throughout this work.

1. Add a separately versioned observer batch and status API. Reuse the scoped
   host credential, mutation lock, append-only event table, retry/conflict rules
   and refusal receipts. Keep the accepted v1 ingress closed; filter its status
   event query to its original kinds before the result limit. No migration is
   needed for the existing JSONB event storage.
2. Attach real producers to the existing owned feasibility session: process
   spawn/exit from retained process handles and completed CONNECT decisions from
   that session's Squid instance. Use a bounded private journal, measured spawn
   executable digests and a new observer generation. Omit argv, environment,
   paths, usernames, credentials, URL paths, headers and bodies. Do not add a
   general launcher, system monitor, launchd service or host network settings.
3. Extend the foreground client with optional journal attachment and a separate
   durable observer delivery state. Preserve legacy configuration and pending
   deliveries. Keep event identities and consumed positions through lost replies
   and restarts. Missing, stale, malformed, replaced, truncated or oversized
   sources produce explicit unavailable reports. Show source-specific freshness,
   credential standing and stopped sessions separately from event history.
4. Verify actual owned process lifecycle and Squid allow/deny observations through
   client, authenticated API and dashboard on private fresh and upgrade databases.
   Cover privacy, scope, idempotency/conflicts, source loss/restart, batch limits,
   inactive credentials and unchanged v1 readers. Retain source/artifact-bound
   evidence and require the new observer gate before considering this task done.

Coverage is owned leader lifecycle and requests through the owned explicit
proxy. Descendant exec/fork, other host processes, file activity, all host egress
and kernel/enforcement attestation remain outside this reporting scope. A live
CONNECT tunnel may not have a completed access record yet. Authenticated host
reports remain distinct from canonical server diagnostic receipts.

## Disabled Mac runtime integration

Task `hsm-09l2.9` connects the accepted host transport (gate33) and owned
observers (gate37) to actual runtime preparation. Historical Mac package0
acceptance26 satisfies its strict closure gates; its task is reconciled without
altering Linux acceptance. General native command execution remains disabled:
the existing Linux grant is not a Mac launch grant, and authenticated host
reports do not supply missing admission authority.

1. Prepare the fixed owned session before any process starts. Measure its real
   script, SBPL profile, reviewed Squid binary and generated proxy configuration.
   Reconcile exact scope, allowed hosts, revision and pins through fresh
   authenticated policy sync. Retain private journals and pending deliveries.
2. Connect an explicit trusted Mac runtime selection to the canonical
   ToolRegistry/Bash boundary. Refuse execution before Docker/host fallback for
   both command and argv forms, record the task refusal and ordinary completion,
   and expose selected/disabled state honestly. Preserve the legacy default.
3. Add one separately pinned operator integration diagnostic with normal owner,
   task, approval, run, registry and settlement boundaries. Its HTTP request
   accepts only a request UUID. A trusted controller receives credentials only
   through protected stdin and exercises only the existing fixed owned fixture.
   Preserve the old baseline recipe and namespace unchanged.
4. Verify current prepared pins, policy/observer delivery and retirement on
   policy revision, authorization, observer or proxy loss. Prove disabled
   canonical execution, scope/refusal receipts, idempotency and cleanup on
   private fresh and upgrade databases. Bind acceptance to the reviewed tree
   and binary; preserve failed attempts. Execution remains off after local
   verification and no operating binding is installed.

Contract: [`RUNTIME_CONTRACT.md`](../../scripts/macos-workspace-pilot/RUNTIME_CONTRACT.md).
