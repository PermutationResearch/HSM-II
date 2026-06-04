# hsm-tool-evidence-gate

Starter Harbor task for building **your own** HSM evals. Same shape as `hsm-verdict-gate`:

| File | Role |
|------|------|
| `instruction.md` | What the agent sees |
| `environment/` | Container + fixture data |
| `tests/test_outputs.py` | Pytest grading |
| `tests/test.sh` | Writes `/logs/verifier/reward.txt` |
| `solution/solve.sh` | Oracle (`harbor run -a oracle`) |

```bash
harbor run -p eval/harbor-tasks/hsm-tool-evidence-gate -a oracle
bash scripts/harbor-ollama.sh eval/harbor-tasks/hsm-tool-evidence-gate
```

Customize: change `turn_summary.json`, rubric in `instruction.md`, and assertions in `test_outputs.py`.
