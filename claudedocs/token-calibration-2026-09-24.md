# Token calibration against the provider tokenizer (2026-09-24)

Model: `nvidia/nemotron-3-super-120b-a12b:free`, the model behind all 2,696 recorded gateway calls. OpenRouter documents `usage.prompt_tokens` as a native-tokenizer count.

Method: each section sent alone with `max_tokens: 1`, plus one full first-call replica. Content tokens = `prompt_tokens` − 16, the per-request overhead: a bare "ok" counted 17.
- 19 requests total: 12 planned + 7 retries after upstream "Service temporarily overloaded" errors. Two sections still failed and are not measured.
- Cost $0. Only usage numbers kept (`token-calibration-2026-09-24.json`).
- Content: harness prompt text (already sent on every production request), open-source `serde_json` sources for tool-result types, and invented task and memory text. No company records or credentials.
- Re-run: `python3 scripts/token-calibration/build_sections.py && python3 scripts/token-calibration/replay_count.py`. Override with `HSM_TOKEN_CALIBRATION_MODEL`, `HSM_TOKEN_CALIBRATION_ENV`, `HSM_TOKEN_CALIBRATION_OUT`.

## Measured ratios

| Content | Chars | Tokens | Chars/token | Real ÷ chars/4 |
|---|---:|---:|---:|---:|
| Console policy, full | 5,868 | 1,275 | 4.60 | 0.87 |
| Console policy, lean | 2,190 | 472 | 4.64 | 0.86 |
| Worker first user message (harness wrapper + task) | 9,906 | 2,400 | 4.13 | 0.97 |
| Worker system rules + few-shot (derived from replica) | 2,105 | 533 | 3.95 | 1.01 |
| Worker tool list | 2,764 | 720 | 3.84 | 1.04 |
| Memory-search JSON (UUIDs) | 3,729 | 1,333 | 2.80 | 1.43 |
| File read, line-numbered code | 12,288 | 4,448 | 2.76 | 1.45 |
| grep output (paths + code) | 12,288 | 5,078 | 2.42 | 1.65 |
| `ls -la`-style shell output | 801 | 498 | 1.61 | 2.49 |
| Directory listing | 2,286 | — | — | failed twice (upstream 503) |

**Reading:** chars/4 is accurate (±15%) for the harness's own prose. It undercounts tool results by 1.4–2.5×, and tool results are the largest cost source.

## Corrected worker baseline (real tokens per call)

| Source | Before (chars/4) | Calibrated | Basis |
|---|---:|---:|---|
| System rules + few-shot | ~550 | **533** | replica − parts |
| Tool list | 1,950 | **~2,030** | 7,800 measured chars ÷ 3.84 |
| First user message | ~4,470 | **~4,390** | provider first-call mean 6,970 − 16 − 2,563 |
| History (tool results + JSON) | ~5,740 | **~5,740** | provider totals (unchanged) |
| Output | 524 | 524 | provider |

Per-tool mean result size in real tokens (trace chars ÷ ratio):

| Tool | Mean result tokens |
|---|---:|
| grep | ~232k (the model's context is 262k) |
| company_memory_search | ~5.8k |
| read | ~3.1k |
| bash | up to ~6.3k (varies by output) |
| list_directory | not measured |

The grep figure is consistent with the 53% error rate in runs containing a huge result: such requests sit at or past the context limit.

## Real prices

The paid variant of the same model is listed at $0.08 / $0.45 per MTok. Had the recorded traffic run on it:
- **About $0.012 per completed task:** 122.9k prompt + 5.2k output tokens per successful run.
- Input is ~81% of that cost.
- The whole 351-run history would have cost about $3.39.

## Consequences for the harness

1. **Offload threshold.** 12 KiB of grep/code ≈ 4.4–5.1k real tokens stays inline. The preview (2 × 1,500 chars + header) is ≈ 1.2–1.4k tokens for code.
2. **Local estimator** (`hsm-agent-context/src/estimate.rs`, chars/4) undercounts code-heavy tails by 1.4–1.65×. `active_context_tokens` uses the provider total plus a local estimate of the tail, so compaction and microcompaction can trigger late when the tail is tool output. **Proposal:** a content-aware estimate (≈2.5 chars/token for tool results, 4 for prose), validated against the next calibration.
3. **Lean Console policy** saves **803** real tokens per Console request, not the 919 estimated by chars/4.
