# Security and phased rollout

## Security commitments

- Release bundles require a pinned public-key fingerprint, detached manifest
  signature, and checksums before binary installation.
- The daemon runs under the employee account with no elevated filesystem or
  workspace privilege. The Linux unit sets `NoNewPrivileges` and `PrivateTmp`.
- Re-running the installer replaces only verified Company OS binaries and
  preserves local sessions. Uninstall keeps sessions unless `--purge` is given.
- Telemetry is allow-listed by event type and rejects privacy-sensitive
  attribute names before export. An `off` policy prevents export.
- Remote diagnostics must be signed, auditable, and visibly prompted unless an
  administrator’s policy explicitly permits them.

Threat-model reviews before release cover a malicious policy service, stolen
enrollment token, compromised release artifact, and a harness attempting to
escape its granted process capabilities. Ship an SBOM and a DSR workflow with
each release.

## Delivery sequence

| Phase | Exit criterion |
|---|---|
| 0 | Signed bundles, idempotent install/uninstall, user services, `status`, `doctor`, and offline local policy work on all three OS families. |
| 1 | Native harness gallery launches/attaches approved adapters and provider gateways. |
| 2 | Policy-gated telemetry ingestion and device inventory pass privacy fixtures. |
| 3 | Signed policy commands, version pinning, device revoke/restart notices, and audit trails are live. |
| 4 | SSO, MDM production packages, air-gap release signing, and customer-managed telemetry sinks are accepted. |

Do not advance to fleet commands until Phase 0 is boringly reliable in fresh,
repeat-install, uninstall-preserve, and offline acceptance environments.
