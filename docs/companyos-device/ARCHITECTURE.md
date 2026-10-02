# Company OS device plane

Company OS is the employee control plane for coding harnesses. It is not a
coding harness itself. The tracked Phase 0 implementation is
[`crates/companyos-device`](../../crates/companyos-device): the `companyos`
CLI, `companyos-daemon`, local policy validator, adapter registry, safe
telemetry vocabulary, and service/install contracts.

## Two planes, one trust model

Company OS has two distinct authoritative planes. They share organization
identity, signed policy revisions, and device-bound credentials, but neither
may become the other's store of record.

| Plane | Governs | Source of truth |
|---|---|---|
| Operating ledger | Company tasks, agents, memory, approvals, spend, evidence, runs, policies, and outcomes | Company OS / Postgres |
| Endpoint and fleet management | Device identity, daemon health, installed harnesses, updates, local policy enforcement, privacy-safe telemetry, and quarantine | The device agent plus Company OS device records |

The operating ledger answers what work happened, who owned it, what evidence
supports it, and whether it was allowed. The fleet plane answers which endpoint
may do permitted work, under what local policy, with what harnesses, and whether
it is healthy.

The sole cross-plane interface is intentionally narrow:

```text
Company OS organization identity + signed policy
    -> device enrollment / policy synchronization
    -> local daemon enforces permitted harnesses and records safe receipts
    -> health and secret-free receipts return to the Company OS ledger
```

The fleet plane never owns tasks, memory, approvals, or company truth. The
operating ledger never requires an always-on control connection for local work.
That preserves offline operation, bounds the blast radius of an endpoint
compromise, and prevents a device-management shadow ledger.

## Four planes

| Plane | Responsibility | Trust boundary |
|---|---|---|
| Device | Native UI/CLI, daemon, session metadata, adapters, OS keychain | Employee machine; source and session bodies stay here. |
| Control | Tenant/device inventory, signed policy, release pinning, commands | Company service; it receives only policy-approved metadata. |
| Sync | Optional session metadata synchronization | Disabled in personal mode; never uploads a local-only session implicitly. |
| Adapter | Harness and provider integration manifests | A subprocess/endpoint capability boundary; no core rewrite for a new adapter. |

The daemon is deliberately useful offline. It persists the last valid policy,
does not require an account in local mode, and must use timeout/retry/backoff
for any future control-plane request. A command received from the control plane
must have a signature, least-privilege capability, audit record, and employee
notice before it is applied.

## Local state

| OS | Config | Data | Log |
|---|---|---|---|
| Linux | `~/.config/companyos` | `~/.local/share/companyos` | `~/.local/share/companyos/logs/companyos.log` |
| macOS | `~/Library/Application Support/Company OS/config` | `~/Library/Application Support/Company OS/data` | `~/Library/Application Support/Company OS/logs/companyos.log` |
| Windows | `%APPDATA%\CompanyOS\config` | `%APPDATA%\CompanyOS\data` | `%APPDATA%\CompanyOS\logs\companyos.log` |

Private local directories are mode `0700` on Unix and policy files are mode
`0600`. Secrets are never accepted in the policy document or written to logs.
The runtime obtains provider credentials only through the OS keychain or a
managed vault adapter.

## Current product boundary

The device runtime now has a live, authenticated local IPC heartbeat; functional
service controls; policy-bounded repair; Claude Code and Codex process control;
and a native macOS SwiftUI window. Device enrollment transport, the managed
fleet command plane, production artifact signing keys, notarization, and release
CI are intentionally not claimed as completed by this repository. Their
request/response and packaging inputs are defined in the adjacent OpenAPI and
release contracts so those additions do not change the local privacy model.

The endpoint-by-endpoint integration decision is recorded in
[CONTROL_PLANE_JOIN_MAP.md](CONTROL_PLANE_JOIN_MAP.md). Managed inventory uses
the existing tenant-scoped runtime-daemon ledger; the anonymous fleet telemetry
collector remains a separate, non-authoritative product-health surface.

## Local interactive harness workflow

On an installed macOS or Linux endpoint, `companyos harness run` starts an
approved Claude Code or Codex adapter in the selected workspace and attaches
the current terminal:

```sh
companyos adapters list
companyos harness run claude-code --workspace "$PWD"
```

The command prints a session ID. Press **Ctrl+]** to detach while leaving the
local harness session running. Reattach later with
`companyos harness terminal <session-id>`; stop it with
`companyos harness stop <session-id>`. The daemon stores terminal output in its
local session log and records only byte counts for operator input. The
workspace root, adapter, and model-provider rules in the current device policy
are checked at launch.

While attached, **Ctrl+C** sends SIGINT to the managed harness process group.
The client polls terminal input directly, so detach does not leave a background
reader consuming later shell input. Its raw-mode guard restores terminal
settings on normal return and error paths.

This interactive terminal transport currently requires a Unix PTY. The
headless `harness launch`, `input`, and `events` commands remain available as
separate control surfaces. The source tree includes a local-first installer,
but a working packaged release still depends on configured release signing
keys and published artifacts.

## Native coding-session migration

`companyos migrate` is an endpoint-local CLI workflow. Native session stores
belong to the employee's machine, so the hosted Console and AgentChat do not
read or upload transcript bodies. A future graphical workflow must invoke the
local device capability and return only the content-free migration manifest.

The bridge exposes all 18 upstream formats on Linux. On macOS it permits
best-effort transfers between Claude Code and Codex only; the pinned upstream
0.11.0 release identifies Linux as its supported operating system, so this
macOS path is not upstream-certified. Windows migration is disabled.
