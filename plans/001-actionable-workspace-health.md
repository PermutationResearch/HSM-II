# Plan 001: Make Workspace Health Failures Actionable

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report; do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat 8051d41..HEAD -- web/company-console/app/api/company/[[...path]]/route.ts web/company-console/app/context/WorkspaceContext.tsx web/company-console/app/components/console/ConsoleAppShell.tsx web/company-console/app/lib/hsm-queries.ts`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on mismatch, stop and report.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: dx
- **Planned at**: commit `8051d41`, 2026-06-13
- **Completed**: 2026-06-13

## Why this matters

Operators repeatedly reported "API health failed", "Postgres not configured", and "Company OS API unavailable" while trying to use AgentChat. The backend can be healthy and still produce confusing UI if the browser, Next proxy, Rust API, or Postgres leg is the real problem. This plan turns health into a small diagnostic state machine so the sidebar tells the operator what is wrong and which local URL to check.

## Current state

- `web/company-console/app/api/company/[[...path]]/route.ts` proxies same-origin `/api/company/*` to Rust. On fetch failure it returns a 503 JSON body with `error: "Company OS API unavailable"`, `upstream`, and raw `detail` at lines 40-48.
- `web/company-console/app/lib/hsm-queries.ts` fetches `${apiBase}/api/company/health` or `/api/company/health`; on non-OK it throws only `health ${r.status}` at lines 60-72 and returns only `postgres_configured` and `postgres_ok` at lines 73-77.
- `web/company-console/app/context/WorkspaceContext.tsx` exposes only `postgresConfigured`, `postgresOk`, and `apiHealthError` at lines 28-33 and derives false-y values from missing health at lines 70-76.
- `web/company-console/app/components/console/ConsoleAppShell.tsx` renders `API health failed` when `apiHealthError` is set and `Postgres not configured` or `Postgres not responding` when health booleans are false at lines 539-549.

Relevant verified runtime evidence from this review:

- `GET http://127.0.0.1:3050/api/company/health` returned 200 with `postgres_configured=true`, `postgres_ok=true`, `primary_provider=openrouter`, and `openrouter_platform_key_configured=true`.
- `GET http://127.0.0.1:3050/api/agent-chat-runtime` returned 200 with `chat.provider=openrouter`, `chat.model=openai/gpt-oss-120b:free`, and `worker.console_backend="native ReAct · openai/gpt-oss-120b:free"`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Typecheck | `npx tsc -p web/company-console/tsconfig.json --noEmit` | exit 0, no TypeScript errors |
| Contract tests | `node --test web/company-console/scripts/product-surface-contract.test.mjs web/company-console/scripts/agent-chat-provider.test.mjs` | all tests pass |
| Local health smoke | `curl -sS -i http://127.0.0.1:3050/api/company/health \| head -n 20` | HTTP 200 when stack is running |

## Scope

**In scope**:
- `web/company-console/app/api/company/[[...path]]/route.ts`
- `web/company-console/app/lib/hsm-queries.ts`
- `web/company-console/app/context/WorkspaceContext.tsx`
- `web/company-console/app/components/console/ConsoleAppShell.tsx`
- Focused tests in `web/company-console/scripts/product-surface-contract.test.mjs` if needed

**Out of scope**:
- Changing Rust health semantics in `src/company_os/http_api.rs`
- Changing startup scripts
- Reading or printing secret values from `.env*`

## Steps

### Step 1: Preserve diagnostic fields from health responses

Update the health query type shape so the client keeps enough information to classify failure:

- HTTP status when the proxy responds non-OK.
- Stable error code or message from the proxy body.
- Upstream origin as a label only; do not expose secret-bearing URLs.
- `agent_runtime.worker.primary_provider` and `model_gateway.openrouter_platform_key_configured` when present.

Keep the existing booleans because many components already consume them.

**Verify**: `npx tsc -p web/company-console/tsconfig.json --noEmit` -> exit 0.

### Step 2: Derive a typed health display state

In `WorkspaceContext.tsx`, derive a typed state such as `loading | ok | api_unreachable | postgres_missing | postgres_down | model_key_missing | unknown`. Avoid treating `undefined` health as "Postgres not configured"; reserve that label for a real 200 response with `postgres_configured === false`.

**Verify**: `npx tsc -p web/company-console/tsconfig.json --noEmit` -> exit 0.

### Step 3: Replace the generic sidebar warning copy

In `ConsoleAppShell.tsx`, map the typed state to concise operator-facing text:

- `api_unreachable`: "Rust API unreachable"
- `postgres_missing`: "Postgres URL missing"
- `postgres_down`: "Postgres not responding"
- `model_key_missing`: "OpenRouter key missing"
- `unknown`: "Health check unavailable"

Keep detailed raw error text in the `title` tooltip, not the visible label. The sidebar should stay compact and should not expose stack traces.

**Verify**: `node --test web/company-console/scripts/product-surface-contract.test.mjs` -> all tests pass.

## Test plan

- Add or update a lightweight contract test that asserts the sidebar source contains distinct strings for Rust API, Postgres URL, Postgres response, and OpenRouter key states.
- If existing tests already cover the sidebar, extend those rather than creating a separate broad test file.
- Run the typecheck and contract tests listed above.

## Done criteria

- [x] Missing health data no longer maps to "Postgres not configured".
- [x] The visible sidebar label distinguishes Rust API unreachable, missing DB URL, DB down, and missing model key.
- [x] Raw proxy details remain available only as a tooltip/developer detail.
- [x] `npx tsc -p web/company-console/tsconfig.json --noEmit` exits 0.
- [x] Focused contract tests exit 0.
- [x] `plans/README.md` status row updated.

## STOP conditions

Stop and report back if:

- The Rust health endpoint no longer returns `postgres_configured` and `postgres_ok`.
- Fixing the UI requires changing startup or environment loading behavior.
- Any required change would print or persist secret values.

## Maintenance notes

Reviewers should check this in the actual in-app browser with the API stopped, with Postgres intentionally unset, and with a healthy stack. The point is not more red text; the point is reducing operator confusion during the first two minutes of use.
