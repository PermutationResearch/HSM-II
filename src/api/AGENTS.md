# AGENTS.md - API Rules

Apply the root `AGENTS.md` and `src/AGENTS.md` first, then these rules for `src/api/`.

## Scope

- Treat API handlers as product contracts, not just transport glue.
- Keep request and response shapes typed and stable. Add compatibility fields instead of silently changing existing payloads.
- Company-scoped routes must preserve tenant/company boundaries, authorization assumptions, audit trails, and receipt evidence.

## Verification

- For route or payload changes, run the narrowest relevant API smoke or contract test when one exists.
- If a route is consumed by `web/company-console/`, inspect or update the matching frontend fetch/client code in the same change.
- Report unreachable dependencies plainly: Postgres, Company OS API, OpenRouter, local model, or browser harness.

## Durable Memory

- Capture reusable endpoint gotchas here only when they are specific to `src/api/`.
- Broader Company OS behavior belongs in the root `AGENTS.md`, `tasks/lessons.md`, or a skill.
