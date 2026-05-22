# HSM-II Harbor eval tasks (step 6 — build your own)

Harbor task format = portable Company OS evals. Each folder is one gradable scenario.

## Layout (copy this for every new task)

```
my-task/
├── instruction.md      # Agent-visible spec ONLY
├── task.toml           # Timeouts, resources
├── environment/
│   ├── Dockerfile
│   └── <fixture files>
├── solution/solve.sh   # Oracle (proves task is solvable)
└── tests/
    ├── test.sh         # Writes /logs/verifier/reward.txt
    └── test_outputs.py # Pytest = source of truth
```

## Tasks in this repo

| Task | Maps to |
|------|---------|
| `hsm-verdict-gate/` | Company OS `validate-delivery` PASS/FAIL/BLOCKED gate |
| `instruction.v2.md` | Stronger prompt for step 5 A/B |

## Step 6 checklist — add your next eval

1. `harbor task init hsm-my-scenario` (or copy `hsm-verdict-gate/`)
2. Write `instruction.md` (what the agent sees).
3. Put fixtures in `environment/` (logs, fake API responses, repo snapshot).
4. Write `tests/test_outputs.py` (what “correct” means).
5. `harbor run -p eval/harbor-tasks/hsm-my-scenario -a oracle` → must get reward **1**.
6. `bash scripts/harbor-claude-code-openrouter.sh eval/harbor-tasks/hsm-my-scenario`
7. `harbor view ./jobs` → read ATIF + verifier logs.

## Bridge to meta-harness (live agent-chat)

| Harbor | Company OS |
|--------|------------|
| `instruction.md` | Operator message + skill |
| `tests/test_outputs.py` | `evaluate_turn.py` scoring |
| `reward.txt` | `finalized`, `score`, `tool_calls` |

Next shared eval ideas:

- **NDJSON shape** — fixture stream; pytest asserts `done` + `reply` present.
- **Tool evidence** — require `runtime` events with `tool_complete`.
- **Meta-harness parity** — export 8 `EVAL_TASKS` labels as 8 Harbor folders.

Run workshop scripts from repo root: `scripts/harbor-*.sh`.
