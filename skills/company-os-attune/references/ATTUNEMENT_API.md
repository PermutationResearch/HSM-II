# Attunement API reference

The contract between an attunement's `main.js` and the sidecar. Source of truth:
`services/company-os-attune/src/bootstrap.ts` and `src/bridge.ts`.

## Page-side object

Your script body runs inside a wrapper that supplies `attune`. Do not reach for
`window.__attune` directly — the scoped object is what gets torn down on reload.

| Member | Type | Notes |
| --- | --- | --- |
| `attune.name` | `string` | The manifest name. |
| `attune.read(query, params)` | `Promise<unknown>` | Answered by the sidecar. Rejects on a query that is not allowlisted, on a bad parameter, or after 30s. |
| `attune.root()` | `HTMLElement` | A `<div data-attune-root="<name>">` appended to `<body>`, removed automatically on dispose. Mount everything inside it. |
| `attune.onCleanup(fn)` | `void` | Runs on dispose, in reverse registration order. Use for timers and observers. |
| `attune.signal` | `AbortSignal` | Aborted on dispose. Pass to `addEventListener(..., { signal })` and listeners clean themselves up. |
| `attune.log(...args)` | `void` | Prefixed console logging. |

### Lifecycle

Applying an attunement disposes any previous instance of the same name first, so a file save
replaces rather than stacks. Dispose aborts the signal, runs cleanups in reverse, and removes the
root. A script that throws during apply is disposed rather than left half-mounted.

The runtime is idempotent across re-injection and is re-applied after the renderer reloads
(`Page.loadEventFired`).

### Style handling

Injected via a constructable `CSSStyleSheet` on `document.adoptedStyleSheets` — an inline
`<style>` element does not survive a host app's `style-src 'self'` policy. See the CSP section of
the skill.

Scope every rule under `[data-attune-root="<name>"]` so nothing leaks into the host app.

## Bridge queries

All reads. Path templates live in `READ_QUERIES` in `src/bridge.ts`; `companyId` falls back to
`HSM_COMPANY_ID`.

| Query | Path parameters | Search parameters |
| --- | --- | --- |
| `health` | — | — |
| `companies` | — | — |
| `company` | `companyId` | — |
| `dashboard` | `companyId` | — |
| `tasks` | `companyId` | `state`, `agent`, `limit`, `offset` |
| `task_events` | `companyId`, `taskId` | `limit` |
| `agent_runs` | `companyId` | `state`, `limit`, `offset` |
| `agent_run` | `companyId`, `runId` | — |
| `run_events` | `companyId`, `runId` | `limit` |
| `projection_health` | `companyId` | — |

Parameter values must match `^[A-Za-z0-9_.:-]{1,128}$`; anything else is rejected rather than
encoded, so a renderer cannot traverse to another route. Unknown search parameters are dropped,
not forwarded.

### Task shape

`tasks` returns `{ tasks, limit, offset, next_offset }`. Fields worth rendering:

| Field | Notes |
| --- | --- |
| `title`, `display_number` | `display_number` is the human-facing id. |
| `state` | Free text in the schema. Observed: `open`, `ready`, `in_progress`, `waiting`, `blocked`, `review`, `done`, `completed`, `closed`, `cancelled`. Bucket unknown states rather than dropping them. |
| `requires_human` | The signal worth surfacing most prominently. |
| `run` | `null`, or `{ status, tool_calls, log_tail, finished_at, updated_at }` for the live run. |
| `owner_persona`, `checked_out_by` | Who holds it. |
| `priority`, `due_at`, `blocked_by_task_id` | Ordering and blockage. |

## Adding a query

Add an entry to `READ_QUERIES` — a fixed path template under `/api/company/` plus its permitted
search parameters — and a case to `src/bridge.test.ts`. Do not accept a caller-supplied path, and
do not add a write. Writes belong to the Company OS MCP tools, which carry the operating
contract.

## Rendering safely

Company OS content is operator data, and some of it (task titles, log tails, email subjects)
originates outside the company. Build DOM with `createElement` + `textContent`. Never
`innerHTML` a value that came back from the bridge — you would be injecting it into a host
application's renderer, not your own page.
