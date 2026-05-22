# Harbor + Terminal Bench 2.0 workshop (HSM-II)

Hands-on guide aligned with the Harbor tutorial flow: one TB2 task dissected, run with Claude Code, read ATIF, tune prompts, then add your own eval.

**Prerequisites:** Docker Desktop running, `uv tool install harbor` (or `pip install harbor`), and for Claude Code runs `ANTHROPIC_API_KEY` (or the model provider Harbor expects).

**Skills (optional):** `npx skills add harbor-framework/harbor --skill create-task`

## 1 — Framework + one TB2 task folder (`cancel-async-tasks`)

We use **[Harbor](https://github.com/harbor-framework/harbor)** as the harness and **[Terminal Bench 2.0](https://github.com/harbor-framework/terminal-bench-2)** as the task pack (~89 terminal tasks in real containers).

Clone tasks locally:

```bash
git clone --depth 1 https://github.com/harbor-framework/terminal-bench-2.git /tmp/terminal-bench-2
```

### Every file in `cancel-async-tasks/`

| Path | Role |
|------|------|
| **`.gitignore`** | Keeps secrets, caches, and Harbor `dist.tar.gz` out of git. |
| **`README.md`** | Human summary: what the task tests, environment, verification story. |
| **`instruction.md`** | **What the agent sees** — the only task spec shown to the model (natural language). |
| **`task.toml`** | Machine config: timeouts, Docker image, difficulty, author metadata, resource limits. |
| **`environment/Dockerfile`** | **The world** — base image (`python:3.13-slim-bookworm`), `WORKDIR /app`. Agent runs inside this container. |
| **`solution/solve.sh`** | **Oracle reference** — writes a known-good `run.py` (used by `-a oracle`, not shown to the agent). |
| **`tests/test.sh`** | **Verifier entrypoint** — installs `uv`/`pytest`, runs tests, writes **`/logs/verifier/reward.txt`** (`1` = pass, `0` = fail). |
| **`tests/test_outputs.py`** | **Grading logic** — pytest asserts on behavior (concurrency, SIGINT cleanup, etc.). |
| **`tests/test.py`** | Helper script copied into `/app` during verify; drives `run_tasks()` under subprocess + signals. |

Canary strings in Dockerfile/solution/tests mark benchmark data (must not leak into training corpora).

### What the agent sees

Harbor mounts the container and gives the agent **`instruction.md`** (plus terminal access under `/app`). For this task:

- Implement `async def run_tasks(tasks, max_concurrent)` in **`/app/run.py`**
- Callable list + concurrency cap
- On **keyboard interrupt**, cleanup in each task’s `finally` must still run (hard asyncio edge case)

The agent does **not** see `solution/`, `tests/`, or `task.toml` during the run.

### What the agent must output

There is no special JSON schema — the deliverable is **filesystem state**:

- File **`/app/run.py`** importable as `from run import run_tasks`
- Behavior that satisfies the hidden tests

### How we know if it got it right

After the agent finishes (or times out), Harbor runs **`tests/test.sh`** in the same environment:

1. Pytest in `test_outputs.py` runs scenarios (normal run, max concurrency, SIGINT with 2/2/3 tasks vs max 2/3).
2. `test.sh` writes **`echo 1 > /logs/verifier/reward.txt`** on pytest success, else `0`.
3. Harbor reads **`reward`** ∈ {0, 1} → trial pass/fail.

**Pass** = reward `1`. **Fail** = reward `0` or agent/verifier timeout.

---

## 2 — Run one task (OpenRouter free or Claude Code)

```bash
export PATH="$HOME/.local/bin:$PATH"

# Sanity: oracle must pass (uses solution/solve.sh; no LLM)
harbor run -p /tmp/terminal-bench-2/cancel-async-tasks -a oracle
```

### OpenRouter **free** model (recommended)

Uses **`terminus-2`** + LiteLLM (same free ids as HSM `DEFAULT_LLM_MODEL`).

```bash
export OPENROUTER_API_KEY=sk-or-v1-...   # https://openrouter.ai/keys

# Model: openrouter/<openrouter-catalog-id>
export HARBOR_MODEL="${HARBOR_MODEL:-openrouter/openai/gpt-oss-120b:free}"
# Also try: openrouter/qwen/qwen3-coder:free  or  openrouter/openrouter/free

harbor run \
  -p eval/harbor-tasks/hsm-verdict-gate \
  -a terminus-2 \
  -m "$HARBOR_MODEL" \
  --job-name hsm-verdict-or-free \
  --n-concurrent 1
```

One-liner from repo root:

```bash
export OPENROUTER_API_KEY=sk-or-v1-...
bash scripts/harbor-openrouter-free.sh eval/harbor-tasks/hsm-verdict-gate
```

`:free` models can **429** under load; use a paid slug (no `:free`) for stable benches.

### Claude Code via OpenRouter (optional)

Needs **Claude Code CLI**; points Anthropic client at OpenRouter:

```bash
export OPENROUTER_API_KEY=sk-or-v1-...
export ANTHROPIC_API_KEY="$OPENROUTER_API_KEY"
export ANTHROPIC_BASE_URL="https://openrouter.ai/api/v1"

harbor run \
  -p /tmp/terminal-bench-2/cancel-async-tasks \
  -a claude-code \
  -m openai/gpt-oss-120b:free \
  --job-name tb2-claude-or-free
```

### Claude Code + Anthropic (paid)

```bash
export ANTHROPIC_API_KEY=sk-ant-...

harbor run \
  -p /tmp/terminal-bench-2/cancel-async-tasks \
  -a claude-code \
  -m anthropic/claude-opus-4-6 \
  --job-name tb2-cancel-async-claude
```

Full TB2 dataset with OpenRouter:

```bash
harbor run --dataset terminal-bench@2.0 \
  -a terminus-2 \
  -m openrouter/openai/gpt-oss-120b:free \
  -n-concurrent 1
```

Jobs land under **`./jobs/<job-name>/`**.

---

## 3 — Read the ATIF trajectory

Each trial writes **`jobs/<job>/trials/<trial>/agent/trajectory.json`** (ATIF v1.7).

```bash
harbor view ./jobs
# or
jq '.schema_version, .agent, .final_metrics, (.steps | length)' \
  ./jobs/tb2-cancel-async-claude/trials/*/agent/trajectory.json
```

### ATIF fields (what happened)

| Field | Meaning |
|-------|---------|
| `schema_version` | e.g. `ATIF-v1.7` |
| `session_id` | Run id (may be shared across subagents) |
| `agent` | Agent name, model, tool definitions |
| `steps[]` | Ordered history: user/assistant/tool/system messages, observations, metrics per step |
| `final_metrics` | Tokens, duration, outcome summary |

**Did we pass?** Check:

- `jobs/.../result.json` (or viewer **Verifier** tab) → `verifier_result.rewards.reward` == **1**
- `logs/verifier/reward.txt` inside the trial artifacts
- Optional: `logs/verifier/ctrf.json` — pytest CTRF report

**Common failure (cancel-async-tasks):** agent uses `asyncio.gather` without proper cancellation → SIGINT tests fail → reward `0`. Read `tests/test_outputs.py` `test_tasks_cancel_above_max_concurrent` and verifier stdout in the trial logs.

---

## 4 — Improve via prompt (rerun a few tasks)

Harbor does not edit `instruction.md` for you — you change the **task** or add **agent/harness** config:

1. **Richer `instruction.md`** — explicit SIGINT + `TaskGroup` hint, forbid `ThreadPoolExecutor`.
2. **Rerun subset:**

```bash
harbor run -p /tmp/terminal-bench-2/cancel-async-tasks -a claude-code -m anthropic/claude-opus-4-6
harbor run -p /tmp/terminal-bench-2/filter-js-from-html -a claude-code -m anthropic/claude-opus-4-6
```

3. Compare **`mean reward`** across jobs in `harbor view` or `jobs/*/summary.json`.

Track whether finalize-style constraints help — same idea as Company OS `validate-delivery` needing `PASS|FAIL|BLOCKED` in the reply.

---

## 5 — Your own eval (HSM-II starter task)

Repo-local task (mirrors **validate-delivery verdict gate** without full Company OS):

```bash
harbor run -p eval/harbor-tasks/hsm-verdict-gate -a oracle
harbor run -p eval/harbor-tasks/hsm-verdict-gate -a claude-code -m anthropic/claude-opus-4-6
```

See **`eval/harbor-tasks/hsm-verdict-gate/`** and extend with more scenarios (agent-chat NDJSON shape, meta-harness scores, etc.).

### Map Harbor ↔ HSM meta-harness

| Harbor (TB2) | HSM Company OS meta-harness |
|--------------|-----------------------------|
| `instruction.md` | Operator message + skill prompt |
| `environment/` | `hsm_console` + company-console |
| `tests/test_outputs.py` | `evaluate_turn.py` scoring |
| `reward.txt` | `score`, `finalized`, `tool_calls` |
| `trajectory.json` (ATIF) | NDJSON stream + `agent_runs` telemetry |

Bridging both: use Harbor for **containerized coding tasks**; keep **meta-harness** for **live agent-chat** regression (`scripts/meta-harness/meta_harness.py --tasks 8`).

---

## Quick reference

```bash
harbor task init my-task          # scaffold new task
harbor task start-env -p my-task -i   # interactive container
harbor run -p my-task -a oracle       # prove solvable
harbor run -p my-task -a claude-code -m anthropic/claude-opus-4-6
harbor view ./jobs
```

**Links:** [Harbor docs](https://www.harborframework.com/docs/tasks/task-tutorial) · [TB2 repo](https://github.com/harbor-framework/terminal-bench-2) · [ATIF RFC](https://github.com/harbor-framework/harbor/blob/main/rfcs/0001-trajectory-format.md)
