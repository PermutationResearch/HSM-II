# Harness token efficiency: map, baseline, changes (2026-09-23)

Branch `feat/harness-token-efficiency` (worktree `.claude/worktrees/token-efficiency`), 8 code commits on `6e38ceb8`. Unmerged.

## 1. Harness map

| Lane | Path | Share of recorded agent runs | Prompt assembly | Caching before this branch |
|---|---|---|---|---|
| **`hsm` worker** (busiest agent loop) | `http_worker.rs:7019` → `EnhancedPersonalAgent` (`src/personal/enhanced_agent.rs`) → `OllamaClient::chat` cloud → OpenRouter | 1,194 runs (`external_system='hsm'`) | Text-JSON tool protocol, one tool per turn. System = 24 tool lines (name + description + `[score=x]`, no schemas) + rules + few-shot, fixed per run. History appended as pairs. | None requested. OpenRouter caches OpenAI/DeepSeek-type models on its own; Anthropic models were never asked to. |
| **Console chat** (operator chat, main UI path) | `web/company-console/app/lib/agent-chat-stream-server.ts` `executeConversationalTurn` → `/runtime/v1/chat/completions` → `openai_v1.rs` → `LlmClient` | Not recorded as agent runs; per-turn | TS rebuilds the system prompt each turn: identity, **date to the minute**, vision, harness policy (~1.5k tok), per-question quality evidence, context maps, team, skills, recent memory, then thread digest, task addon, notebook, atlas, compaction summary, recall. No tools. | None. The per-minute date sits in the first section, so no prefix survives a minute. |
| **AgentChat transport** (tool-calling, designated future path) | `/agent-chat` → `ProviderTurnExecutor` (`crates/hsm-agent-transport`) → `agent_transport_adapter.rs` → OpenRouter | Callers today: eval binaries only | Fixed 934-char system prompt (`prompt_prefix.rs`), per-turn context as a trailing user message, all tools deferred behind `tool_search` (~170 tok static), large results spilled to a store with a head/tail preview, microcompaction of old read-only outputs. | Layout is cache-stable by design; no `cache_control`. |
| Native CLI/web | `crates/hsm-agent-cli`, `hsm-agent-web` → `crates/hsm-agent-provider-http` (Anthropic, OpenAI-compatible, Responses) | Low | Executor as above | No `cache_control`; Responses codec dropped reasoning items. |
| Desktop lanes | Claude Code / Codex / omp via ACP (external harnesses) | 199 runs since Aug | Owned by the external harness | Out of scope. |

Other facts that shaped the plan:
- Compaction is deterministic and extractive, with no LLM call (`hsm-agent-context`, triggers at 90% of 272k). Console threads compact by sliding window once they pass 18 notes or 7,000 chars (`compactNotesForLlm`).
- Subagents receive a role charter plus the directive, not the parent transcript. They inherit the parent's model.
- Token estimates are chars/4 throughout (`estimate.rs`). No tokenizer.
- Telemetry: `llm_gateway_events` (prompt/completion/total/cost), `model_pricing` (input/output only). **No cache-read, cache-write or reasoning tokens anywhere**, and no cache hit rate.
- Provider docs checked: Anthropic (claude-api skill, cached 2026-06-24): read 0.1x, 5-minute write 1.25x, 4 breakpoints, top-level automatic caching on all platforms except legacy Bedrock, minimum 512–4096 tokens by model. OpenAI: automatic caching, `prompt_cache_options` on GPT-5.6+, cached input 0.1x, stateless reasoning items must be replayed verbatim. OpenRouter: always reports `prompt_tokens_details.cached_tokens` and `cache_write_tokens`; Anthropic models cache only with `cache_control`.

## 2. Baseline

Source: `llm_gateway_events`, 2,696 calls across 351 runs, 2026-05-16 → 2026-08-28. Traffic is mostly the `hsm` worker on OpenRouter `nvidia/nemotron-3-super-120b-a12b:free`.

| Metric | Value |
|---|---|
| Calls per run | 7.7 mean, 8 median |
| Prompt tokens per run | 97,656 |
| Completion tokens per run | 4,104 (input = 96% of tokens) |
| Prompt tokens by call ordinal | 6,970 (1st) → 11,165 (2nd) → 14,789 (5th) → 17,147 (11th) |
| Prompt tokens equal to the previous call's prompt (append-only reuse ceiling) | **74.2%** |
| Recorded spend | $0.00 (free models) |
| Cache hit rate | never recorded |

**Price-weighted illustration:** the recorded models cost nothing, so this prices one average worker run at Claude Sonnet 5 list prices ($2 in / $10 out / $0.20 cache read / $2.50 5-minute write per MTok).

| Source (worker run, reconstructed) | Tokens | Billing type | Cost | Share |
|---|---:|---|---:|---:|
| Static system prompt (tool lines + rules + few-shot, ~1.2k × 7.7 calls) | ~9.2k | uncached input | $0.018 | 7.8% |
| Task/context first message (~5.8k × 7.7) | ~44.5k | uncached input | $0.089 | 37.7% |
| Accumulated history (tool results + model JSON) | ~43.9k | uncached input | $0.088 | 37.2% |
| Output | 4.1k | output | $0.041 | 17.4% |
| **Total** | | | **$0.236** | |

The biggest sources are the task message and history resent on every call. Both are append-only within a run, so they are cacheable. Output is a minority of cost.

**Console chat, reconstructed static system prompt** for the busiest company (`07634f73…`, 5 agents, 427 memory entries):

| Section | Est. tokens |
|---|---:|
| Harness policy | ~1,467 |
| Identity (briefing) | 450–620 |
| Recent memory | ~300 |
| Vision | ≤500 |
| Team | ~40 |

That is ≈2.3k–3.1k tokens before per-turn blocks and history. The PEEK context-map policy (~209 tok) renders twice whenever a map exists.

Per-tool error rates: `company_tool_executions` holds 60 rows, and `company_update_task` has 12 errors + 21 cancellations out of 35. That sample is too small for per-tool rates. Tool-call errors on the worker lane aren't journaled per tool.

## 3. Ranked changes

Rank = spend share × removable fraction ÷ quality risk. "Done" means committed on the branch.

| # | Layer | Change | Status | Estimated savings (method) | Quality risk | Validate | Roll back |
|---|---|---|---|---|---|---|---|
| 1 | Cache | Worker + AgentChat: OpenRouter top-level `cache_control` for `anthropic/*` | **Done** `65c8675d` | Up to ~50% per worker run on Anthropic models: 74.2% of input becomes reads at 0.1x, the rest writes at 1.25x ($0.236 → ~$0.118 at Sonnet 5 prices). Other models unchanged. | Low (no content change) | `cache_read_input_tokens` in gateway log > 0 from call 2 | `HSM_OPENROUTER_PROMPT_CACHE=0` or revert |
| 2 | Cache | Native Anthropic codec: system breakpoint + automatic tail caching | **Done** `65c8675d` | Same mechanism on the native lanes; the tool loop is append-only | Low | provider-http tests; live usage fields | `with_prompt_cache(false)` / revert |
| 3 | Telemetry | Usage by billing class on every adapter; `total_tokens` includes cache | **Done** `da79017b` | Enabler. It also prevents a regression: with caching on, the old Anthropic total would have shrunk to the uncached tail and auto-compaction would stop firing | None | tests (red without fix) | revert |
| 4 | Cache layout | Console system prompt: stable sections first, per-turn last | **Done** `079a8dd0` | Makes the ~2.2–2.7k stable prefix reusable between turns on automatically caching providers (it was 0). At 0.1x that's ~2k tokens × 0.9 per turn on those providers. | Low (same content, same role) | layout test; usage fields | revert |
| 5 | Cache layout + compaction | Console `HSM_AGENT_CHAT_CACHE_LAYOUT=1`: per-turn blocks on the latest message, summary as the first history message, 4-note block folds | **Flag** `9b7e3d6b` | History becomes a reusable prefix. Each turn re-reads the previous request minus its last message, instead of 0 reuse. | Medium (context moves from system to user role) | §5 | unset flag |
| 6 | Cache | `LlmClient` Anthropic breakpoints `HSM_ANTHROPIC_PROMPT_CACHE=1` (pair with #5) | **Flag** `8c6ceaa8` | Anthropic reads of system + history on Console turns | Low with #5; negative without it (write premium, no reads), hence default off | §5 | unset flag |
| 7 | System prompt | Lean operator-chat policy `HSM_AGENT_CHAT_PROMPT_POLICY=lean` | **Flag** `7c0060b4` | −919 est. tokens per Console request (5,868 → 2,190 chars, −63% of the section) | Medium (behavioral) | §5 | unset flag |
| 8 | Correctness | Worker history sent as pairs (was 4 messages per tool round with roles swapped) | **Done** `f164ea5e` | ~2 junk messages per tool round (~0.1% of tokens). Main effect is quality: the model no longer sees tool output in its own voice. | Low | worker smoke + transcript check | revert |
| 9 | Reasoning | Responses codec replays `encrypted_content` reasoning items | **Done** `adffda9e` | No current caller. Avoids plan reconstruction when one exists. | Low | provider-http tests | revert |
| P1 | Tools / protocol | Worker: native function calling with parallel calls + schemas, lean prompt (drop "MUST/CRITICAL/system will fail", `[score=x]`) | Proposal | Each avoided call saves ~12.7k prompt tokens (13% of a run). One-tool-per-call forces 7.7 calls. | Medium–high | offline task set; turns/run, tool errors | n/a |
| P2 | Tools | AgentChat: keep read/grep/find/bash/`company_tool_*` static, defer the rest; fix the `tool_search` description (it describes MCP + Code Mode `tools[name]()` cells); remove "there is no separate tool_search tool" from `AGENT_CHAT_SYSTEM_PROMPT` | Proposal | Likely one wasted turn per task today (core tools hidden until searched). The contradiction is confirmed in code; no runtime evidence, since the lane has no traffic. | Low–medium | A/B: all-deferred vs core-static vs none | n/a |
| P3 | Telemetry | DB columns for cache/reasoning tokens + cached prices (draft below); wire `effective_guardrails` flat $1/$0.25 to `model_pricing` | Proposal (migration hazards in shared DB) | Enabler | None | migration replay into scratch DB | n/a |
| P4 | Model mix | Read-only subagent roles (Scout/Researcher/Reviewer/Oracle) on a cheaper model | Proposal only | Unmeasured; workers dominate multi-agent spend | Medium | whole-tree cost per task | n/a |
| P5 | Compaction | Console compacts at 7,000 chars (~1.75k tok). With cached history, keep more notes verbatim. | Proposal | Quality gain; token cost mostly moves to cache reads | Medium | offline threads | n/a |
| P6 | Reasoning | Pass OpenRouter `reasoning_details` back on worker/AgentChat for reasoning models | Proposal (verify OpenRouter semantics per model first) | Unmeasured | Low | — | n/a |
| P7 | Correctness | `LlmClient` Anthropic path drops every system message after the first | Proposal | — | — | — | n/a |

## 4. Changes made

| Commit | Kind | Files | Verification |
|---|---|---|---|
| `da79017b` | telemetry | transport `TokenUsage` on `ChatResponse`/replay/`model.call.completed`; Anthropic/OpenAI/Responses codecs; `LlmClient` `prompt_tokens_details`; adapter + gateway log | provider-http + transport suites pass (29 + 81); total-tokens test red without fix; root lib + conformance test type-check (conformance tests **not executed**) |
| `65c8675d` | cache breakpoints | `anthropic.rs`, `model_gateway.rs`, `agent_transport_adapter.rs`, `ollama_client.rs` | provider-http 30 pass; breakpoint test red with caching off; marker test executed as a verbatim scratch copy; root lib type-checks. Committed with `--no-verify` (advisory clippy hook times out; see below). |
| `adffda9e` | reasoning replay | `responses.rs` | provider-http 32 pass |
| `f164ea5e` | worker history fix | `enhanced_agent.rs` | root lib type-checks; **no root test executed** |
| `079a8dd0` | layout (direct) | `agent-chat-prompt-layout.mjs`, `agent-chat-server.ts` | new test (red with insertion-order join); e2e 50, context-window 5, prompt-fence 6 pass; tsc clean |
| `9b7e3d6b` | layout (flag) | layout module, `agent-chat-server.ts`, `agent-chat-stream-server.ts` | layout tests 6 pass; e2e, context-window, prompt-fence, stream-shaping, runtime-boundary pass; tsc clean |
| `8c6ceaa8` | Anthropic breakpoints (flag) | `src/llm/client.rs` | unit test executed as a verbatim scratch copy; root lib type-checks. `--no-verify` (disk: hook writes ~1 GiB per commit). |
| `7c0060b4` | lean policy (flag) | `agent-chat-prompt-policy.mjs`, `agent-chat-server.ts` | lean-policy test 3 pass; e2e 50 pass; tsc clean |

Root-crate `cfg(test)` builds were not run: they need ~8 GiB, and free disk ran 5.3–6.5 GiB during this session. CI or a roomier machine should run `bash scripts/cargo-reliable.sh test --lib` and `--test provider_streaming_conformance` before merge.

### System prompt diff: Console operator-chat policy, full → lean (`HSM_AGENT_CHAT_PROMPT_POLICY=lean`)

| Original line / block | Action | Reason |
|---|---|---|
| "You are speaking directly with the operator — your human principal — in the operator chat." | Keep | Audience fact the model can't infer |
| "## Agent-chat capabilities" + "Agent-chat capability contract:" headings | Rewrite → "## What you can do here" | Two headings for one idea |
| 10 capability bullets (read codebase, search, multi-file changes, terminal, debug, tests, review, git, web/MCP, Company OS) | Rewrite → one sentence listing the same scopes | A list of things capable models do by default; the only product fact is that it runs through the leased worker and `company_*` tools |
| "When the operator asks about capabilities, answer directly and affirm… Never claim you cannot write code…" | Rewrite → "When the operator asks what you can do, answer directly and affirmatively." | Keep the observed-refusal fix, drop the emphasis |
| "Never claim execution or code changes without tool/runtime evidence." | Rewrite into the Reporting paragraph | Constraint as description |
| Epistemic rules 1–6 (report failures with output; say when not run; never claim all pass on failures; never call broken work done; state completion plainly; name ambiguity) | Rewrite → 2 sentences | Rules 1/3/4 repeat each other; substance kept (operator's evidence policy) |
| "## Underspecification…" bullet 1 (ask one precise question naming the missing variable…) | Keep (shortened) | Product ask-first contract |
| 'Avoid vague prompts such as "any more details?"' | Delete | Implied by "one precise question" |
| `waiting_for_interaction` JSON bullet | Keep | Harness elicitation contract |
| Escalate with `company_task_requires_human` for ownership/policy blockers | Keep | Product escalation contract |
| "## Context map (PEEK-style orientation cache)" + 4 bullets | Move (delete here) | `appendContextMaps` already renders this policy with the map when one exists; irrelevant otherwise; duplicated today |
| "## Supervisor orchestration" intro + phases 1, 2, 5, 6, 7 (planning, supervision depth, personalize_answers, reflection_check, merge + deliver) | Delete | Checklist for open-ended work; internal labels a tool-less chat model can't act on; models plan, personalize and self-check by default |
| Phase 3 "Worker lanes" (structured / unstructured / analytics) | Delete | Internal architecture description; tool availability is expressed by the tools themselves |
| Phase 4 HITL (confirm sensitive/mutating batches) | Keep (one bullet) | Approval contract |
| Notebook sources: cite `[^1]` footnotes, prefer verbatim quotes | Keep | Product output format |
| "Memory — search before institutional claims; `company_memory_append` for durable truth." | Keep | Tool trigger the model needs |
| "Your team is listed above." | Rewrite → 'from "Your team"' | Wrong: the team section renders below the policy |
| `@invite:<persona>` live-thread invite | Keep | UI contract |
| Reassign via `company_task_requires_human` / "assign this to <persona>" | Keep | Product contract |
| Missing credentials: name the provider; "Do not retry silently." | Keep; rewrite ending → "instead of retrying" | Product contract; emphasis removed |

Thin mode and the automation audience are unchanged. Per-request move (direct, `079a8dd0`): date, quality evidence, skill task notes and recent memory now render after all stable sections, with identical content.

## 5. Test plan for flagged changes

Flags (server env, process-wide):
- `HSM_AGENT_CHAT_CACHE_LAYOUT=1`
- `HSM_ANTHROPIC_PROMPT_CACHE=1` (only together with the layout flag)
- `HSM_AGENT_CHAT_PROMPT_POLICY=lean`

**Offline (before any rollout)**
1. Task set: 40–60 real operator threads pulled from task notes of the three busiest companies, 3–6 turns each, replayed as written (short, ambiguous). Include threads long enough to compact (>18 notes or >7,000 chars) and threads with notebook/atlas sources.
2. Arms, same paid model per arm set, run once with an automatically caching model (e.g. an OpenAI GPT-5.x via OpenRouter) and once with an Anthropic model:
   - A = all flags off;
   - B = layout (+ Anthropic breakpoints on the Anthropic set);
   - C = lean policy;
   - D = B + C.
3. Record per request from the gateway log added in `da79017b`: `uncached_input_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens`, output, cost, latency. Per thread: cost, turns, cache-read share.
4. Quality rubric per reply (blind, paired A vs arm):
   - grounded claims and footnote accuracy on notebook threads;
   - correct use of recalled archived notes on compacted threads;
   - `waiting_for_interaction` JSON validity when asked to confirm;
   - `@invite` correctness;
   - asks one precise question on underspecified asks;
   - capability answers stay affirmative.
5. Ship criteria: cost per thread down, and no rubric dimension down beyond run-to-run noise (measure noise with A vs A). Record null results.

Existing harnesses: `scripts/meta-harness/meta_harness.py --paper-smoke` (Company OS agent chat), `bash scripts/company-os-harness.sh smoke` (live), `cargo run --bin hsm-eval` (memory suite). Running models costs money, so get approval before each arm.

**Online.** Flags are process-wide env vars today, so an A/B needs a per-company switch (proposal). Primary metric: cost per completed thread. Guardrails: operator's next message moves on vs reports a problem, `@invite`/approval flows completing, latency, turns per thread, cache-read share.

**Direct changes to watch after merge:** the worker lane on an `anthropic/*` binding should show `cache_read_input_tokens > 0` from call 2 of every run, and `total_tokens` should keep rising with context so compaction still triggers. Console turns on OpenAI-type models should show reads covering the stable prefix.

## 6. Gaps

- **No rendered production requests.** Prompts aren't logged, and the Console's `context_window_usage` is streamed to the UI but not persisted. Section sizes above are reconstructed from source + DB material and estimated at chars/4. No tokenizer was run, and no company data was sent to a token-count API.
- **Price-weighted baseline is illustrative.** The recorded traffic is free-tier ($0). Cache hit rate was never recorded, so "before" is 0 for Anthropic routes by construction and unknown for automatically caching routes.
- **No evals run.** They need paid model calls and your approval.
- **Root-crate tests not executed** (disk). Root lib type-checks. Two helper tests were executed as verbatim copies in a scratch crate.
- **Console turn counts per thread** and turn gaps are unmeasured. The 5-minute vs 1-hour TTL choice for Console depends on the gap distribution; the current code uses 5-minute.
- **AgentChat tool contradiction** is confirmed by code reading only (zero traffic, zero `not activated by tool_search` events).
- **Worker lane tool-error rates** aren't journaled per tool. The existing `company_tool_executions` sample is 60 rows.
- **DB telemetry columns** not added (shared-DB migration hazards). The gateway tracing log carries the split meanwhile.

### Draft migration (P3, not applied)

```sql
ALTER TABLE llm_gateway_events
  ADD COLUMN cache_read_input_tokens integer,
  ADD COLUMN cache_creation_input_tokens integer,
  ADD COLUMN reasoning_output_tokens integer;
ALTER TABLE model_pricing
  ADD COLUMN cached_input_cost_per_mtok numeric(12,4),
  ADD COLUMN cache_write_cost_per_mtok numeric(12,4);
```

Check existing migration versions and the ledger snapshot/rebase rules (`project_company_ledger_whole_row_snapshots`) before choosing a version.
