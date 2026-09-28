# Paired local agent evaluation: full Company OS research skill

This 2026-09-27 run used the current Company OS research CLI, its then-full
skill, and the local Qwen3 4B Instruct model on three source-answer tasks.
The baseline had bounded `rg`; both conditions had the same source-read tool
and four-action limit. The optional OpenJev judge was disabled. `summary.json`
and six per-run JSON files record model turns, tool outputs, final answers,
local tokenizer counts, and wall time. See `trace-review.json` for inspection
of the deterministic scorer's verdicts against source.

| Condition | Accepted answers | Input tokens | Output tokens | Wall time |
| --- | ---: | ---: | ---: | ---: |
| Bounded `rg` | 0/3 | 15,889 | 535 | 99.920 s |
| CLI + full skill | 1/3 | 44,387 | 394 | 279.946 s |

The research condition answered the choice-scoring implementation question,
but used 2.79 times the baseline input tokens. It failed to finalize on the
other two tasks. This is a small local run, not evidence of a general gain.
The [compact-skill rerun](../agent_research_agent_eval_compact_skill_20260927/README.md)
uses the same model, fixture, runner, and CLI digests and is the current setup.
