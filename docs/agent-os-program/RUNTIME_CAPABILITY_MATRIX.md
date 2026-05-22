# Runtime capability matrix — HSM-II (as of bootstrap)

Legend: **Y** yes · **P** partial · **N** not in-tree / not default · **?** environment-dependent

| Capability | Status | Notes |
|------------|--------|--------|
| Repo read | **Y** | Full tree. |
| Repo write | **Y** | Agent/dev with filesystem access. |
| Shell | **Y** | Harness, tools, local dev. |
| Filesystem search | **Y** | ripgrep, tooling. |
| File edit | **Y** | Agents + IDE. |
| Git | **Y** | Tools, worktrees in harness docs. |
| Network | **P** | Allowed with policy; fetch tools gated. |
| Package install | **Y** | `cargo`, `npm` (developer machine). |
| Local database | **Y** | Postgres Company OS; SQLite in outer-loop tooling. |
| Browser control | **P** | Hermes bridge / tools — not universal product default. |
| Screenshot / vision | **P** | Tool-dependent. |
| Desktop input | **N**/ **P** | company-console-desktop; not general RPA. |
| Tool-calling | **Y** | Rich `src/tools/` registry. |
| Sub-agent / spawn | **P** | Task spawn, personas; bounded depth policy TBD in code. |
| Long-running background | **P** | Runs, polling; durable waits partially productized. |
| Cron / schedule | **P** | External + recurring concepts in docs; not fully unified. |
| Webhooks / events | **P** | Runtime events stream in console paths. |
| Persistent storage | **Y** | Postgres + `runs/` artifacts. |
| Company OS Continual Harness trace-to-delta | **P** | Live agent-chat observations now normalize to `company_os_turns.jsonl` and review-only `company_os_harness_delta_<n>.json`; see `docs/company-os/continual-harness-implementation-plan.md`. |
| LLM Refiner for Company OS harness deltas | **P** | `scripts/meta-harness/company_os_llm_refiner.py` (mock default for CI; OpenRouter when keyed); `*.filled.json` + `harness_delta_filled` validation. |
| Approval-gated harness delta applier | **P** | `scripts/meta-harness/company_os_delta_apply.py` → `config/company_os_harness/policies/`; agent-chat reads `HSM_COMPANY_OS_HARNESS_POLICY_PATH`. |
| Harness promotion ledger + governance event | **P** | `company_os_promote_delta.py` writes `candidate/promotions/promotion_*.json`; optional `--post-governance` → `POST .../governance/events`. |
| Task-local harness overlay (online, reversible) | **P** | `POST /api/company/tasks/{task_id}/harness-overlay`; surfaced in `llm-context`; CLI `company_os_task_overlay.py`. |
| PRM / teacher relabel / SFT co-learning (offline lane) | **P** | `company_os_training_export.py`, `company_os_prm_score.py`, `company_os_training_dry_run.py`, `schemas/company_os_rollout_shard.v1.json` — no production weight apply. |
| UI / dashboard | **Y** | company-console. |
| Secret management | **P** | Env, credentials panels; encrypt-at-rest policy product-dependent. |
| Approvals / interrupt | **P** | Approvals UI + run pause patterns. |
| Multi-machine | **P** | Architecture allows; not assumed in M1. |

**Gaps to close first (highest leverage):** explicit **verifier** step in product loop for generic tasks; **promoted eval config → live runtime** mapping (documented as risk in `EVAL_AND_META_HARNESS.md`); **momentum metrics** automation; optional **SFT trainer** wiring beyond the offline M5 export/PRM/dry-run lane.
