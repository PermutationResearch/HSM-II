# Company OS External Adapter Lane

This is the first Company OS-native external-adapter contract. It is inspired by
Paperclip's external adapter, but it is **Company OS-native first** and makes
**No Paperclip drop-in claim**.

## Product Contract

`adapter_type = "external"` means:

- Company OS does not run a server-side model for this wake.
- Company OS does not emit usage or `costUsd` for this wake.
- The external runner does the compute and writes results back through Company
  OS APIs, run events, task notes, connector sessions, and skills surfaces.
- The lane reuses existing `company_agents.adapter_config` rows and the
  verified-run timeline rather than creating a second ledger.

Capability declaration:

| Capability | Value |
| --- | --- |
| `supportsInstructionsBundle` | true |
| `supportsLocalAgentJwt` | true |
| `supportsSkills` | true |
| `requiresMaterializedRuntimeSkills` | false |
| `supportsModelProfiles` | false |

The runner, not Company OS, materializes desired skills. This keeps compute and
runtime-specific files outside the server while preserving a durable desired
state in the Company OS ledger.

## Wake Modes

`noop` is the default. It records a cost-safe wake plan and returns immediately.
Use this when an embodied local runner is already polling Company OS.

`webhook` sends a wake notification to `url` and then returns. The body shape is
intended to be compatible with existing runner workers: payload template plus
agent/run/context fields.

`bridged` is the live-mirroring mode. It is bounded by:

- `claimGraceMs` default `12000`: if no runner claims the wake, degrade to
  webhook/noop-style completion.
- `bridgedTimeoutMs` default `600000`: once claimed, finalize after runner
  silence.
- `bridgedMaxMs` default `3600000`: absolute lifetime cap.
- `pollIntervalMs` default `1500`: relay polling cadence.

These defaults are part of the safety contract: bridged wake behavior must not
hang runs indefinitely.

## Config Schema

The native schema is exposed at:

```text
GET /api/company/external-adapter/contract
```

The schema has two UI groups:

- **Wake:** `mode`, `url`, `method`, `headers`, `payloadTemplate`, `timeoutMs`,
  `claimGraceMs`, `bridgedTimeoutMs`, `bridgedMaxMs`, `pollIntervalMs`.
- **Runner:** `model`, `effort`, `maxTurnsPerRun`, `workspaceStrategy`,
  `instructionsFilePath`.

Runner fields are hints for the external runner. Company OS stores them and
reports them, but does not run a model because of them.

## Config Diagnostics

The config diagnostics surface is intentionally adapter-specific so operators
can test external wake configuration before assigning an agent to the lane.

Diagnostics are exposed at:

```text
POST /api/company/external-adapter/diagnose
```

with either the config directly or `{ "adapterConfig": { ... } }`.

Diagnostics:

- `noop` passes with an informational cost-safe check.
- `webhook` and `bridged` require an absolute `http(s)` URL.
- invalid URLs and unsupported protocols are errors.
- webhook/bridged configs without auth-like headers warn with
  `external_webhook_unauthenticated`.

## Integration Points

This first slice deliberately stops at a safe contract and diagnostic surface.
It reuses:

- `company_agents.adapter_type` and `adapter_config`
- markdown agent definitions and inline runtime declarations
- repo and Company OS skills
- connector accounts, sessions, and trigger subscriptions
- run execution events and verified-run output/cost badges
- `model_gateway.rs` for paid provider budget enforcement

Next implementation slice: make the worker dispatcher honor
`adapter_type = "external"` by producing a no-model wake run, then add bridged
relay endpoints for `/progress/:runId` and `/complete/:runId`.

## SearXNG Search Adapter

Company OS also has a concrete search-only external adapter path:

- tool: `company_web_search`
- primary backend: SearXNG JSON API when `SEARXNG_URL` or `searxng_url` is set
- fallback backend: existing `web_search` when SearXNG is missing, unreachable,
  returns invalid JSON, exceeds response limits, or fails HTTP
- bounded behavior: max 5 SearXNG pages, max 50 returned results, 10 second
  request timeout, and a 2 MiB JSON body cap
- supported search filters: `category` / `categories`, `language`,
  `time_range`, and `safesearch`

Direct curl shape:

```bash
curl -sS \
  "http://127.0.0.1:8888/search?q=agent+memory&format=json&categories=science&pageno=1"
```

Minimal Python shape:

```python
import requests

base = "http://127.0.0.1:8888"
results = []
for page in range(1, 4):
    response = requests.get(
        f"{base}/search",
        params={
            "q": "agent memory",
            "format": "json",
            "categories": "science",
            "pageno": page,
        },
        timeout=10,
    )
    response.raise_for_status()
    payload = response.json()
    page_results = payload.get("results", [])
    if not page_results:
        break
    results.extend(page_results)
```

Inside Company OS, agents should call:

```json
{
  "query": "latest pgvector indexing guidance",
  "category": "science",
  "pages": 2,
  "limit": 12
}
```

If `SEARXNG_URL` is not configured, or the self-hosted instance is down,
`company_web_search` returns a successful fallback result when the normal
`web_search` provider works and includes fallback metadata so the run receipt
still shows what happened.

## Paperclip-Parity Backlog

This SearXNG slice closes the self-hosted search adapter gap, but it does not
claim full Paperclip parity. The remaining important slices are:

- external runner dispatch: `adapter_type = "external"` should produce a
  no-model wake run, runner claim, progress relay, completion endpoint, and
  bounded bridged lifecycle tests
- routines: first-class routine definitions, routine runs, env/secrets,
  coalescing, wakeups, UI history, and broad action types
- per-agent budgets: monthly spend by agent ref, 80 percent warning, 100
  percent hard pause, override flow, and external-runner cost events
- role instructions: every hired role should own a canonical instruction/skill
  bundle with explicit owns/does-not-own scope and assignment validation
- receipts: task, routine, handoff, tool calls, comments, spend, output,
  policy, and adapter events should collapse into one operator-readable audit
  timeline
- install UX: install/register adapter, inspect capabilities, attach skills,
  migrate agent, diagnose config, and verify runner health from the product UI
