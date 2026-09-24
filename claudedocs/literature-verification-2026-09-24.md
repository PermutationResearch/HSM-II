# Literature verification: tool offloading and reasoning passback (2026-09-24)

An external literature review supported four harness claims. Two were checked citation by citation against primary sources (arXiv abstracts, vendor posts, official docs). Only verified sources inform the harness plan.

## Reasoning passback

**Claim:** dropping a reasoning model's prior-turn reasoning degrades agentic and coding performance.

**Verdict:** supported in direction. The magnitude depends on the task.

| # | Source | Status | What it shows |
|---|---|---|---|
| 1 | MiniMax, "Interleaved Thinking Unlocks Reliable MiniMax-M2 Agentic Capability" (vendor, 2025-11-03) | Verified | Keep vs drop prior thinking: SWE-bench Verified 69.4 vs 67.2 (+3.3%); τ²-bench 87 vs 64 (+35.9%); BrowseComp 44.0 vs 31.4 (+40.1%); GAIA 75.7 vs 67.9 (+11.5%); xBench 72.0 vs 66.0 (+9.1%) |
| 2 | Sinha et al., "The Illusion of Diminishing Returns", arXiv:2509.09677 (preprint) | Verified | Removing prior-turn CoT from history makes non-thinking models stop using CoT; long-horizon execution degrades |
| 3 | Ballon et al., "Probing the Trajectories of Reasoning Traces in LLMs", arXiv:2601.23163 (preprint) | Verified | Accuracy rises with the share of the model's own reasoning supplied, driven by content not length (forced re-injection setting, not ordinary agent context) |
| 4 | Cheng et al., "Reasoning that Travels", arXiv:2605.28913 (preprint) | Verified, nuanced | Full traces often transfer across models; prefix effects are task-dependent |
| 5 | Bhupatiraju & Nyaupane, "Are Stated Reasoning Steps Causally Load-Bearing?", arXiv:2609.27038 (preprint) | Verified | 76.9% ± 2.8% of Qwen3-4B stated steps load-bearing at the best mid layer |
| 6 | Li et al., "When Thinking Fails", arXiv:2505.11423; Li et al., "Thinking Makes LLM Agents Introverted", arXiv:2602.07796 (preprints) | Verified | Counter-evidence on a different mechanism: CoT prompting hurts instruction following; mandatory thinking cuts disclosure. Qualifies the claim, does not contradict it |
| 7 | Cursor, "Improving Cursor's agent for OpenAI Codex models" (vendor, 2025-12-04) | Verified | Source of the "30%" figure: removing reasoning traces cost GPT-5-Codex 30% on Cursor's internal Cursor Bench; OpenAI reported about 3% for GPT-5 on SWE-bench |
| 8 | OpenAI reasoning guide; Anthropic thinking docs (current) | Verified | OpenAI "highly recommend" passing reasoning items back; Anthropic requires thinking blocks within a tool-use turn and recommends them across turns |

**Magnitude:**
- Multi-tool agent tasks: large, +12–40% (MiniMax); 30% on Cursor Bench.
- SWE-bench-style coding: small, about 3%.
- The "30% on a coding benchmark" figure is a model-specific result on a proprietary eval.

**For Company OS:** the `hsm` worker is a multi-tool agent loop on a reasoning model and currently drops reasoning every turn. Passing it back moves up the priority list, measured with the eval rather than assumed.

## Tool schema offloading

**Claim:** moving rarely used tool definitions out of the static prompt cuts tokens without lowering task success.

**Verdict:** token savings well supported. Success effects measured only at large catalogs or with small models.

| # | Source | Status | What it shows |
|---|---|---|---|
| 1 | Sakizli, "TSCG: Deterministic Tool-Schema Compilation", arXiv:2605.04107 (preprint) | Verified | 52–57% token savings; Phi-4 14B tool accuracy 0% → 84.4% at 20 tools (90.3% at 50) |
| 2 | Lumer et al., "Tool-to-Agent Retrieval", arXiv:2511.01854 (preprint) | Misattributed in the review | +19.4% Recall@5 / +17.7% nDCG@5 vs prior agent retrievers; no end-to-end tool-calling metric, and not compared with full-catalog prompts |
| 3 | Patel et al., "Dynamic Tool Dependency Retrieval", arXiv:2512.17052 (**ACL 2026 Findings**, peer-reviewed) | Verified | Function-calling success +23–104% vs static retrievers |
| 4 | Survey "How to Make Tool-Using LLM Agents Efficient?" with a "Deferred Schema Exposure" category | **Not found** | Drop from the citation list |
| 5 | Arcade, "Anthropic Tool Search Test: 4,000 Tools" (vendor, 2025-12-03) | Verified | Retrieval success 56% regex / 64% BM25 on 4,027 tools (25 tasks) |
| 6 | Stacklok, "MCP Optimizer vs Anthropic's Tool Search Tool" (vendor, competitor comparison) | Verified | 34% vs 94% on 2,792 tools |
| 7 | Krikorian et al., "NTILC: Neural Tool Invocation via Learned Compression", arXiv:2606.06566 (preprint) | Verified | Owner of the fragment wrongly attached to AgentRouter: >95% context reduction, up to 74% lower latency vs long-context in-context-tools baselines |
| 8 | Cursor, "Improved token efficiency for longer agent runs" (2026-09-23) and "Dynamic context discovery" (2026-01-06) (vendor) | Verified | Offloading built-in tools each used in <20% of conversations cut tool-description tokens 60%; per-server MCP schema folders cut total agent tokens 46.9% in sessions using them |

**What the verified evidence does not show:**
- The effect on task success for small catalogs of about 20–30 tools, which is the worker's size (24 tools).
- That search-based deferral is reliable: shipped tool search reached only 34–64% on large catalogs.

**For Company OS:**
- **Worker:** keep the 7 tools used in ≥20% of runs described and offload the rest (Cursor's regime). Measure task success, since no verified study covers this catalog size.
- **AgentChat lane:** it defers every tool, including read/grep/bash, behind BM25 `tool_search`. That is the weak-retrieval pattern; keep a small core visible.

## Corrections to the external review

- Its sections 3 and 4 were merged: the "planner + cheap workers" section carried the tool-offloading papers, caveats and bottom line.
- The fragment "95% context cut, up to 74% lower latency" belongs to NTILC, not AgentRouter (arXiv:2609.22951, a model-routing paper).
- Tool-to-Agent Retrieval measures retrieval ranking only.
- The "Deferred Schema Exposure" survey could not be found.
- Not verified here: the emphasis-walls and planner/router citations.
