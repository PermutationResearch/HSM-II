# HTTP API line budget (Aithy-style)

Company OS routes should not live in a single 8k-line `http_api.rs`. Target: **`http_api.rs` ≤ 500 lines** as a **router-only orchestrator** (merges + auth middleware + worker bootstrap re-exports).

## Current extractions

| Module | Responsibility |
|--------|----------------|
| `http_helpers.rs` | Shared HTTP errors, `verify_company` |
| `http_worker.rs` | execute-worker, run-telemetry (~1.8k lines) |
| `http_tasks.rs` | Tasks, queue, checkout, harness-overlay |
| `http_goals.rs` | Goals CRUD |
| `http_governance.rs` | Policy rules, governance events |
| `runtime_console.rs` | Operator runtime console aggregate |
| `runtime_mesh.rs` | Mesh pairing + task dispatch |
| `intelligence_operator.rs` | Attentions + dreams |

## Extraction queue (priority)

1. **`http_worker.rs`** — `execute-worker`, `run-telemetry`, Ralph loop (~1.8k lines)
2. **`http_companies.rs`** — companies, skills, DRI, paperclip, company chat
3. **`http_ops.rs`** — admission, automation, ops, intelligence, spend
4. **`http_onboarding.rs`**, **`http_agent_chat.rs`**, move **`automation_tick`** to `automation_worker.rs`

## CI gate

```bash
bash scripts/check-http-api-line-budget.sh
```

Default cap: **500** lines. Exceeding the configured cap is always a failure; CI runs the gate and its self-test. `HSM_HTTP_API_LINE_BUDGET` is available only for testing a stricter cap, not for a warn-only staging mode.

## Shared symbols

When splitting, move cross-cutting helpers to **`http_shared.rs`**:

- `register_idempotency`, `emit_task_event`, `enforce_runtime_budget_stop`
- Avoid `http_tasks` → `http_api` cycles; `mod.rs` re-exports the public surface.
