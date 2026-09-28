# Local paired agent answer evaluation — 2026-09-27

This run asks a local Qwen3 4B Instruct model to answer three repository source questions. Each case ran twice, with the same model, four-action limit, read-only source tool, and checkout. The order alternated by case. The baseline agent had bounded `rg` search and source reads. The research agent had the `agent-research` skill, the CLI packet with the `rg` backend, and the same source-read tool. The OpenJev **judge** was not enabled. The local Qwen weights share a base model with the installed OpenJev conversion, but this is a generative agent run, not a test of OpenJev reranking.

Run from the repository root, with the installed local MLX environment:

```bash
.cache/openjev/runtime/.venv-mlx/bin/python scripts/agent-research-agent-eval.py \
  --out docs/company-os/evidence/runs/<new-unique-directory>
```

`summary.json` and six per-run JSON files are the original raw output. Each per-run file records the question, model actions, tool responses, final answer, tokenizer input/output counts per turn, and wall time. The model generated each action as JSON, chose search queries and optional source reads, and had to finalize within four actions. Input counts include the skill and all repeated context. They are tokenizer counts from local MLX generation, not provider billing estimates. Search responses were capped at 12,000 characters, with tail results omitted if necessary.

Inspection found that the original keyword scorer falsely passed `declaration_units-research`: the answer gave the correct file and facts but invented an `@js` binding. The rubric was corrected after the run. `reviewed-summary.json` **rescores the saved answers without rerunning the model** and records both the original summary digest and revised rubric digest. `trace-review.json` explains the source-grounded verdicts. Treat the reviewed results as the current result; retain the raw files and original summary for audit.

| Condition | Source-grounded answers | Input tokens | Output tokens | Tool calls | Wall time |
|---|---:|---:|---:|---:|---:|
| Bounded `rg` + source read | 0/3 | 15,857 | 575 | 9 | 95.825 s |
| Skill + research CLI + source read | 1/3 | 41,354 | 540 | 9 | 196.506 s |

The research agent answered the OpenJev adapter mechanics correctly; the baseline agent read a test file and gave the wrong mechanism. Both agents failed the source-safety question. The research agent reached the four-action limit without a final answer. On declaration extraction, the baseline agent wandered to an unrelated binding crate, while the research agent found the implementation but added an unsupported claim. The small sample demonstrates a useful answer in one case. It does **not** establish a general task-success improvement, token savings, or any OpenJev judge benefit. Input tokens and wall time were substantially higher in this sample.
