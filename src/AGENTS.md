# AGENTS.md - Rust Core Rules

Apply the root `AGENTS.md` first, then these rules for `src/`.

## Scope

- `src/company_os/` owns Company OS runtime modules, HTTP routing, policy, memory, task ledger, scenarios, reputation, adapters, and data surfaces.
- `src/tools/` owns tool definitions, registry behavior, permission gates, sandbox routing, and proof/receipt-producing tool execution.
- Keep runtime wiring close to the module that owns the behavior. Avoid adding harness-only code paths that are not reachable from the live Company OS stack.

## Required Discipline

- Use `bash scripts/cargo-reliable.sh check --lib` for Rust checks when possible.
- When changing tool execution, policy, sandbox, ledger, memory, or reputation paths, verify the live wiring path, not only isolated helpers.
- Security-sensitive changes must preserve SEB, ledger, permissions, reputation, and approval behavior unless the user explicitly asks to change that contract.
- Do not bypass `ToolRegistry` approval/sandbox decisions with direct tool execution.

## Durable Memory

- Reusable Rust runtime lessons belong in this file, `tasks/lessons.md`, or a focused skill update.
- If a repeated mistake involves context drift or missing policy, update the root memory/heartbeat guidance too.
