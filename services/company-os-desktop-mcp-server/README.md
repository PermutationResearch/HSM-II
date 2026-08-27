# Company OS Desktop MCP Server

This package is the separate high-risk Desktop MCP surface for Company OS. It exposes exactly:

- `company_os_desktop_observe`
- `company_os_desktop_computer`

The process never captures a screen or executes mouse/UI input itself. It calls server-owned Company OS HTTP routes, which must verify live adapter health, safe mode, run authority, immutable frame/snapshot identity, action authorization, settlement, and receipts.

## Default-denied configuration

The process refuses to connect unless all of these are explicit and valid:

```text
HSM_COMPANY_DESKTOP_API_BASE
HSM_COMPANY_API_BEARER_TOKEN
HSM_COMPANY_ID
HSM_COMPANY_PRINCIPAL_COMPANY_ID
HSM_COMPANY_PRINCIPAL_TOKEN
HSM_COMPANY_DESKTOP_RUN_ID
HSM_COMPANY_DESKTOP_RUN_GRANT
HSM_COMPANY_DESKTOP_RUN_GRANT_SIGNATURE
HSM_COMPANY_DESKTOP_ADAPTER_ID
HSM_COMPANY_DESKTOP_ADAPTER_GENERATION
HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY=1
```

The company and principal-company values must match, and the adapter ID must be a UUID. Every tool call also re-reads the server-owned adapter readiness projection and refuses a stale company, run, adapter, or generation binding.

## Safety contract

- Coordinate actions require the immutable `frame_id` returned by `observe`.
- Semantic actions require an immutable `snapshot_id` and `node_ref` returned by an accessibility observation.
- Inputs are strict and bounded.
- `computer` accepts exactly one action per call; it does not accept action batches.
- There is no shell, command, script, executable, arbitrary HTTP, or raw native-adapter input.
- HTTP requests are pinned to the configured API origin and refuse redirects.
- Transport, principal, run-grant, adapter identity, and adapter generation are sent on every request.
- Only after a successful readiness-plus-tool round trip, the client records a company-scoped `desktop_bridge` readiness observation using the request idempotency key and returned frame/snapshot identity. Startup and failed desktop calls never mark the bridge ready.

The client inserts the server-owned wire-schema constants; callers do not supply them. Observe sends `hsm.company_os.desktop_observe.v1`. Computer sends `hsm.company_os.desktop_computer.v1` and supports the bounded server operation set: `click`, `double_click`, `move`, `scroll`, `focus_node`, `set_value`, `type_text`, and `key`.

## Development

```bash
npm install
npm run typecheck
npm test
```
