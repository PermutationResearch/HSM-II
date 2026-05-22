# hsm-verdict-gate

Starter Harbor task for HSM-II evals. Mirrors the **validate-delivery** acceptance rule in agent-chat: the agent must emit an explicit **PASS / FAIL / BLOCKED** verdict after reading evidence.

## Run

```bash
harbor run -p eval/harbor-tasks/hsm-verdict-gate -a oracle
harbor run -p eval/harbor-tasks/hsm-verdict-gate -a claude-code -m anthropic/claude-opus-4-6
```

## Extend toward Company OS

- Swap `build_log.txt` for artifacts fetched from a smoke script.
- Add a second test task that expects `FAIL` when the log contains `FAILED`.
- Bridge scores to `scripts/meta-harness/evaluate_turn.py` composite weights.
