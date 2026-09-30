# CLI authorization after a lapsed principal binding: authority note

Date: 2026-09-30 · Branch: `fix/cli-human-grants` · UX spec: `claudedocs/cli-authorization-ux-2026-09-30.md` §7 (user-approved "follow §7 fully").

## Problem

`companyos login` → `/cli/authorize` provisioned the CLI grant by chaining `POST /agents`, `/work-packages/delegations`, and `/work-packages/principal-tokens` with the PC's stored legacy `hsm_principal_token`. When that binding lapsed (for example, Gestion Velora `083b7e62…`, where every owner token is expired or revoked), nothing could provision CLI access. A human device credential (`human-membership:<uuid>`) could not stand in, because all three routes and the database require an owner/admin **company_agent** as issuer or grantor, and migration `20260930050000` states that humans are never grantors.

## Which credential authorizes CLI provisioning

| State | Authorizing credential | Result |
|---|---|---|
| Signed-in device (`hsm_human_device` cookie) whose membership is owner/admin, with an active device authorization | The device's Ed25519 signature over `hsm.company_os.cli_grant.v2` + idempotency key. The host verifies it and re-checks membership and authorization under row locks. | `201`: an isolated `companyos-cli-*` worker, the fixed 7 scopes, access + refresh credentials, and a receipt attributed to `human-membership:<id>`. |
| Signed-in device, member/viewer | none | `403 not_owner_admin` → "Only owners and admins can authorize the CLI" |
| Signed-in device, membership suspended/revoked | none | `403 membership_inactive` |
| Signed-in device not authorized for the company | none | `403 device_not_authorized` → "Request access" |
| No device session (whether or not a legacy binding exists) | none | `401 S-SIGNIN` → "Sign in on this device first", linking to `/operator-login?next=<this page>` |
| Legacy stored binding (valid or lapsed) | **no longer used** for CLI provisioning | The legacy provisioner (`cli-auth-provision.ts`) is deleted, per §7 decision 4. |

The operator gate (`op_token`) still guards every Console API route; it is the deployment boundary, not the grant authority.

## Invariant (the one named exception)

Humans are never grantors, **except** that a live, device-authorized owner/admin `human_membership` may root a non-redelegable delegation (depth 0) to a `companyos-cli-*` worker (role `worker`, `adapter_type` `companyos-cli`) that `company_human_cli_session_issue` creates in the same transaction, for exactly the seven CLI scopes.

Enforcement, all in migration `20260930060000`:

- **Shape:** `company_delegations_active_identity_chk` admits a human root only in that shape. Every comparison is null-safe, because a NULL inside a CHECK passes.
- **Writer:** `company_human_cli_session_issue` is the only writer. Runtime roles hold `SELECT` only on `company_delegations` and nothing on `company_principal_tokens`. The general `company_delegation_grant*` routines still refuse human grantors.
- **Resolution:** `company_active_delegation_legacy_v18` and the `list_delegations` `effective` flag honour a human root only while `company_human_cli_delegation_root_is_live` re-checks membership role/status, identity, the *issuing* device authorization, the device, and the worker identity.
- **Lapse:** every expiry is clamped to the device authorization's `expires_at`. Triggers on membership, device authorization, device, and identity revoke the session's delegations and tokens and deactivate the worker. `cli_auth` counts only live human-rooted scopes, so a lapsed session cannot refresh.
- **One session:** re-authorizing revokes the membership's previous CLI session in the same transaction. Idempotency is keyed per membership: an in-flight duplicate → `409 conflict_retry`; a completed replay re-issues (only hashes are stored) and returns `original_receipt_id`; a key reused from another device authorization → `409 idempotency_key_conflict`.

## Threat model notes

- **Browser exposure:** the browser never receives credentials, the worker name, or `human-membership:` ids. The Next route returns a state id, a code, a receipt id, and a loopback redirect carrying a one-time PKCE code. The generic `/api/company/*` proxy refuses to forward `…/human-access/cli-grants`.
- **Replay:** a signed request is single-use (the device nonce is consumed), and the signature binds the idempotency key, so it can't be re-pointed.
- **Device cookie:** the route requires the device cookie and never falls back to the host's stored device identity.
- **Residual:** an access token already issued stays usable for company *reads* for at most one hour after a time-based device-authorization expiry, because no trigger fires on time alone. Refresh is refused.

## Not allowed / non-goals

- No general human → agent elevation.
- No change to the agent-lifecycle, root-delegation, or `issue_principal_token` owner/admin checks.
- No browser list/revoke (decision 3).
- `company_delegation_expiry_alert_sweep` does not alert on human-rooted CLI delegations (known gap, not addressed).

## Verification status (2026-09-30)

- **Migration:** the full chain (456 files) replays with psql into a scratch `_sqlx_test_` database. The new routines were probed in rolled-back transactions, and the 55P03 path was probed with two connections. A peer session independently re-ran the probes and diffed the resolver.
- **Rust:** the handler and `tests/human_cli_session_grants.rs` are **not compiled or run**. The root crate could not be built on this machine (disk/swap exhausted while another session's `cargo check` was running). This must happen before merge, together with an independent auth/migration review.
- **Console and CLI:** tests pass and are proven red without their fixes; see the commit messages.
