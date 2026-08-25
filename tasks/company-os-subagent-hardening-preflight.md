# Company OS governed subagent hardening preflight

Goal: Complete, deploy, and prove the Gestion Velora governed subagent path with asymmetric grants, narrowed child authority, immutable lifecycle evidence, and focused attributable changes.

Risk 1: Concurrent shared-tree edits overlap this work -> if this happens: isolate the exact diff, avoid reverting or staging others' changes, and stop before any ambiguous commit.

Risk 2: Ed25519 or policy-schema changes break admission/runtime compatibility -> if this happens: fix the smallest failing slice and rerun focused tests before broader checks.

Risk 3: Runtime commissioning or restart affects unrelated live sessions -> if this happens: use governed policy transitions, inspect active processes first, and do not terminate unrelated processes.

Abort if: a required mutation cannot be attributed to this task or would overwrite another session's work.

Rollback: Keep code and policy changes in focused diffs/commits; revert only attributable commits or activate the prior commissioned policy version.

Confirmation gate: The user explicitly approved implementation, deployment, governed OpenRouter use, receipt creation, and the READY smoke in this thread; any newly destructive action still requires a fresh gate.

## 2026-08-24 completion continuation

Goal: Commit and deploy the server-mediated subagent path, enable it only for an approved Gestion Velora parent, prove a narrower non-delegable child through terminal settlement, and verify fresh Codex/Claude exposure.

Risk 1: Shared-tree overlap captures unrelated runtime or resilience work -> if this happens: derive the dependency slice from public routes/tests, verify it in an isolated index/tree, and commit only explicit paths.

Risk 2: Child authority widens tenant, model, tools, depth, or budget -> if this happens: retain RED/GREEN negative tests and refuse live dispatch unless parent/child signed receipts prove subset relations and `delegable=false`.

Risk 3: Deployment or live proof disturbs unrelated sessions -> if this happens: inspect active runs/processes first, use canonical migration/startup, and terminate only exact run-bound processes after settlement.

Abort if: attribution is ambiguous, the migration cannot be deployed canonically, narrowing is not independently readable, or approval cannot bind the exact tenant/parent/spawn.

Plan: attribute and verify the server/migration slice; close any missing test-first gap; commit it without the staged resilience migrations; rebuild/deploy Company OS; commission one subagent-enabled parent; dispatch and settle one bounded child; prove fresh Codex and Claude MCP exposure; verify receipts, terminal states, and zero retained sessions.
