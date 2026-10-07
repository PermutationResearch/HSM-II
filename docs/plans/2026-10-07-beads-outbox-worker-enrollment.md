# Beads outbox worker enrollment (hsm-r1bi)

## Problem

`scripts/company-os-beads-outbox-worker.mjs` authenticates with the host-held
executor credential (`HSM_BEADS_OUTBOX_EXECUTOR_TOKEN`) plus
`HSM_PRINCIPAL_TOKEN` from `.env.br-bv.local`. That principal token is the
company-bootstrap owner token minted once by `sync-br-bv-company-os.mjs`. It
never refreshes. When it was rejected (HTTP 401, 2026-10-07), outbox
settlement stopped silently. The only repair was a person issuing a new token
in Governance and pasting the secret into a dotenv file.

The outbox routes do not need owner authority.
`authenticate_executor_tx → require_company_agent_principal_tx` accepts any
active agent principal token.

## Decisions

1. **Dedicated worker identity, no delegated authority.** An approved
   enrollment creates one `beads-outbox-worker-<20 hex>` company agent
   (`role='worker'`, `adapter_type='beads-outbox-worker'`) with zero
   delegations. Every guarded mutation route refuses it
   (`delegation_required`). It is usable only on the executor lane, and only
   together with the host executor credential.
2. **Not a CLI grant.** `company_human_cli_session_issue` keeps one CLI
   session per person and lapses the rest. Enrolling through it would sign the
   approver's own `companyos` CLI out, and the reverse. Its fixed seven scopes
   are also far wider than the outbox needs.
3. **Enrollment request is executor-authenticated.** Only a holder of the
   host executor credential can open a request. The host returns a
   one-time poll secret (`device_code`) and a short `user_code`. The worker
   logs the code and the approval URL.
4. **One human approval, no secret copy.** A device-session owner/admin sees
   pending requests on the Console Governance page and approves the matching
   code. The device-signed approval is verified by the host
   (`verify_device_request_tx`) and re-checked in SQL under row locks.
5. **Credentials are collected, not pasted.** On its next poll the worker
   redeems the approved enrollment once. It receives a 60-minute access token
   and a refresh token. Both are stored only as hashes. The refresh token is
   registered in `company_cli_refresh_credentials`, which already excludes
   refresh-purpose tokens from bearer authentication.
6. **Self-refresh, single-use rotation.** Refresh revokes the presented
   refresh token and every live access token of the worker, then issues a new
   pair. The refresh expiry is fixed at enrollment (90 days), so a person
   re-approves at most quarterly.
7. **Authority stays rooted in a live human.** Redeem and refresh require the
   approving membership to still be an active owner/admin with an active
   identity. Revocation uses existing mechanisms: deactivate the worker
   agent, or revoke its tokens in Governance. Either stops refresh, and the
   worker reports `enrollment_required` and requests a new enrollment.
8. **One live worker per company.** Approving a new enrollment deactivates
   earlier `beads-outbox-worker` agents and revokes their tokens. A worker
   restart supersedes its own still-pending request.
9. **Executor lane for the worker's own calls.** Heartbeat joins
   begin/observe/reconcile as handler-authenticated (`specialized_auth`). The
   outbox list and detail GETs accept the executor credential plus the
   enrolled worker as well as an owner/admin operator.
10. **Break-glass kept.** `HSM_BEADS_OUTBOX_EXECUTOR_PRINCIPAL_TOKEN` still
    overrides enrollment, for diagnostics. The worker no longer reads
    `HSM_PRINCIPAL_TOKEN` from the binding file.
11. **Local credential store.** The store is
    `~/.hsmii/beads-outbox-worker/<company>.json` (mode 0600, directory 0700),
    the same posture as the macOS CLI store. Refresh is single-flight under a
    lock file because refresh tokens are single-use.

## Out of scope

- `sync-br-bv-company-os.mjs` (projection sync) also reads the binding's
  principal token. It needs the same treatment in a follow-up.
- Keychain-backed storage.
- A revoke button dedicated to the worker. Use Governance token revoke or
  agent deactivation.

## Slices

1. Migration `20261007140000__beads_outbox_worker_enrollment.sql`: the table
   plus request, approve, redeem and refresh routines, with psql-verified
   probes.
2. Rust `bead_outbox/enrollment.rs`: executor routes for request, redeem and
   refresh; human routes for list and approve. Plus the heartbeat exemption,
   the executor-lane GETs, and the mutation-auth classifications.
3. Worker: an enrollment client, the credential store, and refresh on 401.
4. Console: a Governance card with pending requests and Approve, and an API
   route through the device-signed broker.
5. Launcher, config-check and docs.
