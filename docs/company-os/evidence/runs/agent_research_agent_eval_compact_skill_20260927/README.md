# Paired local agent evaluation: compact Company OS research skill

This is a new model run on 2026-09-27, not a rescore of older answers. It used the
same three source-answer questions, local Qwen3 4B Instruct model,
four-action limit, source-read tool, and alternating order as the earlier
[full-skill run](../agent_research_agent_eval_owned_20260927/summary.json).
The baseline agent used bounded `rg` plus source reads. The research agent used
Company OS's own `scripts/agent-research.mjs` with the `rg` discovery backend,
the compact `skills/agent-research/SKILL.md`, and the same source-read tool.
The optional OpenJev judge was not enabled. One question asks about adapter
source code; that does not mean the adapter was used for search.

Run from the repository root with the installed local MLX environment on a host
where the Mac GPU is available:

```bash
.cache/openjev/runtime/.venv-mlx/bin/python scripts/agent-research-agent-eval.py \
  --out docs/company-os/evidence/runs/<new-unique-directory>
```

`summary.json` and six per-run JSON files contain the original model actions,
tool responses, answers, tokenizer input/output counts per turn, and wall time.
The input counts include repeated chat context, the skill, and tool packets.
They are tokenizer counts from local MLX generation, not provider billing
estimates. Tool responses were capped at 12,000 characters. See
`trace-review.json` for answer inspection against source.

| Condition | Source-grounded answers | Input tokens | Output tokens | Tool calls | Wall time |
| --- | ---: | ---: | ---: | ---: | ---: |
| Bounded `rg` + source read | 0/3 | 15,889 | 535 | 9 | 107.646 s |
| Compact skill + Company OS CLI + source read | 1/3 | 27,967 | 477 | 8 | 156.827 s |
| Earlier full skill + Company OS CLI + source read | 1/3 | 44,387 | 394 | 10 | 279.946 s |

The compact skill reduced research-arm input tokens by 37.0% versus the full
skill in these runs while preserving the one accepted answer. It still used
76.0% more input tokens than bounded `rg` and took longer. The CLI agent got
the choice-scoring implementation right; the baseline gave the wrong formula.
Both conditions failed the source-safety and declaration-extraction questions.
In the latter, the CLI agent found the implementation but invented a browser
binding explanation. This is evidence of one task-level gain and a token cost
in a small local sample, not proof of a general success-rate gain or token
savings. The model is not Company OS's production agent runtime, and one run
per case provides no uncertainty interval. A representative Company OS quality
pack with task outcomes, tokens, and cost is still needed before a default-on
policy is justified.

The defensible current recommendation is to retain direct `rg` for exact
symbols, errors, or exhaustive matches and use our research CLI when the agent
needs source leads for a behavior question with no known file. That routing
recommendation itself has not been tested as a policy in this run.
