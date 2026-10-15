# Token efficiency: a three-person debate on what to build (2026-09-24)

Three fictional reviewers debated how to implement three ideas taken from a coding-agent changelog: fold the read tools, cut the base prompt, and count tokens offline. They argued over three rounds, grounded in verified papers and in this branch's measured baseline. A moderator checked code claims between rounds.

- **Ren** researches how agents use tools (SWE-agent, CodeAct, mini-SWE-agent, Complexity Trap, ACON).
- **Okafor** is a governance and security architect (CaMeL, Progent, Design Patterns, ActPlane).
- **Lind** is an inference economist (Manus, Don't Break the Cache, tokenizer research).

Inputs: `harness-token-efficiency-2026-09-24-baseline.md`, `token-calibration-2026-09-24.md`, `literature-verification-2026-09-24.md`, and three new research passes. Every 2026 citation used below was re-opened at its primary page and confirmed.

## Verdict

The debate replaced the original ranking. None of the three original ideas is the top priority.

**The top priority is a context budget for the worker's tool loop, which today has none.** `process_with_hermes` (`src/personal/enhanced_agent.rs:2560`) is bounded only by `HSM_HERMES_MAX_TURNS`, so history grows until the provider rejects it. The gateway's history limit (`model_gateway.rs:196`) is reached only from the non-tool path (`process_with_skills`, `:4284`). This matches the error tail: calls over 60k tokens carry 32.1% of prompt tokens, and runs with a result over 100k tokens ended in error 53.1% of the time, against 26.8% for runs whose results all stayed small.

What happened to the original three:

| Original idea | Outcome |
|---|---|
| 1. Fold the read tools into one `read` | **Deferred.** It saves about 170 tokens per call (two of 24 descriptions at ~85 tokens each), about 1% of a task. Its real claim is better tool selection, which nobody can measure yet because `tool_end` has no success flag. The token problem is result *shape*, not tool names. `grep` is 52% of resent history. |
| 2. Cut the base prompt | **Mostly void for the worker.** The lean and cache flags reach only the Console lane. The task message appears once per call, as a stateless API requires; nothing is duplicated. The worker's prefix is already stable and append-only, so the only open question is whether Nemotron's provider caches at all. A probe of five calls or fewer settles it. |
| 3. Count tokens offline | **Shrunk.** Each worker call already returns exact `prompt_tokens` (`src/ollama_client.rs:761`). A guard needs an estimate only for the newest tool result. An online-recalibrated ratio beats a bundled tokenizer. |

## Build order

The debaters signed three different orders. This reconciles them; where they disagree, the moderator's call is marked.

### 0. Fix before merging this branch (found during synthesis)

`offload_large_tool_output` writes to `<workspace root>/.hsm-tool-results/` (`enhanced_agent.rs:355`). That directory is not excluded by `grep_internal` (`src/tools/shell_tools.rs:512`, secret directories only) or by `list_directory`, and it is not in `.gitignore`.
- **Effect:** a later `grep -r` over the workspace matches inside earlier spilled grep dumps and reinflates the results the offload was meant to remove. The spill files can also be committed by accident.
- **Fix:** add `--exclude-dir=.hsm-tool-results` and skip the directory in `list_directory` and `find`; add it to `.gitignore`.
- **Test:** spill a result, grep the workspace, and assert that no match comes from the spill directory. It must fail without the fix.

### 1. Success flag on `tool_end` (all three)

- Additive, with a fail-closed default of `unknown`, never `success`.
- It gates judging every later step, including the fold.
- **Test:** old records still parse, and new events carry the flag.
- **Metric:** coverage of new events. Lind's bar is at least 95%.

### 2. Budget guard in the worker tool loop (all three; reuse, not invent)

Give `process_with_hermes` an `hsm-agent-context` `ContextManager`. Before each `chat_turns` call, run `plan_microcompaction` and `apply_microcompaction` with the existing annotations: `canonical_tool_effect` tags every read-only tool `compaction="rerun"` (`src/tools/mod.rs:405–410`), which maps to `ToolCompaction::RERUNNABLE` (`:379`). That path is already live in the Console transport lane (`src/company_os/http_companies.rs:5446`).

- **Count:** the previous call's provider `prompt_tokens`, plus an estimate of the newest tool result only. `active_context_tokens` (`manager.rs:483`) already implements that pattern.
- **Budget shape (agreed):** `min(fraction of the context window, absolute working size)`. The owner does not want a fixed model, and the context-rot evidence says quality drops with length before any hard limit.
- **Budget values (open):** Lind proposes 30k / ~11%; Ren proposes 100k / 40%. See the disagreements below.
- **Action on overflow:** mask old re-runnable outputs to the existing stub, which gives call_id, tool, bytes, and "call the tool again". Summarize only if masking cannot close the gap. The per-result offload stays.
- **Okafor's invariants:**
  - Receipts are captured before masking and never edited.
  - The model is told what was removed.
  - Re-reading goes through an admitted tool call, never auto-reinjection.
  - The policy is set by the harness, never by content.
  - No ×4 conversion anywhere in the guard.
- **Engineering cost (moderator):** the worker's history is `Vec<ChatTurn>` pairs with tool output embedded as `"Tool 'x' returned: …"` user text. The manager expects `TranscriptItem` tool outputs with a call_id and tool name, so an adapter is the main piece of work.
- **Gap (moderator):** the window comes from the company guardrail contract (`effective_guardrails.rs:360`), not from the routed model. Routing across models needs a per-model window lookup.
- **Rollout (moderator):** run in shadow mode first and log "would mask N tokens" at each candidate threshold. Enforce behind a flag only after that.
- **Tests:**
  - A synthetic long loop masks before the provider rejects it.
  - `ToolStepRecord` and `governance_events` are unchanged by masking.
  - The stub text appears verbatim.
  - Masked content is recoverable through a normal re-read.
- **Metrics:** share of calls over 60k tokens (`llm_gateway_events`); error rate of runs with a large result, moving from 53.1% toward 26.8%.

### 3. One tail estimator, calibrated online, replacing ×4 everywhere

- **Estimator:** key it by tool name (Lind), seeded from the content-class calibration table (Ren): tool output 2.4–2.8 chars/token, harness prose 3.8–4.6. Update an EWMA from each call's realized delta: `prompt_tokens_now − prompt_tokens_prev − estimate`.
- **Where:** use the same function in `estimate.rs:27`, `context_tier.rs:122`, and `model_gateway.rs:196`.
- **Rule from hermes-agent #104462:** compaction decisions use provider usage for everything already sent, and the estimate only for the unsent tail.
- **French:** Romance languages cost ≈1.5–1.7 tokens per word against ≈1.2 for English (Tokenizer Tax, 2605.24718). Online recalibration absorbs this without a hand-tuned ratio.
- **Metric:** mean absolute error of the tail estimate against provider usage. Okafor's tiebreak is to never undercount.

### 4. Change the shape of `grep` and `list_directory` output; validate the argv of `grep` and `find`

- **Shape (Ren and Lind):**
  - `grep` defaults to files-with-matches plus per-file counts, with `offset`/`limit` pagination and a `context_lines` parameter.
  - `list_directory` gets pagination and a depth cap. It has none today (`system_tools.rs:415`).
  - Evidence: Anthropic's tool-writing guidance (built-in pagination, truncation, and response-format controls) and SWE-agent's windowed observations.
- **Security (Okafor):** both `grep` (`shell_tools.rs:509`) and `find` (`:640`) spawn system binaries. Their argv gets no checks, because `shell_effect::classify()` sees only raw bash text.
  - **Minimum control:** a fail-closed allowlist for flags and metacharacters, with an adversarial regression suite.
  - **Preferred target:** a native reimplementation. The `regex` and `walkdir` crates are already dependencies. Using ripgrep's `ignore` crate would also add `.gitignore` semantics; that is outside the dossier and unverified here.
- **Metrics:** per-tool mean and p99 result tokens from trace steps; success no worse than before, from step 1's flag.

### 5. Cache probe, then prefix work only if it pays

- **Probe:** send the same worker-shaped prefix up to five times on the Nemotron route and read `cached_tokens` (already parsed). It costs about $0 on the free route.
- **Decision:** if zero, drop caching for this route. If positive, move static wrapper text from the first user message into the system prompt and send an OpenRouter `session_id` for sticky routing.
- **Before trimming any of the 533 system-rule tokens:** audit which are safety rules (Okafor).
- **Moderator addition, either way:** a regression test that the worker's system prompt is byte-stable within a run. It is today; the test keeps it that way for any future route (Manus; Don't Break the Cache, 2601.06007).

### 6. Fold the read tools (deferred)

Revisit only when step 1 has volume. If revived:
- Fold only the native tools `{read, list_directory, search_files}` into one `read` with a mode. `grep` and `find` stay separate names permanently.
- Record `mode` at admission and on `tool_end`.
- Add the resolved-path regression test: symlink, `..` and case-folding inputs; the receipted path must equal the path opened. This is the pi-fff lesson.
- Success must be no more than 2 points worse, per mode.
- Power caveat (Lind): 69 historical `grep` calls cannot resolve a 2-point margin. `read` and `list_directory` can on organic traffic. Anything for `grep` needs an owner-approved paid eval.

### Console lane (separate)

The branch's Console flags (`HSM_AGENT_CHAT_PROMPT_POLICY=lean`, cache layout, Anthropic breakpoints) still need the root test run noted in the branch report. Their A/B should use paired, objective task metrics. LLM judges showed 33–41 point kappa deflation and position bias even when self-consistent (Reliability without Validity, 2606.19544).

## Open disagreements and the experiment that settles each

| Disagreement | Positions | Settling experiment |
|---|---|---|
| Budget values | Lind 30k / ~11% of window; Ren 100k / 40% | Shadow-mode logs at 30k / 60k / 100k, plus a length-only replay over `agent_run_trace_steps`. No request bodies were ever captured, so a replay shows firing rate and tokens reclaimed, not task success. |
| Estimator granularity | Lind per tool name; Ren per content class | Tail MAE of both on the same live calls, extended to French content and a second model. If they converge, keep the simpler table. |
| Fold at all | Ren and Okafor: yes, gated; Lind: defer, maybe never | Non-inferiority within 2 points per mode once step 1 has volume. |
| grep/find control | Allowlist now vs native reimplementation | Security review of the allowlist against the adversarial suite; native if the allowlist grows unmanageable. |

## Debate record

**Round 1: openings.**
- **Ren:** fold into a typed `read`; "stop resending" the 4.4k-token task message; a table of ratios by content type.
- **Okafor:** fold with the name `read` and golden tests; port the cache-layout discipline to the worker; wire the ratios into `model_gateway.rs:196`, which Okafor believed the worker used. Okafor also confirmed that offload keeps provenance: trace records are built from the full output before offload.
- **Lind:** task-message dedup first (~24% of tokens); estimator second; fold last, since "size problems, not naming problems".

**Moderator fact-check after round 1:**
- F1: the task text appears once per call, so "stop resending" is not buildable.
- F2: the worker's prefix is stable and append-only.
- F3: the tool loop has no budget.
- F4 and F5 were errors, corrected below.

**Round 2: answers and concessions.**
- **Ren:** retracted "stop resending". Put the budget guard first. Found that `grep` also spawns a binary, shrinking the safe fold set to three tools. Argued mask → summarize → offload as three complementary levers.
- **Okafor:** conceded that the fold is hygiene, not security. Admission events must record `mode`, and admission must use the same resolver the dispatcher then uses. Listed five masking invariants and called masking a governance improvement over unbounded growth into a hard rejection.
- **Lind:** conceded that the saving was void (nothing to dedupe) and switched the target metric from dollars to headroom. Narrowed the estimator to per tool name.

**Round 3: signed positions.**
- All three chose reusing `ContextManager` and `plan_microcompaction` over a new local clip. Ren dropped `clip_chat_pairs_to_token_budget` because of its ×4 conversion.
- Ren and Lind chose output shape over folding for `grep`.
- Okafor retracted "grep is native", added the argv allowlist, and downgraded the Codex-entitlement promotion because nobody had read that code.

## Low-value items: final verdicts

| Item | Verdict |
|---|---|
| Image, video, and transcription gateway | Keep low (unanimous). No demand yet. |
| Compressed skill descriptions | Keep low or drop. Already loaded on demand and bounded. |
| Apple Foundation Models | Drop (unanimous). An 8K window is smaller than one worker call. |
| Codex cyber-access entitlement | Keep low, flagged as an unverified control. Someone must read the request code before anyone claims it is safe or unsafe. |

## Corrections to earlier claims

Earlier advice in this session:
- It said folding would "put every read behind RTK" and also said to fold into a typed tool rather than bash. Those conflict: RTK rewrites only `bash` output.
- It said merging the branch would cut the worker's base prompt. The flags are Console-only.
- It said the ×4 estimate makes the worker compact late. The worker has no compaction at all.

Moderator notes during the debate:
- F4 said microcompaction clears nothing in production. Wrong: it is live in the Console transport lane through `ToolCompaction` annotations.
- F5 said `grep` is native Rust. Wrong: `grep_internal` spawns `grep` at `shell_tools.rs:509`. Ren caught this.

## Evidence used (all opened at primary pages)

- **Tools:** CodeAct 2402.01030; SWE-agent 2405.15793; mini-SWE-agent (repo, bash-only, >74% SWE-bench Verified); OpenHands 2407.16741; Anthropic "Writing effective tools for agents" (2025-09-11) and "Code execution with MCP" (2025-11-04); How Many Tools 2605.24660; ToolScope 2510.20036. Earlier: TSCG 2605.04107; Cursor 2026-09-23.
- **Observations:** Complexity Trap 2508.21433; ACON 2510.00615; Manus (2025-07-18).
- **Security:** CaMeL 2503.18813; Design Patterns 2506.08837; Progent 2504.11703; AgentDojo 2406.13352; ActPlane 2606.25189.
- **Caching and length:** Don't Break the Cache 2601.06007; Anthropic, OpenAI, and OpenRouter caching docs; RadixAttention 2312.07104; Prompt Cache 2311.04934; IFScale 2507.11538; NoLiMa 2502.05167; Chroma Context Rot (2025); Lost in the Middle 2307.03172; LLMLingua-2 2403.12968; Reliability without Validity 2606.19544.
- **Tokens:** Petrov et al. 2305.15425; Tokenizer Tax 2605.24718; Tokenization Is More Than Compression 2402.18376; Anthropic token-counting docs (free, separate rate limit, ~30% more tokens on Claude 4.7+); hermes-agent issue #104462.

Known evidence gaps: no verified study of tool-selection success at 20–30 tools; no ablation of agent system-prompt length against task success; no study of calibrating a bytes-per-token heuristic online.

## What was not done

- No code was changed.
- No tests, builds, cache probes, or evals ran.
- All numbers come from the existing baseline and calibration reports, or from the cited sources.
- The debaters ran read-only.
- Step 0 is a code-reading finding and has not been reproduced at runtime.
