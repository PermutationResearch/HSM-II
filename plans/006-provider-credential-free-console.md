# Plan 006: Enforce Provider-Credential-Free Company Console Runtime

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report — do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat bb136aaa..HEAD -- web/company-console/next.config.mjs web/company-console/scripts/run-next-with-path.sh docker-compose.company-os.yml web/company-console/app/lib/agent-chat-provider.mjs web/company-console/app/lib/agent-chat-stream-llm.ts web/company-console/app/lib/agent-chat-temporal.ts web/company-console/app/lib/agent-chat-stream-server.ts web/company-console/app/lib/agent-chat-continual-stack.ts web/company-console/scripts/agent-chat-runtime-boundary.test.mjs docs/company-os/ONE_RUNTIME_API.md`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on a mismatch, stop and report.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/005-workspace-ci-coverage.md
- **Category**: security
- **Planned at**: commit `bb136aaa`, 2026-08-11

## Why this matters

The documented one-runtime boundary says Company Console model turns cross an authenticated Rust `RuntimeSession`, and explicitly requires the Next layer to be provider-credential-free. The current startup path still reads provider dotenv files into the Next process, and the Compose console service receives provider credentials even though the API service already owns the provider lane. That increases secret exposure, permits accidental direct-provider regressions, and makes the runtime architecture depend on a boundary the docs say must not exist.

## Current state

- `web/company-console/next.config.mjs:8-47` reads repository-root `.env`/`.env.local` files and copies provider settings, including the OpenRouter credential type, into `process.env` before Next starts.
- `web/company-console/scripts/run-next-with-path.sh:15-50` repeats that behavior for local startup, exporting provider credentials from root and app dotenv files.
- `docker-compose.company-os.yml:98-116` gives the `console` service the Company API token plus provider credential/base-url environment variables at `:110-112`; the API service owns the provider environment at `:78-79`.
- `docs/company-os/ONE_RUNTIME_API.md:23-31` says Company Console AgentChat is migrated through the authenticated Rust runtime and says to “Keep the Next layer provider-credential-free.”
- `web/company-console/app/lib/agent-chat-server.ts:162-174` constructs the canonical `company_os` backend URL under `/api/company/companies/:company_id/runtime/v1` and uses a non-secret placeholder because `companyOsServerFetch` supplies the Company OS bearer.
- `web/company-console/scripts/agent-chat-runtime-boundary.test.mjs:11-49,114-132` already proves the main AgentChat/council paths use the Company OS runtime and do not reach the legacy continual runtime, but it does not cover Next startup/config or the Compose console environment.
- `web/company-console/app/lib/agent-chat-provider.mjs:23-81` still contains a generic environment resolver for direct OpenRouter/SGLang/Ollama backends, and `web/company-console/app/lib/agent-chat-continual-stack.ts:243-269` reads a provider credential for the optional Ax path. These must be classified as canonical, legacy, test-only, or unreachable before deletion.

No credential value belongs in this plan or its implementation. If any provider credential has been used by a deployed or shared Next host, rotate it through the provider’s normal key-management path after removing the exposure.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Runtime boundary contracts | `node --test web/company-console/scripts/agent-chat-runtime-boundary.test.mjs web/company-console/scripts/agent-chat-provider.test.mjs` | all tests pass; canonical routes still use `company_os` |
| Console typecheck | `npx tsc -p web/company-console/tsconfig.json --noEmit` | exit 0 |
| Infrastructure contract | `bash scripts/company-os-infra-contracts.sh` | `Company OS infrastructure contracts: PASS` |
| Source scan | `rg -n 'OPENROUTER_API_KEY|HSM_OPENROUTER_API_KEY|OPENROUTER_API_BASE' web/company-console/next.config.mjs web/company-console/scripts/run-next-with-path.sh` | no matches |
| Console Compose inspection | `docker compose -f docker-compose.company-os.yml config` with non-secret placeholder inputs | console service has no provider credential variables; API service retains its provider configuration |
| Shared-tree preflight | `node scripts/shared-tree-doctor.mjs` | zero fatal findings; warnings are reported |

## Scope

**In scope**:

- `web/company-console/next.config.mjs`
- `web/company-console/scripts/run-next-with-path.sh`
- `docker-compose.company-os.yml`
- Direct-provider resolver/request modules and their focused tests, only where the inventory in Step 1 proves they are reachable from a Company Console runtime path
- `web/company-console/scripts/agent-chat-runtime-boundary.test.mjs` and a narrowly scoped new credential-boundary contract test if needed
- `docs/company-os/ONE_RUNTIME_API.md` and the directly affected local-runtime credential instructions

**Out of scope**:

- Rust provider implementation, provider rotation execution, or changing the Company OS runtime API contract.
- Removing provider names from operator-facing model/catalog/credential UI; those are configuration labels, not secret reads.
- Exposing provider credentials to the browser, `NEXT_PUBLIC_*`, request payloads, logs, or evidence artifacts.
- Re-enabling the legacy continual/standalone harness as a second Company execution path.

## Steps

### Step 1: Inventory and classify every Next-side provider read

Trace imports from the canonical reply/stream/council routes and confirm that all reachable model calls use `readCompanyRuntimeChatBackend(companyId)` plus `companyOsServerFetch`. Separately classify the environment resolver and Ax/continual modules as canonical, legacy-isolated, test-only, or dead. Do not delete a module merely because it looks old; prove its importers with `rg` and the existing boundary contract.

If a reachable path still calls a provider directly, route that path through the authenticated Rust runtime endpoint before removing its key read. The Rust endpoint must remain the only owner of provider credentials and lifecycle events.

**Verify**: `rg -n 'readAgentChatBackend|resolveAgentChatBackendFromEnv|agent-chat-continual-stack|OPENROUTER_API_KEY|HSM_OPENROUTER_API_KEY' web/company-console/app web/company-console/scripts` → every remaining match is an explicitly classified test, label, or isolated non-Company path; no canonical Company turn reads a provider credential.

### Step 2: Remove credential loading from Next startup and Compose console

Delete the root-dotenv provider merge from `next.config.mjs`; remove only imports/helpers that become unused. Remove provider credential/base-url loading from `run-next-with-path.sh`, while retaining safe local routing settings such as the Company API URL and PATH setup. In `docker-compose.company-os.yml`, remove provider credential/base-url entries from the `console` service and leave provider configuration on the API/runtime service.

Do not place provider values in `next.config.mjs`’s `env` block or any `NEXT_PUBLIC_*` variable. Keep the Company API bearer handling in `company-os-server-auth.ts` unchanged; it is a separate server-to-server boundary.

**Verify**: the source scan and Compose inspection commands above → no provider credential reads in the Next startup files and no provider credential environment entries under `services.console.environment`.

### Step 3: Delete or quarantine direct-provider runtime code and update the contract

If Step 1 proves `resolveAgentChatBackendFromEnv` and its direct-provider callers are unused by canonical Company paths, remove the resolver and update `agent-chat-provider.test.mjs` to cover only the runtime backend/request-shaping contract. If an optional module remains for standalone evaluation, move it behind an explicitly named, non-Company adapter and ensure the Company Console import graph cannot reach it. Do not pass a provider key through a Company request body.

Update the conversational fallback/error copy so it describes an unavailable Company OS runtime rather than instructing the Next process to configure a provider. Extend `agent-chat-runtime-boundary.test.mjs` or add a focused contract test that scans startup/config/Compose ownership and rejects future direct-provider regressions.

**Verify**: `node --test web/company-console/scripts/agent-chat-runtime-boundary.test.mjs web/company-console/scripts/agent-chat-provider.test.mjs` and `npx tsc -p web/company-console/tsconfig.json --noEmit` → all pass.

### Step 4: Align operator documentation and check credential hygiene

Update the directly affected launch/runtime docs to say provider credentials belong to the API/runtime service or its governed company-credential path, while Next only receives the authenticated Company OS API boundary. Preserve the existing OpenRouter/Ollama setup information where it is useful, but do not imply that the Next process or browser must own the key.

If the removed Next path has ever run with a real provider credential on a deployed/shared host, record rotation as an operational follow-up without writing the value anywhere.

**Verify**: `bash scripts/company-os-infra-contracts.sh`, `git diff --check`, and the complete focused contract/typecheck commands → pass; `git status --short` shows only Scope files plus the plan-index update.

## Test plan

- Keep the existing runtime-boundary tests proving reply, stream, temporal, council, and native paths enter the Rust runtime.
- Add a static test for the three credential ownership boundaries: Next config/startup has no provider key names; Compose console has no provider credential environment; API/runtime configuration remains the documented owner.
- Keep request-shaping tests for a `company_os` backend so removing the environment resolver does not change the authenticated runtime URL or accidentally emit a browser/provider credential.
- Run the console typecheck and infrastructure contract after the source scan.

## Done criteria

- [ ] Next config and local Next startup no longer read or export provider credentials.
- [ ] The Compose console service no longer receives provider credentials; the API/runtime service remains the owner.
- [ ] Every reachable Company Console model turn uses the authenticated Company OS runtime path.
- [ ] Direct-provider code is removed or explicitly isolated from Company execution, with no credential passed through Company requests.
- [ ] Contract tests catch regressions in startup/config/runtime ownership.
- [ ] Provider values are not reproduced in code, plans, logs, or test fixtures.
- [ ] Typecheck, focused contracts, infrastructure checks, and diff hygiene pass, with any environment blocker reported.
- [ ] No files outside Scope are modified.
- [ ] `plans/README.md` status row is updated.

## STOP conditions

Stop and report back if:

- a supposedly canonical Company route still needs a direct provider call and no authenticated Rust endpoint exists for that turn;
- removing the Next key read would require exposing the credential to the browser or request body;
- an optional standalone/evaluation path cannot be isolated without changing Company settlement semantics;
- a real credential value appears in command output, a fixture, or a diff; redact the report and rotate it;
- the runtime-boundary contract fails because another session has changed the same path. Reconcile the live code before proceeding.

## Maintenance notes

Reviewers should treat any future `process.env.*API_KEY` read under the Company Console app as a boundary change requiring a contract update and security review. Provider selection/status may be displayed as redacted metadata; secret material and provider lifecycle ownership stay in Rust Company OS. Keep the direct-provider resolver, if retained for eval-only tooling, physically and contractually isolated from routes that can settle Company work.
