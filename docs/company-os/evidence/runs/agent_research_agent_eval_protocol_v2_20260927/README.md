# Paired local agent evaluation, protocol v2

This run addresses two defects in the earlier three-case test. The
`declaration_units` question now asks which JavaScript **variable declarations**
are omitted, matching the source rather than suggesting a separate language
binding. Both agents can make up to four read/search tool calls and then have a
reserved fifth model turn for a final answer. The older fixture and runs remain
available; results across protocols are not pooled.

The same local Qwen3 4B Instruct model, three source-answer questions, source
read tool, and alternating condition order were used for bounded `rg` and
Company OS's own research CLI with its compact skill. The CLI used lexical
`rg` discovery. The optional OpenJev judge was off. The run used:

```bash
.cache/openjev/runtime/.venv-mlx/bin/python scripts/agent-research-agent-eval.py \
  --protocol v2 \
  --fixture docs/company-os/examples/agent-research-agent-eval.v2.json \
  --out docs/company-os/evidence/runs/<new-unique-directory>
```

`summary.json` and six per-case files are immutable raw output from the model
run: questions, actions, tool responses, final answers, tokenizer counts, and
wall time. The initial regex scorer recorded 1/3 for research because it
accepted “skip” but failed to recognize “omits ... local” in an otherwise
source-grounded declaration answer. The rubric was corrected and the saved
answers were **rescored without another model call**:

```bash
python3 scripts/agent-research-agent-eval.py --protocol v2 \
  --fixture docs/company-os/examples/agent-research-agent-eval.v2.json \
  --out docs/company-os/evidence/runs/agent_research_agent_eval_protocol_v2_20260927 \
  --rescore-existing
```

Use `reviewed-summary.json` for the current outcome; it records the original
summary hash and revised rubric hash. `trace-review.json` explains the
source-grounded verdicts.

| Condition | Accepted answers | Relevant source in tool output | Input tokens | Output tokens | Tool calls | Wall time |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Bounded `rg` + source read | 0/3 | 3/3 | 18,431 | 552 | 10 | 110.886 s |
| Compact skill + our CLI + source read | 2/3 | 3/3 | 36,135 | 635 | 8 | 201.393 s |

On declaration extraction, the baseline saw and cited the implementation but
answered only the JavaScript omission; the CLI agent answered the Python,
Rust, and JavaScript parts and the local-variable omission. On choice scoring,
the baseline read a test and gave the wrong formula; the CLI agent cited the
implementation and gave the correct seven-candidate grouping and
`probability / (probability + none)` formula. Both agents failed source safety;
the CLI agent cited a workspace-scope test and mistook a 1 MB source-file bound
for the 24-line/4,000-character excerpt bounds in `scripts/agent-research.mjs`.

This run shows two additional correct answers in this tiny local sample, but
**not fewer tokens**: CLI input tokens were 96.1% higher and wall time was
81.6% higher. Seeing the relevant file in a tool packet was insufficient for
both agents; the answer depends on what the model chose to read and infer.
One run per task provides no uncertainty interval. The shared working tree was
not frozen. This local 4B model is not Company OS's production agent runtime,
and tokenizer counts include repeated skill/tool context rather than provider
billing. A representative Company OS quality pack and a held-out evaluation
are still required for a general effectiveness claim.
