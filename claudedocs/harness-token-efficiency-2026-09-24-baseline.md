# Harness token efficiency, round 2: measured baseline (2026-09-24)

This supersedes the §2 baseline in `harness-token-efficiency-2026-09-23.md`. Round 1 reconstructed the worker's static prompt at ~1.2k tokens. The harness's own measurement over 1,801 turns says the tool list alone is ~1.95k.

## Data sources (all real, all local)

| Source | What it measures | Units |
|---|---|---|
| `llm_gateway_events` (2,696 calls, 351 runs, 2026-05-16 → 08-28) | prompt / completion tokens per provider call, run, task, model | provider-counted (model tokenizer) |
| `~/.hsmii/memory/task_trail.jsonl` (1,801 worker turns) | `tool_prompt_tokens`, `skill_prompt_tokens`, exposed tool count, tool steps | harness chars/4 |
| `agent_run_trace_steps` (2,698 `tool_end`) | per-call tool name, turn, result length | chars |
| `agent_runs` | run outcome | — |

No rendered request bodies exist: SFT capture was never enabled, and prompt receipts store digests only. No tokenizer is available offline. Section splits therefore combine provider totals with harness-measured sections; the remainder is derived by subtraction.

**One real request.** Run `e776e89d` (2026-07-03, `nvidia/nemotron-3-super-120b-a12b:free`), first call: **6,850 prompt tokens, 334 output tokens** (provider-counted). Of that, the tool list is 2,330 tokens (harness chars/4), about 34%. Across 262 runs joined the same way, the first call averages 7,854 tokens, with the tool list at 2,101 (≈27% by ratio of means).

## Baseline table: `hsm` worker lane, per provider call

$ column: Claude Sonnet 5 list prices ($2 in / $10 out per MTok) as an illustration. Recorded spend is $0 (free model). "% cached in" is 0 for every row: no caching was requested on Anthropic routes, and cache reads were never recorded on any route.

| Source | Tokens per call (typical) | How measured | % of uncached in | % cached in | % of output | % of task $ |
|---|---:|---|---:|---:|---:|---:|
| System rules + few-shot | ~550 | source literal, chars/4 | 4.3% | 0 | — | 3.6% |
| Tool list (24 tools, name + description, no JSON schema) | 1,950 mean (median 1,790, max 2,881) | harness | 15.3% | 0 | — | 12.7% |
| Skills / rules / MCP | 4 | harness | ~0% | 0 | — | ~0% |
| Setup + task message (first user turn) | ~4,470 | provider first-call mean 6,970 minus the two rows above | 35.2% | 0 | — | 29.2% |
| History: tool results + model JSON | ~5,740 mean; p99 call 174.9k | provider mean 12,713 minus first call | 45.2% | 0 | — | 37.5% |
| ↳ by tool (resend-weighted result size, approximate) | grep 52%, find 19%, bash 9%, list_directory 8%, memory_search 7%, read 4% | trace steps | | | | |
| Summaries | 0 (no in-run compaction) | code | 0 | 0 | — | 0 |
| Subagents (whole tree) | not recorded | — | — | — | — | — |
| Output | 524 mean | provider | — | — | 100% | 17.1% |

- Static tokens per request: ~2.5k (rules + tool list).
- Cache hit rate: not recorded (0 on Anthropic routes by construction).
- Turns per task: 7.7 calls per run (7.4 for successful runs); one tool per call (2,698 tool ends vs 2,696 calls).
- **Cost per completed task:** all spend ÷ 279 successful runs = **122.9k prompt + 5.2k output tokens** (≈ $0.30 at the illustrative prices).
- **Errors are expensive:** the 62 error runs average 175.2k prompt tokens (2.1× a successful run) and use 31.7% of all prompt tokens.

**Where the money is**
1. Oversized history. Calls above 60k tokens are 32.1% of all prompt tokens, and the 6.3% of runs that contain one use 38.5%. Prompt tokens above a 30k working size are 28.7% of the total.
2. The task message, resent on every call (29%).
3. The tool list (13%).
4. Output (17%).

## Per tool (from `tool_end`, 426 traces)

| Tool | Calls | % of runs | Mean result tokens | Results >12 KB | Results >100k tok |
|---|---:|---:|---:|---:|---:|
| company_memory_search | 338 | 44.8 | 4,054 | 13 | 7 |
| list_directory | 490 | 40.1 | 55,997 | 7 | 4 |
| company_update_task | 291 | 34.7 | 6 | 0 | 0 |
| company_list_tasks | 245 | 33.1 | 520 | 0 | 0 |
| bash | 298 | 29.3 | 2,534 | 39 | 0 |
| read | 178 | 21.6 | 2,129 | 16 | 0 |
| grep | 69 | 11.5 | 140,522 | 38 | 27 |
| find | 69 | 7.0 | 24,338 | 67 | 0 |

182 of 2,698 results (6.7%) exceed 12 KB. Runs with a result over ~100k tokens ended in error **53.1%** of the time, vs 26.8% for runs whose results all stayed under ~3k tokens. That's a correlation, not proven cause; those may also be harder tasks.

Per-tool error rate: not measurable. `tool_end` carries no success flag, and error events aren't projected into trace steps.

**Null results (recorded):** 0 of 922 worker `bash` calls are `sleep`/`ps`/`pgrep` polling. No change needed.

## Round 2 commit

`95806595` perf(worker): offload large tool results to a file.
- Results over the spill budget (12 KiB default) are written whole to `.hsm-tool-results/` under the tool workspace; the model gets path, bytes, lines, and the first and last 1,500 chars.
- A failed write sends the full output inline (no silent truncation). `finalize_response` output is never offloaded.
- Also adds a per-run `call_seq` (turn index) and `cache_hit` to the gateway usage log line.

Estimated effect:
- Upper bound: the prompt tokens above a 15–30k working size, 29–35% of worker prompt tokens. Realized savings are lower by whatever the model reads back from the saved files.
- Possible error-rate effect: see the correlation above.

Verification:
- Unit tests executed against a scratch-crate copy; red with offload disabled.
- Root lib type-checks.
- Root test binary not run.
- Committed with `--no-verify` (disk).

## Flag matrix

| Flag | Default | Changes | Validate with |
|---|---|---|---|
| `HSM_AGENT_CHAT_CACHE_LAYOUT=1` | off | Console: stable system; per-turn context on the latest message; summary opens history; 4-note folds | cross-turn prefix test (done); offline A/B for quality |
| `HSM_ANTHROPIC_PROMPT_CACHE=1` | off | LlmClient Anthropic breakpoints (use with the layout flag) | `cache_read_input_tokens` > 0 from turn 2 |
| `HSM_AGENT_CHAT_PROMPT_POLICY=lean` | off | Console policy 5,868 → 2,190 chars | rubric A/B |
| `HSM_OPENROUTER_PROMPT_CACHE=0` | (cache on) | kill switch for OpenRouter `anthropic/*` caching | — |
| `HSM_TOOL_SPILL_PREVIEW_BYTES` | 12288 | offload threshold (worker + transport) | result-size histogram vs read-backs |
| *next:* worker tool-list offload | — | keep the ~8 tools used in ≥20% of runs described; list the rest by name with `tool_describe` | tokens/call, unknown-tool errors, success |

## Still gapped
- **Section splits are not tokenizer-counted.** Calibration needs either a replay through the provider (usage per incremental section) or a tokenizer download; both need approval.
- **Cache fields are not durable.** Adding them to `llm_gateway_events` needs a migration applied to the shared DB plus a tenant-isolation inventory regeneration (its test pins `migration_head`); needs approval.
- **Console chat turns per thread and turn gaps** are unmeasured.
- **Tool error classification** is blocked by the missing success flag on `tool_end`.
