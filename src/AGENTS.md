# AGENTS.md - Rust Core Rules

Apply the root `AGENTS.md` first, then these rules for `src/`.

## Scope

- `src/company_os/` owns Company OS runtime modules, HTTP routing, policy, memory, task ledger, scenarios, reputation, adapters, and data surfaces.
- `src/tools/` owns tool definitions, registry behavior, permission gates, sandbox routing, and proof/receipt-producing execution; keep runtime wiring with its owner and avoid harness-only paths the live stack cannot reach.

## Required Discipline

- Use `bash scripts/cargo-reliable.sh check --lib` and `bash scripts/cargo-reliable.sh test --lib`; the helper supplies the larger stack required by fresh-dispatch tests.
- If a fresh-dispatch test aborts with stack overflow outside this helper, fix the test environment rather than chasing the test named by the aborted process.
- When changing tool execution, policy, sandbox, ledger, memory, or reputation paths, verify the live wiring path, not only isolated helpers.
- Preserve SEB, ledger, permissions, reputation, and approvals; never bypass `ToolRegistry` decisions with direct execution unless the user explicitly changes that contract.

## Refusal Receipts

- Every admission, dispatch, delegation, or tool refusal emits `task_events.dispatch_refused` when task-anchored, otherwise the matching reason-coded `governance_events` refusal type.
- A receipt is evidence, not control flow: write it at the HTTP/execution choke boundary after rollback-prone transactions, reuse existing reason codes, and never let receipt failure replace the refusal.
- Every refusal test must assert both that the request was refused and that its receipt exists. See `dispatch_refusal_is_ledgered_as_task_event` in `src/company_os/http_worker/tests.rs`.
