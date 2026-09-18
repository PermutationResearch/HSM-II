# Device-to-control-plane join map

This note names the existing Company OS authority for every device endpoint.
It prevents the employee device plane and internal console from becoming two
products. “Gap” means there is no live route with the required authority yet;
the Phase 0 OpenAPI contract remains the adapter boundary until that route is
implemented.

| Device contract | Existing source of truth | Console consumer | Join decision | Remaining work |
|---|---|---|---|---|
| `POST /v1/devices/enroll` | `runtime_daemon_credentials` and `daemon_auth::mint_daemon_credential` already bind a credential to `(company_id, device_id, agent_ref)` and store only its digest. | Runtime dashboard uses authenticated runtime-daemon rows. | Add one short-lived enrollment-token exchange that calls the existing mint operation; do not add a second credential table. | Minting is currently operator CLI/database authority only. No device enrollment HTTP exchange exists. |
| Device register | `POST /api/company/companies/{company_id}/runtime/daemons/register` | `RuntimeDashboardPanel` reads `/api/company/companies/{company_id}/runtime/daemons`. | Register `companyos-daemon` as `agent_ref=companyos-device`; put version, channel, policy hash, and coarse health in existing metadata. | Device reporter is not wired to this route yet. |
| Device heartbeat | `POST /api/company/companies/{company_id}/runtime/daemons/{device_id}/heartbeat` | The same Runtime Dashboard calculates online/offline state from the ledger heartbeat. | Reuse this tenant-scoped authenticated heartbeat for managed fleet health. | Extend the accepted metadata schema with explicit device-policy fields and commands acknowledged. |
| Credential rotate/revoke | `daemon_auth::mint_daemon_credential(..., rotate=true)` and `revoke_daemon_credential` | Credential summaries are server-owned; lifecycle receipts already enter `governance_events`. | Expose governed admin routes around the existing operations. Never return a stored token; rotation returns plaintext once. | HTTP/admin-console actions are absent. |
| `GET /v1/devices/{device_id}/policy` | Governance ledger plus active runtime-policy routes: `GET /api/company/companies/{company_id}/runtime-policy/active` and policy receipts in `governance_events`. | Existing policy and prompt surfaces consume the active runtime policy. | Keep `companyos.device-policy.v1` as the device schema. Add a thin, signed projection from a governed device-policy document; do not reinterpret the agent RuntimePolicy as device policy. | No governed device-policy document or signature route exists yet. RuntimePolicy is related authority, not schema-compatible. |
| Inventory list/show | `runtime_daemons` | `RuntimeDashboardPanel`; `/workspace/daemons` is a different DAEMON.md product surface and must not be reused. | The runtime dashboard is the managed-device fleet view. | Add device-specific columns/actions instead of relying on the anonymous Fleet telemetry page. |
| Telemetry batch | Existing collector: `POST /api/company/telemetry/v1/ingest`, tables `fleet_installs` and append-only `fleet_events`; read route `/api/company/telemetry/v1/fleet`. | `/workspace/fleet` through `/api/fleet`. | Add a strict translator from `companyos.telemetry.v1` events to the existing envelope, or update the collector to accept both explicitly. Keep the device allow-list authoritative before export. | Current collector uses `hsm.telemetry.v1`, is global rather than tenant-scoped, and represents opt-in anonymous installs—not managed inventory. |
| Signed remote commands | Governance receipts exist in `governance_events`; no device command queue exists. | No current console action surface. | Add a tenant-scoped command ledger keyed by device and signed command digest; delivery rides the authenticated heartbeat. | Update, restart, quarantine, revoke, acknowledgement, and employee notices are gaps. |
| Rollout pin | Existing extension rollouts are for extensions, not device releases. | Extension rollout UI is not a device updater. | Add a governed device-release policy projected into `companyos.device-policy.v1.update`; do not reuse extension rollout rows. | Device version-pin and percentage-rollout authority are gaps. |

## One inventory, two telemetry purposes

Managed device inventory is `runtime_daemons` because it is company-scoped,
identity-bound, authenticated, and already displayed by the internal console.
`fleet_installs` remains the privacy-limited product-health collector for
explicitly opted-in anonymous installations. A managed heartbeat may also emit
approved product telemetry, but the anonymous collector never grants device
authority and never becomes the management ledger.

## Source-of-truth decision

- Device policy schema: `companyos.device-policy.v1` in the device crate.
- Device identity and credential liveness: existing `runtime_daemon_credentials`.
- Managed inventory and heartbeat: existing `runtime_daemons`.
- Audit: existing `governance_events`.
- Employee-device UI/engine: `companyos` + `companyos-daemon`.
- Internal administration: existing Company Console surfaces, extended in place.

No endpoint in `control-plane.openapi.yaml` should be backed by an independent
mock once its mapped route is live.
