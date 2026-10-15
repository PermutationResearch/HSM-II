# Outside agents and desktop chats

Company OS provides a desktop MCP connector with browser approval. Zeron exposes
it in **Settings → Connections → Outside agents**. The Company Console also has
`/outside-agents?company_id=<company UUID>`.

## Connect an agent

1. Open Outside agents and choose **Copy MCP URL**. The desktop checks that the
   configured connector responds with the MCP authorization challenge.
2. Add that URL as an HTTP MCP server in an OAuth-capable agent client.
3. Sign in to Company OS on a registered human device. Review the client name,
   callback URL, desktop device, access level, and projects. Client names are
   self-declared; inspect the callback before approving.
4. Approve **Read only** or **Manage chats**. The client completes authorization
   automatically. Revoke access from the same Outside agents screen.

Read only exposes device/project discovery, harness/model discovery, chat lists,
chat details, transcripts, and waiting for a turn. Manage chats additionally
allows creating a project chat, sending a new run, interrupting, and archiving.
Create/send currently require the Codex harness, whose driver enforces the
requested sandbox. Other harnesses remain available for reading approved chats.
The first version refuses queue/steer sends into a busy chat. It cannot answer
approval dialogs or launch work above `workspace-write`; automatic approval is
disabled. Project selection uses Zeron project IDs; an empty selection grants no
projects. All projects is an explicit choice.

## Local setup

The connector needs the updated Company OS API and database migration, Console,
and Zeron executable from `external/company-os-desktop`. Start the Zeron engine
before the connector. Native changes live in that separate Git checkout.

```sh
npm --prefix services/company-os-mcp-server run build
HSM_COMPANY_OS_OUTSIDE_AGENTS=1 \
HSM_COMPANY_OS_OUTSIDE_AGENT_DESKTOP_EXECUTABLE=/absolute/path/to/company-os-desktop \
bash scripts/company-os-up.sh
```

The launcher starts and supervises the bridge with its existing private Company
OS principal binding. It exports the same resource and Console origin to the API
and bridge. Defaults are `http://127.0.0.1:3853/mcp` and
`http://127.0.0.1:3050`. If the API is already running, restart it with these
variables before starting `bash scripts/company-os-outside-agents.sh`:

```sh
export HSM_COMPANY_OS_REMOTE_MCP_RESOURCE=http://127.0.0.1:3853/mcp
export HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID=<company-uuid-from-your-private-bridge-binding>
export HSM_COMPANY_OS_CONSOLE_ORIGIN=http://127.0.0.1:3050
export HSM_COMPANY_OS_OUTSIDE_AGENT_DESKTOP_EXECUTABLE=/absolute/path/to/company-os-desktop
```

One resource serves one company. The API advertises it only for
`HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID`; the launcher derives that ID from its
private canonical binding and refuses a mismatch. The executable and running
engine must include the new outside-agent grant guard. Configure
`ZERON_IPC_PORT` if the desktop uses a nondefault local IPC port. The bridge
discovers and pins the actual local desktop device; a configured
`HSM_COMPANY_OS_OUTSIDE_AGENT_DEVICE_ID` must match it.

## Hosted agent clients

A cloud agent cannot reach your machine's loopback address. Supply a reachable
HTTPS resource URL with `HSM_COMPANY_OS_REMOTE_MCP_RESOURCE`, an HTTPS Console
origin with `HSM_COMPANY_OS_CONSOLE_ORIGIN`, and route that resource origin's
`/mcp`, `/oauth/*`, and `/.well-known/*` to the bridge. The proxy must preserve
the public Host header. Keep the bridge loopback-bound behind the proxy, or
configure `HSM_COMPANY_OS_REMOTE_MCP_HOST` and
`HSM_COMPANY_OS_REMOTE_MCP_PORT` deliberately. Browser clients also need their
exact origins in comma-separated `HSM_COMPANY_OS_REMOTE_MCP_ALLOWED_ORIGINS`.
Use a protected Console operator login and a registered human device.

The bridge implements public-client registration, S256 PKCE, one-use codes,
resource-bound opaque tokens, and rotating refresh tokens. Company OS stores
credential hashes and redacted action receipts. Every HTTP request and tool
dispatch rechecks consent. Session IDs cannot be used with another grant.
Revocation prevents subsequent requests; it does not roll back a run already
started. Existing legacy remote Company OS MCP authentication modes remain
available separately.

## Verification

```sh
npm --prefix services/company-os-mcp-server run typecheck
cd services/company-os-mcp-server
node --import tsx/esm --test src/outside-agent-server.test.ts
```

The HTTP tests require temporary loopback listening sockets. Console consent
tests are in `web/company-console/scripts/outside-agent-consent.test.mjs`.
Before shipping a native app bundle, rebuild it and smoke-test one real OAuth
client against a migrated API: copy URL, approve read-only, refuse a write,
approve manage chats, create/send/interrupt a scoped chat, and revoke access.
