# Agent research packet and skill ablation

This exploratory local run used the same three protocol-v2 source questions and
Qwen3 4B Instruct model in four conditions: bounded `rg`, the full Company OS
research CLI packet with the bundled skill, an experimental shorter packet with
the skill, and the shorter packet without the skill. Every condition could call
the same source-read tool. The optional OpenJev judge was off. The raw model
turns, tool responses, token counts, and regex scores are in the per-case JSON
files and `summary.json`.

| Condition | Raw regex passes | Reviewed complete answers | Input tokens | Tool calls |
| --- | ---: | ---: | ---: | ---: |
| Bounded `rg` | 0/3 | 0/3 | 18,431 | 10 |
| Full CLI packet + skill | 2/3 | 2/3 | 47,896 | 10 |
| Experimental short packet + skill | 1/3 | 0/3 | 47,545 | 12 |
| Experimental short packet, no skill | 1/3 | 0/3 | 23,730 | 8 |

Use `reviewed-summary.json` for the answer verdict. It is an evaluating-agent
review of saved answers against the questions and cited code, not independent
or blinded review. The regex accepted both short-packet declaration answers
because they mentioned all three language names and the local JavaScript rule;
neither actually identified the Python or Rust extraction patterns the question
asked for. The full-packet answer did. The full-packet answer also correctly
gave seven adapter candidates plus `none` and the
`probability / (probability + none)` score. All four conditions failed the
source-safety question.

The shorter packet kept all eight ranked paths and line citations but trimmed
previews and metadata. In the adapter task it hid the useful test title in a
lower-ranked result; the model instead read an unrelated `ScoredCandidate`.
It did not reduce total input tokens with the skill because that condition made
more tool calls. A subsequent single-case probe with previews centered on the
cited line also failed adapter scoring; see
`../agent_research_line_preview_probe_20260927/summary.json`.

**Decision:** do not replace the full Company OS packet with either short
variant. The production research route and direct CLI remain on the full
packet. This run does not prove that the bundled skill itself improves answer
quality: there was no full-packet/no-skill arm, and both short-packet arms
failed the same tasks after review. The skill remains a usage guide, with no
measured causal benefit from this ablation.

Limits: three repository-specific tasks, one run per task and condition,
shared working tree not frozen, and local 4B model rather than the Company OS
production agent. The experimental packet implementation was reverted after
its failure; `summary.json` records its CLI and runner hashes, but replaying
that candidate would require reconstructing that code. Token counts are local
tokenizer counts, not billed provider usage.
