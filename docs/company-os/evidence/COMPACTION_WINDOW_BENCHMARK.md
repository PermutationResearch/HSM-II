# Compaction window benchmark — sliding window + sinks vs summary

Measured 2026-09-11 · artifact `runs/compaction_window_bench.json` (500
questions, both gates) and `runs/compaction_window_bench_plain_metadata.json`
(100 questions, real gate, marker-free windows) · binary
`hsm-compaction-window-bench` (`crates/hsm-compaction-window-bench`).

## Question

arXiv:2608.28444 ("Sliding-window beats linear attention", Jolicoeur-Martineau
et al., Aug 2026) shows that a training-free sliding window with a few
never-evicted sink tokens matches or beats post-trained linear-attention
retrofits, and explains why: a fixed-size compressed state must decide what to
remember and gets that wrong; a verbatim window plus sinks never has to decide.
The counterpoint (arXiv:2509.24552) finds that in a hybrid, smaller windows
force better use of long-term memory.

Company OS compaction is the fixed-size-state design: the context crate
summarizes everything before a cut into one summary, and the LCM
semantic-quality gate exists to police the "what to remember" problem. This
bench asks, on LongMemEval, whether a verbatim window with pinned sinks and a
receipted eviction (no summary) preserves the evidence a later question needs
better than the summary, at what token cost, across window sizes.

## Method (deterministic, no LLM calls)

Every `longmemeval_oracle.json` question is replayed as a transcript through
the real `hsm-agent-context` `ContextManager` + `DeferredCompactor`:

- items: one instruction sink (`# AGENTS.md instructions … </INSTRUCTIONS>`),
  then the question's evidence sessions interleaved with 6 distractor sessions
  pooled from other questions (seeded order, seed 7), each session preceded by
  a dated line, then the question as the last user turn;
- compaction is driven at every session boundary exactly as the transport
  executor drives it: hard threshold → `force()` until the estimate is under
  90% of a 12,000-token window (the retained-user-message budget is scaled to
  the product ratio, 64k/272k; pinned-sink budget 1,024 tokens);
- the summary provider mirrors the LCM lane's `create_summary` (role + first
  200 chars per message, `[Preserved evidence]` markers) and its inventory
  (`semantic_quality::inventory_markers`); a prior compaction folds in as its
  first three lines, like the LCM active-window pointer;
- arms: `full` (no compaction), `summarize` (current product path),
  `summarize_sinks` (summary + critical/handoff markers pinned verbatim),
  `evict_sinks` (no summary: sinks + retained user messages + eviction receipt
  naming the recall handle); windows 2/4/8/16 preserved recent turns;
- gates: the real `LcmCompactionGate` and a scripted admit-all;
- scoring, over the final model-visible context minus the question item:
  fraction of answer-session turns surviving verbatim (and by 120-char
  prefix), split by role; whether an answer-bearing turn (one containing every
  content word of the gold answer) survives; estimated tokens; refusals.

Numbers are comparable between arms here, not to published LongMemEval
scores. The transcript length (~29k tokens) to window (12k) ratio stands in
for a 272k window over a ~700k-token history.

## Results — tagged date lines (every window scoreable; LCM gate == admit-all, 0 refusals)

| arm | window | verbatim | prefix | user turns | assistant turns | answer turn verbatim / prefix (n=221) | tokens | ratio to full | installs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| full | – | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 / 1.000 | 29171 | 1.000 | 0 |
| summarize | 2 | 0.519 | 0.660 | 0.947 | 0.092 | 0.783 / 0.891 | 8280 | 0.284 | 3.3 |
| evict_sinks | 2 | 0.546 | 0.547 | 0.947 | 0.146 | 0.814 / 0.819 | 6960 | 0.239 | 2.5 |
| summarize | 4 | 0.536 | 0.647 | 0.957 | 0.116 | 0.805 / 0.869 | 8827 | 0.303 | 3.9 |
| evict_sinks | 4 | 0.564 | 0.565 | 0.961 | 0.168 | 0.828 / 0.833 | 7855 | 0.269 | 2.9 |
| summarize | 8 | 0.568 | 0.636 | 0.970 | 0.167 | 0.810 / 0.860 | 9899 | 0.339 | 5.5 |
| evict_sinks | 8 | 0.582 | 0.583 | 0.969 | 0.196 | 0.824 / 0.833 | 8505 | 0.292 | 3.7 |
| summarize | 16 | 0.647 | 0.655 | 0.989 | 0.307 | 0.855 / 0.864 | 12842 | 0.440 | 15.9 |
| evict_sinks | 16 | 0.651 | 0.652 | 0.989 | 0.314 | 0.864 / 0.869 | 11742 | 0.403 | 9.7 |

`summarize_sinks` tracks `summarize` within 0.01 on every column (pinned
lines ≈ 7 per question, all of them session-date handoffs): LongMemEval chat
carries no `Decision:` / `Constraint:` / `Objective:` lines, so this dataset
cannot show what sinks buy. The crate tests do (`pinned_sinks_carry_critical_markers_a_forgetful_summary_drops`,
`sinks_survive_a_second_compaction_and_merge_new_evidence`).

Per question type, window 2 (answer-bearing turn survival, verbatim / prefix):

| type | summarize | evict_sinks |
|---|---:|---:|
| single-session-user (n=50) | 0.980 / 1.000 | 0.980 / 0.980 |
| knowledge-update (n=46) | 0.913 / 0.957 | 0.935 / 0.935 |
| temporal-reasoning (n=56) | 0.857 / 0.929 | 0.875 / 0.875 |
| multi-session (n=29) | 0.690 / 0.862 | 0.759 / 0.759 |
| single-session-assistant (n=40) | 0.350 / 0.650 | 0.425 / 0.450 |

## Results — plain date lines (the shape the LongMemEval harness writes today), real gate, 100 questions

| arm | window | refusal rate | reason | installs | tokens | ratio to full |
|---|---:|---:|---|---:|---:|---:|
| summarize | 2 | 0.90 | not scoreable | 0.9 | 26821 | 0.803 |
| summarize | 8 | 0.94 | not scoreable | 1.3 | 28073 | 0.841 |
| evict_sinks | 2 | 1.00 | not scoreable | 0.3 | 28820 | 0.863 |
| evict_sinks | 8 | 1.00 | not scoreable | 0.3 | 29710 | 0.890 |

## What the data says

1. **Eviction with sinks beats the summary on exact recall and cost at every
   window.** Verbatim survival +0.03 at window 2 (0.546 vs 0.519), answer-bearing
   turn survival +0.03 (0.814 vs 0.783), 16% fewer tokens (6960 vs 8280) and
   fewer compactions. The margin is largest on multi-session (+0.07) and
   single-session-assistant (+0.075) questions, exactly where the summary's
   fixed-size state has to choose.
2. **The summary wins only on fuzzy recall.** Its 200-char prefixes lift prefix
   survival to 0.66 vs 0.55, and answer-turn prefix survival to 0.89 vs 0.82.
   That is the one thing a compressed state does that a window cannot: keep a
   fragment of everything. It costs 20% more tokens, and the fragment is what
   a recall handle re-fetches exactly.
3. **Window size is the dominant lever.** Assistant-turn survival more than
   doubles from window 2 to 16 (0.146 → 0.314 under eviction) at 1.7x the
   tokens (0.239 → 0.403 of full). User-turn evidence survives ~0.95 in every
   arm because the retained-user-message channel keeps it verbatim; assistant
   turns are what compaction loses, so `min_preserved_recent_turns` decides
   assistant-evidence recall, not the strategy.
4. **The real gate refuses to compact plain conversation at all.** With date
   lines written as prose, 90–100% of windows are `not scoreable` and the
   context stays at 0.80–0.89 of the full transcript. Company OS today leaves
   marker-free chat uncompacted until receipted truncation rewrites tool
   outputs. Writing structured metadata as tagged lines (`Handoff: …`) makes
   every window scoreable and drops refusals to zero; whether an eviction that
   claims nothing should be admissible on a marker-free window is a gate-policy
   decision left to the DRI (see follow-ups).

## Decision

- **Adopted (crate, default on):** critical markers (`TaskObjective`,
  `Decision`, `Constraint`, `GovernanceReceipt`, `TruncationReceipt`) are
  pinned verbatim as a `<pinned_evidence>` contextual block that is installed
  ahead of the summary and survives every later compaction
  (`ContextManager::pin_sinks`, `ContextConfig::pinned_sink_kinds`,
  `pinned_sink_token_budget`). The gate scores pinned block + summary, so a
  forgetful summary is admitted only because the evidence actually survives.
- **Adopted (LCM lane):** the active-window compaction pointer carries the
  critical markers verbatim (`Pinned evidence (verbatim; survives compaction):`)
  and merges the pinned lines of earlier pointers it archives; earlier pointers
  fold into the new summary verbatim so recall handles chain
  (`src/lcm/mod.rs`, `pinned_evidence_for`, `pointer_pinned_lines`).
- **Available, not default:** `CompactionStrategy::EvictWithSinks` replaces
  the window with sinks + retained user messages + an eviction receipt naming
  the rollback pointer as the recall handle; no summary is produced and
  receipts chain across compactions. Recommended for lanes with recall tools
  (`lcm_recall`) and tool-heavy transcripts, where the summary's 200-char
  prefixes are worth least and exact re-fetch is worth most. The default stays
  `Summarize` because the summary still wins prefix recall for
  single-session-assistant questions; flipping the default is a DRI call with
  this table as the evidence.
- **Window:** keep `min_preserved_recent_turns` contract-owned; the trade-off
  curve above (2 → 16 turns: +0.17 assistant survival for +0.16 of the window)
  is the input for setting it per lane.
- **Model selection:** do not run retrieval-heavy agent lanes on
  sliding-window or linearized local models. In the paper, the *winner*
  recovered under 20% of baseline needle-in-a-haystack accuracy; any local-model
  lane doing retrieval or long-context reasoning needs full attention. Recorded
  in `MODEL_GOVERNANCE.md` invariants.

## Caveats

- No LLM answer pass was run; survival of evidence is the proxy. The metric
  is exact string containment, so paraphrased evidence counts as lost.
- The oracle variant's haystacks are the answer sessions; distractors are
  pooled from other questions (same construction as `RETRIEVAL_BENCHMARK.md`).
- Sinks are inert on this dataset; their behavior is proven by crate tests on
  operational transcripts, not measured here.
- The 12k window / 29k transcript is a scaled stand-in; absolute token counts
  are bench-specific.

## Follow-ups (not filed as beads here)

- Gate policy: decide whether an `EvictWithSinks` proposal (no summary claim,
  recall handle present) may be admitted on a `not scoreable` window, or
  whether the fail-closed rule stays absolute.
- ~~Write session metadata as tagged marker lines in the LongMemEval and
  agent-chat harnesses so the real gate can score their windows.~~ Done
  2026-09-12: `hsm-longmemeval`, `hsm-longmemeval-agent-chat`, and
  `hsm-native-eval` now emit `Handoff: session metadata: …` through
  `semantic_quality::session_metadata_line` (the bench's tagged mode uses the
  same helper; refusals 0.0 at 50 questions). The `session metadata:`
  substring is kept so the eval belief scorer's down-weight still applies.
- Expose `compaction_strategy` through the guardrail contract's
  `ContextThresholds` so a lane can adopt eviction without a code change.
- Re-run with an LLM answer pass once a full-attention local lane is available.

## Reproduce

```bash
cargo build -p hsm-compaction-window-bench --offline
./target/debug/hsm-compaction-window-bench --gate both
./target/debug/hsm-compaction-window-bench --gate lcm --plain-metadata --limit 100 --windows 2,8 \
  --output docs/company-os/evidence/runs/compaction_window_bench_plain_metadata.json
```
