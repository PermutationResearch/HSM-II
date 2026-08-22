# Plan 009: Make Workspace Detail Links Company-Scoped

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report — do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat bb136aaa..HEAD -- web/company-console/app/context/WorkspaceContext.tsx web/company-console/app/components/console/VerifiedRunTimeline.tsx web/company-console/app/workspace/runs web/company-console/app/workspace/agents web/company-console/app/workspace/workflows web/company-console/app/components/console/RunTimelineChart.tsx web/company-console/app/components/console/AgentRunsPanel.tsx web/company-console/app/components/console/WorkspaceProjectsNav.tsx web/company-console/app/components/workspace/WorkflowDefinitionCatalog.tsx web/company-console/app/components/workspace/VoiceToVerifiedTaskPanel.tsx web/company-console/app/components/console/ConsoleAppShell.tsx web/company-console/scripts`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on a mismatch, stop and report.

## Status

- **Priority**: P1
- **Effort**: L
- **Risk**: HIGH
- **Depends on**: plans/008-canonical-console-wire-contract.md
- **Category**: bug
- **Planned at**: commit `bb136aaa`, 2026-08-11

## Why this matters

The current workspace selection is mutable client state, not part of a detail URL. Opening a copied run, agent, or workflow link can therefore fetch the object under whichever company the browser currently selected — including the first company fallback — or show an empty/error state for the wrong tenant. A canonical company-qualified URL makes the tenant context durable, gives operators shareable links, and prevents a detail page from silently changing meaning when the header selection changes.

## Current state

- `web/company-console/app/context/WorkspaceContext.tsx:30-34` exposes one mutable `companyId`; `:129-138` initializes it from local state and falls back to `companies[0]` when no selection is present.
- `web/company-console/app/workspace/runs/[runId]/page.tsx:3-15` accepts only `runId` and renders `VerifiedRunTimeline` without a route company.
- `web/company-console/app/components/console/VerifiedRunTimeline.tsx:23-40` reads `companyId` from mutable context and fetches the run story with it at `:26-30`.
- `web/company-console/app/workspace/agents/[agentId]/page.tsx:52-61` and `web/company-console/app/workspace/workflows/[workflowId]/page.tsx:50-78` have the same pattern: the route contains only the object ID, while data fetching uses context `companyId`.
- `web/company-console/app/lib/run-story.ts:323-342` requires both company ID and run ID for the server-authoritative story endpoint, so the client is currently supplying the missing scope from mutable state.
- Generated links omit company context: `workspace/runs/page.tsx:42,110`, `RunTimelineChart.tsx:334-348`, `AgentRunsPanel.tsx:292,387,722`, `WorkspaceProjectsNav.tsx:139`, `WorkflowDefinitionCatalog.tsx:107`, `VoiceToVerifiedTaskPanel.tsx:412`, and `workspace/agents/page.tsx:142` all use `/workspace/<kind>/<id>` forms.
- `ConsoleAppShell.tsx:242-290` has breadcrumb logic for the unscoped paths, so the shell and route contract must be updated together.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Console typecheck | `npx tsc -p web/company-console/tsconfig.json --noEmit` | exit 0 |
| Route contracts | `node --test web/company-console/scripts/run-story-surface-contract.test.mjs web/company-console/scripts/verified-task-run-contract.test.mjs web/company-console/scripts/workflow-definition-catalog-contract.test.mjs` | all tests pass |
| New scope contract | `node --test web/company-console/scripts/company-scoped-route-contract.test.mjs` | canonical links and explicit route scope assertions pass |
| Browser-independent route scan | `rg -n '/workspace/(runs|agents|workflows)/\$|/workspace/(runs|agents|workflows)/\{' web/company-console/app` | only documented legacy shims or test fixtures remain |
| Diff hygiene | `git diff --check` | no whitespace errors |

## Scope

**In scope**:

- New canonical detail routes under `/workspace/companies/[companySlug]/runs/[runId]`, `/agents/[agentId]`, and `/workflows/[workflowId]` (use this prefix unless the existing Next route tree makes an equivalent explicit company segment necessary)
- The three current detail pages as route shims or compatibility aliases
- `WorkspaceContext.tsx`, `VerifiedRunTimeline.tsx`, the workflow/agent detail fetch boundaries, and a small route helper
- All generated detail links listed in Current state and corresponding breadcrumb/shell logic
- `run-story-surface-contract.test.mjs`, `verified-task-run-contract.test.mjs`, workflow route contracts, and a new company-scoped route contract test

**Out of scope**:

- Changing Rust tenant authorization or weakening the company-qualified API paths.
- Converting every static workspace page to a company segment in this plan; unscoped catalog pages may continue to use the selected company, but every object detail link must carry its scope.
- Changing company IDs/slugs in the database or adding a second company identity field.
- Silently choosing the first company when a detail link cannot be resolved.

## Steps

### Step 1: Define and test the canonical route grammar

Add a small route helper that accepts a canonical company slug and returns encoded detail URLs. Use `/workspace/companies/<companySlug>/<kind>/<objectId>` for run, agent, and workflow detail pages. Treat the slug as a URL identifier and encode object IDs; do not interpolate arbitrary display names.

Add the new route directories/pages. Each detail page must derive the API company ID from the route slug through the loaded `HsmCompanyRow` list (the canonical raw type from Plan 008) and must pass that resolved ID explicitly to its data-fetching component. A missing/unknown slug is a route error or an explicit company chooser, not a fallback to `companies[0]`.

**Verify**: `node --test web/company-console/scripts/company-scoped-route-contract.test.mjs` → canonical grammar, slug encoding, and no implicit first-company detail fallback are asserted.

### Step 2: Make detail fetches accept explicit route scope

Change `VerifiedRunTimeline` to receive `companyId` (and, where useful, `companySlug`) from its route wrapper instead of reading it as the authority from `WorkspaceContext`. Apply the same rule to agent and workflow detail pages: context may provide the company list and UI selection synchronization, but the route slug determines the ID used for the request.

When the slug resolves, synchronize the header selection to that company only as a UI convenience. If the user changes the header while a detail page is open, do not change the detail query’s company key or fetch the same object under a new company; navigate explicitly or keep the route company authoritative.

**Verify**: `npx tsc -p web/company-console/tsconfig.json --noEmit` and the run/workflow contract tests → pass; the route detail components no longer use a mutable context company as their only scope.

### Step 3: Update every generated link and shell breadcrumb

Replace the unscoped detail URLs in the listed run/agent/workflow indexes, charts, panels, task completion surfaces, and workflow catalog with the route helper using the selected row’s `company_id`/company slug. If a row lacks a company field, obtain it from the query that produced the row or stop and report; do not infer it from current context at link-render time.

Update `ConsoleAppShell` breadcrumb matching and labels for `/workspace/companies/<slug>/...`. Preserve query parameters such as agent tabs and workspace paths after the canonical path. Add contract assertions that all production-generated detail links use the helper or contain the explicit company segment.

**Verify**: the route scan shows no new unscoped generated links; `node --test web/company-console/scripts/company-scoped-route-contract.test.mjs web/company-console/scripts/run-story-surface-contract.test.mjs web/company-console/scripts/workflow-definition-catalog-contract.test.mjs` → pass.

### Step 4: Preserve legacy links safely

Keep the existing `/workspace/runs/[runId]`, `/workspace/agents/[agentId]`, and `/workspace/workflows/[workflowId]` paths as compatibility shims. If a legacy URL carries a company slug/ID query hint, validate that hint against the loaded company list and `router.replace` to the canonical route. If no hint exists, a shim may try the currently selected company only after confirming the object belongs to that company; otherwise render an explicit “choose the company for this legacy link” state.

Do not build an unauthenticated global run/agent/workflow resolver that reveals whether an opaque ID exists in another tenant. If product requirements demand automatic redirects for old links with no scope, add a separately reviewed, authenticated route-target endpoint with the same tenant/access policy before implementing the redirect.

**Verify**: add contract tests for a valid hinted legacy redirect, a wrong-company hint rejection, and an unqualified legacy link that never silently falls back to the first company. Run the complete route/typecheck suite.

### Step 5: Run the final scope and link audit

Run all commands above, inspect generated links with `rg`, and review the diff for any API call that still combines an object ID with a context-selected company. Preserve existing server-authoritative run-story rendering and query keys, adding the route company to those keys.

**Verify**: all applicable commands pass; `git diff --check` passes; `git status --short` shows only Scope files plus the plan-index update.

## Test plan

- Canonical route helper encodes slugs/IDs and emits all three detail route forms.
- Run detail passes explicit route company ID to `fetchRunStory`; query keys include that ID.
- Agent and workflow details reject unknown/mismatched route companies rather than selecting the first company.
- Every generated run/agent/workflow link includes the company segment and preserves existing query parameters.
- Legacy shims redirect only after validating a company hint/object membership; no unqualified link silently changes tenant meaning.
- Existing server-authoritative run-story, workflow-definition, and verified-task contract tests remain green.

## Done criteria

- [ ] Canonical run, agent, and workflow detail URLs contain a company slug/ID.
- [ ] Detail fetches use route-resolved company scope, not mutable first-company context.
- [ ] All generated detail links and breadcrumbs use the canonical grammar.
- [ ] Legacy paths remain usable through validated redirects or an explicit safe chooser state.
- [ ] Cross-company/mismatched legacy hints fail closed without data fetch under the wrong company.
- [ ] Typecheck, route contracts, link scan, and diff hygiene pass.
- [ ] No files outside Scope are modified.
- [ ] `plans/README.md` status row is updated.

## STOP conditions

Stop and report back if:

- company slugs are not unique/stable enough for URLs; use UUID segments or re-plan the identity choice rather than guessing;
- an object list does not carry a trustworthy company ID and adding it changes an unrelated API contract;
- a legacy URL cannot be redirected without an unscoped cross-tenant lookup; render the explicit chooser and report the compatibility limitation;
- a detail component still changes its query scope when the header selection changes;
- a route change requires changing Rust authorization or API tenant semantics.

## Maintenance notes

All future object-detail links should be built by the route helper, never by string concatenation. Reviewers should check that the URL company slug, resolved API company ID, query key, and rendered object identity remain the same value chain. If slugs become mutable, add a redirect/alias table or switch the canonical segment to immutable company UUIDs while keeping the same explicit company boundary.
