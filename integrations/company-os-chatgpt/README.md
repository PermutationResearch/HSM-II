# Company OS for ChatGPT / Codex

Local MCP plugin for hosts supporting OpenAI MCP Extensions. Includes a Company
OS sidebar entrypoint, a Work & Evidence chat tab, and eleven company-scoped
read tools. The app renders bounded task, approval, and run snapshots, refreshes
on demand, and lets you inspect a run by UUID. Expand source data to see canonical
results and evidence; a successful read does not imply external completion.

## Build and connect

From the repository root:

```sh
npm ci --prefix integrations/company-os-chatgpt --ignore-scripts
npm --prefix integrations/company-os-chatgpt run build
company-os login
```

Use the existing installed Company OS CLI for login. For a remote Company OS
host, use `company-os login --console-url https://HOST --device`. Complete the
Company OS authorization screen, then load this directory as a local plugin
using your host's plugin development/install UI:

```text
integrations/company-os-chatgpt
```

The manifest follows OpenAI's Bits & Bolts local plugin example. The MCP command
is `node ./dist/server.js`, with the plugin root as its working directory. Build
before loading it. Reload the plugin after changing the selected company/session.
Use the Company OS sidebar entry or open Work & Evidence within a chat. The
onboarding skill explains the login flow without requesting credentials in chat.

## Authority and authentication

The server resolves the existing Company OS CLI session or private host binding
through the canonical authentication client. No secrets are embedded in the
manifest, HTML, or build output. Credential refresh uses the existing client;
a changed company or host requires restarting the plugin. Each process binds
one company, refuses cross-company arguments before forwarding, and exposes a
fixed read-only catalog regardless of environment tool allowlists.

Calls traverse an in-memory MCP connection to the canonical Company OS server,
preserving its validation, governance, audit, redaction, result bounds, and
receipt presentation. The plugin does not implement a separate ledger or use
raw HTTP handlers. The UI calls tools through the host bridge and has no direct
network access. Company OS content is rendered as text, never injected HTML.

## Verification

```sh
npm --prefix integrations/company-os-chatgpt run build
npm --prefix integrations/company-os-chatgpt test
```

Protocol tests cover discovery, UI resource reads, canonical task results,
pre-dispatch cross-company refusal, and partial overview failures. They use a
fixture HTTP provider, not a running customer host.

## Release boundaries

This is a local plugin, not a published directory listing or a multi-user hosted
connector. It requires an existing Company OS installation/session and a local
Node-capable plugin host. Classic ChatGPT web compatibility is not established.
No task creation, run dispatch, approval decisions, resource mentions, or
structured settings are shipped in this first release. Those need their own
host integration and authorization verification. Native host rendering and
live Company OS login still require a manual end-to-end check. A fixture-host
browser smoke passes initial rendering, safe text handling, run inspection, and
refresh. Run it with `node integrations/company-os-chatgpt/test/browser-smoke.mjs`
from the repository root when Playwright and its Chromium browser are installed.
`COMPANY_OS_PLAYWRIGHT_MODULE` can name an alternate Playwright module path;
`COMPANY_OS_BROWSER_EXECUTABLE` can select an installed Chrome executable.

References:
- https://github.com/openai/mcp-extensions
- https://github.com/openai/mcp-extensions/blob/main/docs/spec.md
- https://github.com/openai/mcp-extensions/tree/main/plugins/bits-and-bolts
