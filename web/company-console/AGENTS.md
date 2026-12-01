# Company OS UX

Read the repository-wide instructions in `../../AGENTS.md` as well as this file before working.

When changing user-facing flows, apply [the product UX principles](../../docs/company-os/UX_PRINCIPLES.md): meaningful goals, visible personal contribution, and clear results with supported control.

## Test state and cleanup

- Restore environment variables, globals, fetch replacements, and module-level fixtures after every test, including failure paths. Avoid top-level mutations that another file can inherit.
- Own and await all spawned work. Abort and join tasks; clear timers; remove listeners; close and await servers and child processes; remove test-owned temporary files and directories in teardown.
- Shared isolation is permitted only after old/new test-name, count, result, and failure parity is measured, randomized runs pass, and intentional failures remain red. Reset state after every file before sharing an application instance.
- Keep the MCP suite in process isolation: the measured shared mode was slower. Do not change isolation to meet a budget without new equivalence and randomized failure evidence.

<!-- BEGIN:nextjs-agent-rules -->

## This is NOT the Next.js you know

This version has breaking changes — APIs, conventions, and file structure may all differ from your training data. Read the relevant guide in `node_modules/next/dist/docs/` (resolved from this file's directory; in monorepos the `next` package may not be visible from the repo root) before writing any code. Heed deprecation notices.

This block is written and re-added by `next dev` — verify at `node_modules/next/dist/server/lib/generate-agent-files.js`. Removing it from a diff only re-creates the uncommitted change; committing it with your work keeps the tree clean.

<!-- END:nextjs-agent-rules -->
