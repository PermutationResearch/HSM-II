# AGENTS.md - Web And Workspace Rules

Apply the root `AGENTS.md` first, then these rules for `web/`.

## Scope

- `web/company-console/` is the Company OS console and workspace UI.
- `web_interface/` is intentionally outside this folder and is the static marketing site called THE WEBSITE.
- Keep workspace defaults simple: chat, task ledger, approvals, and proof receipts first; advanced settings should not block a new user.

## UI Discipline

- Follow existing workspace layout, sidebar, API client, and component patterns before inventing new ones.
- Prefer visible receipts over hidden architecture: memory used, context used, tools called, policy/reputation decisions, evidence, Beads/tasks, and learning saved.
- Avoid overpacked dashboards. Make primary actions obvious, then tuck advanced options behind clear labels.
- Do not introduce CDN scripts, random client graph runtimes, or visual libraries without a deliberate product reason and verification.

## Verification

- Use `npx tsc -p web/company-console/tsconfig.json --noEmit` or the repo's console test scripts for TypeScript/UI changes.
- For visual or interaction work, verify in the browser when the dev server is available and report the exact route checked.
- Treat hydration warnings as real bugs unless the evidence points to an external browser extension.
