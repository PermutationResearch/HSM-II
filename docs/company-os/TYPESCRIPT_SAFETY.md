# Company OS TypeScript safety

TypeScript checks are part of the Company OS change gate. `strict: true` is the
minimum compiler setting; explicit `any` and compiler suppression comments must
not weaken it at individual call sites.

## Enforced checks

The Company OS workflow runs `scripts/company-os-typescript-safety.mjs`. It uses
the pinned TypeScript parser to inspect authored TypeScript under `services/`,
the Company Console, the desktop console, and the TypeScript SDK. It rejects
explicit `any`, `@ts-ignore`, `@ts-nocheck`, and `@ts-expect-error` without a
written reason. It also requires every scoped `tsconfig` to set `strict: true`.

The workflow typechecks each service package with a lockfile-backed install:

- `services/agent-chat-harness`
- `services/claude-harness`
- `services/company-os-attune`
- `services/company-os-desktop-mcp-server`
- `services/company-os-mcp-server`
- `services/executor`
- `services/vendor-cli-shim`

The existing Console `tsc --noEmit` and desktop TypeScript compile remain in
the same workflow. Changes under `services/` trigger the Company OS workflow.
After TypeScript edits, `scripts/agent-red-squigglies.sh` runs the same safety
check locally when Console dependencies are installed.

## Runtime boundaries

Static types do not validate JSON, MCP arguments, model output, or provider
events. Keep those values `unknown` until they pass a parser or a runtime
validator. The MCP tool registry parses each handler input against its Zod
schema; JSON-shaped fields use a recursive JSON schema before entering the
typed client methods.

An assertion at a vendor boundary needs a narrow scope, an adjacent safety
rationale, and a concrete runtime invariant. The Ax adapter has one such
boundary because its declarations model provider model IDs as closed enums
while Company OS binds the exact model as a string. New `as any` casts are not
an acceptable way to work around that mismatch.

The broader Company Console `npm run lint` currently reports existing
anti-pattern findings and is not a clean repository-wide gate. The dedicated
TypeScript safety check is the CI gate for explicit `any` and compiler
suppression escapes; it does not claim to ban every possible type assertion.
