---
id: company-os-docs-drift
purpose: Keep Company OS documentation aligned with recent source and product-surface changes.
watch:
  - A pull request, commit, or local task changes Company OS source files, migrations, scripts, or workspace UI.
schedule:
  - cron("0 15 * * 1")
routines:
  - Identify docs, AGENTS.md notes, task-trail entries, and runbooks affected by the changed source files.
  - Propose one small documentation update with source evidence and verification commands.
  - No-op when the source change is experimental, reverted, or already documented in the nearest canonical doc.
deny:
  - Do not edit product behavior, migrations, credentials, runtime policies, or generated build artifacts.
  - Do not create broad documentation rewrites when one focused patch explains the drift.
  - Do not claim tests passed unless the verification command ran and output supports it.
  - Do not post or save more than five source links in one receipt.
limits:
  max_links: 5
  max_files_changed: 3
  max_runtime_minutes: 15
---

# Company OS Docs Drift

## Decision Policy

Treat a change as documentation drift only when a source file, route, command,
tool schema, migration, workspace page, or operator workflow changed in a way a
future operator or coding agent would reasonably need to know.

Prefer the nearest canonical documentation surface:

- root agent behavior belongs in `AGENTS.md`
- durable implementation lessons belong in `tasks/lessons.md`
- Company OS operator and product contracts belong under `docs/company-os/`
- active-session evidence belongs in `tasks/todo.md`

## Output Format

Create a concise receipt:

```md
**Docs drift receipt**
Changed source: <files or modules>
Affected docs: <docs that need updates>
Patch proposed: <yes/no and why>
Verification: <commands run or not run>
```

## Idempotency

Before proposing work, check whether the same drift was already captured in the
task trail or nearest doc. If an equivalent update exists, no-op silently.
