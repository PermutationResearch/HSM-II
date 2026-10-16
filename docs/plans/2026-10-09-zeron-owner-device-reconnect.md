# Zeron owner device reconnect

Goal: Reopen the installed Zeron desktop with the existing Gestion Velora human owner session, renewed through its already-authorized device.

Diagnosis:
- The runtime role has SELECT, but no UPDATE, on company memberships and device authorizations.
- Principal exchange and CLI grant discovery used redundant `FOR UPDATE` reads. PostgreSQL therefore refused renewal before the protected issuer ran.
- The SECURITY DEFINER issuers already validate and lock live authorization records atomically. Removing discovery locks preserves their authority boundary.
- The current saved tenant binding was replaced with a company-agent principal; its preserved predecessor is an expired human owner principal. A company-agent session is not proof of human owner restoration.

Implementation:
- Remove redundant discovery locks in `src/company_os/human_access/mod.rs`.
- Add a signed owner-device endpoint regression under the restricted runtime role; exercise CLI replay/restart using that role.
- Deploy the rebuilt local service, restore the preserved human owner binding, and let the existing signed native device-renewal path restore the session.
- Propagate desktop-managed mode from legacy log-path detection and exclude migration-owner credentials after the stack launcher's dotenv loading during runtime-only startup. Explicit migration mode retains its credentials.

Verification so far:
- Disposable PostgreSQL 16 cluster: exact original principal and CLI discovery queries fail SQLSTATE 42501; corrected queries return the authorized device with SELECT-only grants.
- Unmodified protected principal issuer returns owner credentials, rejects revoked authorization with SQLSTATE 42501, and issues no additional token after revocation.
- Scoped rustfmt and diff checks passed. Worker drift guard passed with three existing warnings; shared-tree doctor reported zero fatal and seven existing migration warnings.
- Full `hsm_console` build passed in 12m22s, with one existing large-unwind linker warning. Installed runtime SHA256: `c25171e934b52ce711e7e7f208bbb6e7ebd25a4a995bbf59059d414274ec8c73`. Rollback: `/Users/cno/.company-os-desktop/runtime-rollbacks/owner-reconnect-20261009-161126/hsm_console`.
- Native launch renewed the expired human owner credential automatically; the live governance receipt is `human_device_principal_exchanged` at 2026-10-09 20:14:25 UTC. The saved mode-600 binding resolves to an active, unexpired `human_membership` principal with role `owner`.
- Native background polling renewed again at 20:29:27 UTC, before the manual verification probe at 20:31. The saved owner credential now expires at 20:44:36 UTC; no interactive login was used.
- Normal app reopen independently started the repaired API (owned listener PID 52210) and returned the same selected company with `principalActive: true`. Native accessibility exposes the connected Home and real company tasks instead of guided Identity setup. The native app remains open.
- Runtime UPDATE privileges on memberships/device authorizations remain false. No live schema migration was applied by this fix.
- Launcher syntax, resident recovery test, and public startup fixtures passed: runtime-only mode excludes migration credentials; explicit migration mode preserves them. Live normal reopen caught and verified the dotenv/legacy-mode corrections.
- The actual native-owned API environment reports desktop-managed mode and no migration-owner credential. Workspace status passes and the native live-session snapshot is empty.
- `cargo-reliable.sh check --lib --tests` and the focused `cargo-reliable.sh test --lib principal_exchange_runtime_role_uses_existing_owner_device_authorization` were started, then stopped with exit 143 when concurrent compilation reduced internal free space to 1.8 GiB (repository safety floor: 1.5 GiB). The added Rust endpoint test did not execute; do not count either command as passed. The full service build, isolated PostgreSQL red/green proof, and live native owner renewal/reopen are the completed verification evidence.
- Final drift guard passed (793 TypeScript sources, 11 strict configs), with three existing shared-checkout warnings: generated-file edits, unavailable Beads doctor output, and requested browser smoke. Shared-tree doctor: zero fatal, seven existing untracked-migration warnings. Scoped diff checks and launcher syntax passed. No commit/push hooks were run; no commit/push was requested.
- Removed owned temporary RPC probes and the empty disposable test database. Preserved the 3.3 GiB build cache at `/Volumes/HSMMarketVerify20261008/owner-runtime-build-20261009`, with `/private/tmp/company-owner-runtime-build` pointing to it. Internal free space recovered to 12 GiB; other sessions' artifacts were preserved.

Remaining limitation: the native first-run projection reports `model_not_ready`; native model discovery logs `initialize: app-server exited before responding`. Owner authentication is verified independently of provider/chat readiness.
