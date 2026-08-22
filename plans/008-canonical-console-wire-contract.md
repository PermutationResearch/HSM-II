# Plan 008: Establish One Canonical Company Console Wire-Type Boundary

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report — do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat bb136aaa..HEAD -- web/company-console/app/lib/hsm-api-types.ts web/company-console/app/api-adapter/types.ts web/company-console/app/api-adapter/companies.ts web/company-console/app/api-adapter/agents.ts web/company-console/app/api-adapter/health.ts web/company-console/app/lib/paperclip-hsm-bridge.ts web/company-console/app/lib/hsm-api-adapter.ts web/company-console/app/lib/hsm-queries.ts web/company-console/scripts`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on a mismatch, stop and report.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/005-workspace-ci-coverage.md
- **Category**: tech-debt
- **Planned at**: commit `bb136aaa`, 2026-08-11

## Why this matters

The console has a good architectural seam in principle: Rust Company OS JSON is snake_case, and a deliberate Paperclip compatibility adapter maps it into camelCase view models. In practice, raw wire shapes are duplicated in `api-adapter/companies.ts`, `agents.ts`, and `health.ts`, while `hsm-api-types.ts` already claims to be the raw source of truth. Divergent copies will silently accept different nullability or field names as endpoints evolve, forcing unrelated UI and compatibility code to change together.

## Current state

- `web/company-console/app/lib/hsm-api-types.ts:1-3` declares “Raw JSON shapes from `hsm_console` Company OS” and already owns `HsmCompanyHealth`, `HsmCompanyRow`, `HsmTaskRow`, and `HsmCompanyAgentRow`.
- `web/company-console/app/api-adapter/types.ts:1-142` defines camelCase `Company`, `Agent`, `Issue`, `TaskRun`, and other Paperclip-shaped view models. These are a compatibility/domain presentation layer, not duplicates to delete.
- `web/company-console/app/api-adapter/companies.ts:4-17` redeclares `HsmCompanyRow` and manually maps `display_name`/`created_at` into a `Company`.
- `web/company-console/app/api-adapter/agents.ts:4-10` redeclares the raw agent row even though `HsmCompanyAgentRow` exists in `hsm-api-types.ts:212-226`.
- `web/company-console/app/api-adapter/health.ts:5-7` redeclares raw health and stats response shapes; `HsmCompanyHealth` already exists and `hsm-queries.ts:68-124` independently parses the richer health response.
- `web/company-console/app/lib/paperclip-hsm-bridge.ts:1-133` intentionally maps canonical HSM rows into Paperclip-shaped models. `hsm-api-adapter.ts:1-5,68-78` documents that edge and re-exports its mappers.
- Existing operational UI imports raw types from `@/app/lib/hsm-api-types` (for example `WorkspaceRightRail.tsx`, `workspace/agents/page.tsx`, and `hsm-queries.ts`), so the repository already has a converged winner to preserve.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Console typecheck | `npx tsc -p web/company-console/tsconfig.json --noEmit` | exit 0 |
| Adapter contracts | `node --test web/company-console/scripts/governance-admin-contract.test.mjs web/company-console/scripts/product-surface-contract.test.mjs` | all tests pass |
| New ownership contract | `node --test web/company-console/scripts/api-wire-contract-ownership.test.mjs` | no unmanaged raw interface remains in `api-adapter/` |
| Type inventory | `rg -n '^interface Hsm|^type Hsm|^export (interface|type) Hsm' web/company-console/app/api-adapter web/company-console/app/lib` | HSM wire declarations are owned by `hsm-api-types.ts` or an explicitly documented endpoint-specific raw type there |
| Diff hygiene | `git diff --check` | no whitespace errors |

## Scope

**In scope**:

- `web/company-console/app/lib/hsm-api-types.ts`
- `web/company-console/app/api-adapter/companies.ts`
- `web/company-console/app/api-adapter/agents.ts`
- `web/company-console/app/api-adapter/health.ts`
- `web/company-console/app/lib/paperclip-hsm-bridge.ts` and `hsm-api-adapter.ts` only where import/mapper ownership needs clarification
- A focused `web/company-console/scripts/api-wire-contract-ownership.test.mjs`
- Directly affected type imports in console adapter/query tests

**Out of scope**:

- Deleting or renaming the camelCase Paperclip compatibility models in `api-adapter/types.ts`.
- Replacing explicit snake_case-to-camelCase mapping with unsafe casts or `Record<string, unknown>` plumbing.
- Regenerating all 1,000+ lines of existing HSM types or changing Rust response schemas.
- Unrelated API adapters, route behavior, or UI redesign.

## Steps

### Step 1: Inventory raw response envelopes and make the canonical file complete

List every raw interface/type currently declared in `api-adapter/companies.ts`, `agents.ts`, and `health.ts`, and compare field names/nullability with the live Company OS response consumers. Add missing raw envelope types to `hsm-api-types.ts` with names that identify their endpoint, such as health/stats/company-list/agent-list response types. Keep endpoint-specific response shapes explicit instead of making every response `unknown`.

For create-company bootstrap data, preserve the sensitive field handling already present: the type may describe the response, but no credential value belongs in fixtures, logs, or plan text. If two endpoints return the same entity with intentionally different optional fields, define one canonical row type plus endpoint envelope types rather than a second row interface.

**Verify**: `npx tsc -p web/company-console/tsconfig.json --noEmit` → exit 0; the inventory command shows no new unmanaged raw declarations.

### Step 2: Replace local raw interfaces with canonical imports

Update `api-adapter/companies.ts`, `agents.ts`, and `health.ts` to import raw row/envelope types from `../lib/hsm-api-types`. Preserve the public functions and their camelCase return types. Keep the adapter’s explicit request-body mapping (`reports_to`, `adapter_type`, and similar wire names) because that is the boundary’s purpose.

Where an existing mapper is semantically identical to a bridge mapper, reuse the bridge only after comparing null/default behavior. It is acceptable to keep a small adapter-local mapper when its return contract differs; it must consume the canonical raw type and have a test for the difference.

**Verify**: `npx tsc -p web/company-console/tsconfig.json --noEmit` and the adapter contracts → all pass; `rg` finds no duplicate `HsmCompanyRow`, `HsmAgentRow`, or raw health declarations under `api-adapter/`.

### Step 3: Make the intentional Paperclip boundary machine-checkable

Add `api-wire-contract-ownership.test.mjs` following the existing source-contract test style. Assert that:

- operational query/UI modules import raw Company OS types from `hsm-api-types.ts`;
- `api-adapter` modules import canonical raw types rather than declaring copies;
- `paperclip-hsm-bridge.ts` remains the explicit location for HSM-to-Paperclip field mapping; and
- `api-adapter/types.ts` remains camelCase and is not treated as a second raw wire schema.

Do not assert brittle line numbers. If a future endpoint needs a unique raw shape, the test should allow it only when the type is added to the canonical file.

**Verify**: `node --test web/company-console/scripts/api-wire-contract-ownership.test.mjs` → all assertions pass.

### Step 4: Run the full scoped console gate and inspect mapping behavior

Run the typecheck and focused contracts. Review the diff for accidental changes to defaults (`status: "active"`, `description: null`, numeric fallback values), request field names, bootstrap parsing, or Paperclip compatibility behavior. Check that no secret-bearing response field was added to a view model or test output.

**Verify**: all commands in “Commands you will need” pass; `git diff --check` passes; `git status --short` shows only Scope files plus the plan-index update.

## Test plan

- Compile every adapter after replacing duplicate raw declarations.
- Assert list/create company response typing and mapping remains unchanged.
- Assert list/create/update agent request/response mapping remains unchanged.
- Assert health/stats raw envelopes remain distinct and the richer `hsm-queries` parser still owns optional health fields.
- Assert the Paperclip bridge retains deliberate camelCase conversion and does not become the raw contract owner.
- Add a static ownership test so a future duplicate raw interface fails close to the change.

## Done criteria

- [ ] `hsm-api-types.ts` is the single owner of Company OS raw JSON row/envelope types in this surface.
- [ ] `api-adapter/companies.ts`, `agents.ts`, and `health.ts` contain no unmanaged duplicate raw HSM interfaces.
- [ ] Paperclip/camelCase models and the bridge remain an intentional compatibility boundary.
- [ ] Existing field defaults and request wire names are preserved by tests.
- [ ] Console typecheck, focused contracts, ownership test, and diff hygiene pass.
- [ ] No files outside Scope are modified.
- [ ] `plans/README.md` status row is updated.

## STOP conditions

Stop and report back if:

- two endpoints genuinely use incompatible row schemas and collapsing them would hide a runtime distinction;
- the only way to remove a duplicate is an `as` cast that bypasses response validation;
- a Paperclip consumer depends on a field default that the canonical raw type cannot represent honestly;
- the live Company OS response has drifted from the cited shapes; add evidence to the report and re-plan rather than guessing;
- typecheck failures originate in unrelated shared edits. Preserve them and report the blocker.

## Maintenance notes

When Rust adds or renames a Company OS response field, update `hsm-api-types.ts` and its contract test first, then update the intentional Paperclip mapper if the view model needs it. Reviewers should reject new `interface Hsm...` declarations inside adapter modules unless the type is immediately moved to the canonical raw-type file.
