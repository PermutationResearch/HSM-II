# Execution profiles (operator tiers)

Company OS separates **who generates tokens** (model lane) from **how work runs** (execution lane). Execution profiles are the product packaging for the execution lane.

## Default: Auto (like dynamic workflow)

**Auto** is the default in the main console header. It behaves like **dynamic workflow plans**: when the company harness is healthy and canonical `/run` is enabled, substantive worker turns use the harness **without** opening Power Mode or picking a backend manually. When the harness is down, Auto falls back to RLM (if the executor is up) or native ReAct.

| Signal | Meaning |
|--------|---------|
| Green dot on **Execution lane** | Harness registry reports `claude_harness` available |
| Amber dot | Harness unavailable — Auto will use fallback lane |
| **Auto → …** subtitle | Preview of the lane Auto would pick right now |

Override only when you need a fixed backend (Standard, Deep code, Review loop, Harness lane, Frontier).

## Operator tiers

| Tier | How you unlock | What you see |
|------|----------------|--------------|
| **A — Operator** | Default | Header **Execution lane** dropdown (Auto + Standard always; Deep code / Review / Harness when backends allow). |
| **B — Team lead** | Power Mode **on** | Same dropdown; Ralph iterations from Power Mode apply to Review loop. |
| **C — Platform** | Power Mode **on** + **Trace router** | Adds **Frontier (trace router)** in the dropdown. |

Power Mode alone does not change your LLM provider; set `HSM_AGENT_CHAT_PROVIDER` / credentials for Ollama vs OpenRouter BYO.

## Profiles → mechanics

| Profile | Resolved lane (typical) | Mechanics |
|---------|-------------------------|-----------|
| **Auto** | `canonical_harness` / `rlm_repl` / `hsm_native_worker` | Infra-aware; see `resolveAutoExecutionLane` in console code. |
| Standard | `hsm_native_worker` | `execute-worker` ReAct loop. |
| Deep code | `rlm_repl` | RLM REPL — needs `HSM_EXECUTOR_URL`. |
| Review loop | `hsm_native_worker` + Ralph | Native worker + reviewer cycles (`ralph_iterations`). |
| Harness lane | `canonical_harness` | Prefer company harness `/run`. |
| Frontier | trace router | Power + trace router; defers to router heuristics. |

Dispatch path: operator chat → `dispatchSkillToWorker` → `resolveProfileDispatchFromRequest` → canonical harness or `execute-worker`.

Receipt fields on the run (and stream `phase: execution_lane`): `execution_profile`, `execution_profile_label`, `execution_lane`, `prefer_harness_canonical`, `execution_profile_blocked` (when a required backend was missing).

## Console surfaces

| Surface | Purpose |
|---------|---------|
| Header **Execution lane** | Pick profile; cookie `hsm_execution_profile` + `localStorage` for server dispatch. |
| Chat rail **Run** panel | `ExecutionLaneChip` from run meta / stream phase. |
| `/workspace/trace` | Deep execution trace (Power Mode). |
| `/workspace/dynamic-plans` | Dynamic workflow plans (Power Mode). |

## APIs (Tier C)

| Endpoint | Purpose |
|----------|---------|
| `GET /api/company/execution/registry` | Backend availability |
| `POST /api/company/tasks/:id/execute` | Controller dispatch (`backend` field) |
| `POST /api/company/tasks/:id/execute-worker` | Direct worker (console default) |

See [execution-controller.md](./execution-controller.md).

## Configuration

- **Per company (browser):** `localStorage` key `hsm.company-console.execution-profile.v1` + cookie `hsm_execution_profile` for server dispatch.
- **Env overrides (still apply):** `HSM_EXECUTE_WORKER_BACKEND` and `HSM_EXECUTION_BACKEND`. `HSM_CLAUDE_HARNESS_URL` is standalone protocol/eval configuration; `HSM_CANONICAL_WORKER_RUN` is retired and does not change Company dispatch.
- **Power Mode:** Settings — Ralph iterations slider when Review loop feature is enabled.

## Verification

```bash
# Pure routing (no stack):
cd web/company-console && npm run test:execution-profiles

# Registry + stream execution_lane phase (stack required):
bash scripts/company-os-up.sh
bash scripts/company-os-execution-profile-smoke.sh

# Full release harness (worker turn + grades):
bash scripts/company-os-harness.sh smoke
```

## Related

- [HSM_II_COMPANY_OS_OPERATOR_GUIDE.md](./HSM_II_COMPANY_OS_OPERATOR_GUIDE.md) — bring-up and DRI control plane
- [COMPANY_OS_AGENT_CHAT_LAUNCH.md](./COMPANY_OS_AGENT_CHAT_LAUNCH.md) — ports and providers
- [execution-controller.md](./execution-controller.md) — registry and controller
