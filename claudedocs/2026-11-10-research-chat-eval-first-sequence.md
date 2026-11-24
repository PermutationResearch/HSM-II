# Research chat: the seven changes in eval-first order (draft, 2026-11-10)

Draft only. No code changed. It reorders the seven harness changes so that every change after the first is judged
against a stored, repeated baseline, rather than shipped on reasoning alone.

Sources: the seven changes as summarized in a pasted note (the original list is not in the repository); the code on
`feat/market-desk-research-chat` at `ba4a7d996`; the 25-chat Haiku run
(`claudedocs/2026-11-10-research-chat-haiku-25-chats.md`). The pasted note attributes eval-first, ablation and
version-pinning positions to one engineer's public posts. Those links were not opened here, so this draft leans only on
the ordering argument, not on the attribution.

## Where each change stands

| #   | Change                                                | State at `ba4a7d996`                                                                                                                                                                                                     |
| --- | ----------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 7   | Pin the harness version                               | Done in `f5dbc8bd6`: a SHA-256 over the package's runtime files, the git head and a dirty flag, stored with every turn trace and every routing-eval report                                                               |
| 2   | Stable prompt order                                   | Shipped in `ba4a7d996`: instructions and tool map are marked frozen and go first (Claude: as the system prompt with dynamic sections excluded). Not measured on the routing suite; the baseline run hit a provider limit |
| 3   | `cache_control`                                       | Not settable through the CLI providers. Cache reads and writes are logged per call since `d8c990eff`                                                                                                                     |
| 4   | Move the 18 "Use <tool>" directives out of the prompt | Open. 18 distinct `Use <name>` phrases in `core/local-research-agent.mjs`                                                                                                                                                |
| 5   | Repair only the failing sentence                      | Repair already runs one low-effort call per failing sentence (`8478e67eb`). What is missing is evidence that repair pays for itself                                                                                      |
| 6   | Separate Trenches / Pinechart / THELMA scorecards     | Open                                                                                                                                                                                                                     |
| 1   | Charts by `evidence_id`                               | Open                                                                                                                                                                                                                     |

The eval also gained `--repeat N` and per-case token counts in `f5dbc8bd6`. So the instruments exist. What is missing
is a stored baseline taken with them.

## Before figures already on disk

From the Haiku run (code before `ba4a7d996`; per-call records, 143 calls):

- **Step calls (71):** median 20,165 input tokens, of which 3,704 were cache reads and 16,315 cache writes. That
  3,704 matches the CLI's own system prompt alone: every step wrote its instructions and tool map again.
- **Across the run:** 2.12M input tokens, 0.60M of them cache reads (28%).
- **Repairs (61 calls, in 19 of 25 chats):** 496k input tokens, 23% of all input. 13 of 25 answers still shipped
  partial.

These give change 2 something to beat: a step 0 cache read well above 3.7k. The commit message reports 11,722 in an
isolated probe. Change 5 gets a cost figure to weigh against.

## Proposed sequence

**1. Take the baseline.**

- Run the full 75-case routing eval with `--repeat 3` (5 if provider limits allow) on the parent of `ba4a7d996`.
  Record per-case accuracy, the spread, and input tokens per correctly routed case.
- No full 75-case run has ever been recorded. Earlier single runs varied by several points (one run at 0.482, cause
  unknown). So a difference smaller than the measured spread counts as "within noise" and is not a result.
- Cost: about 225 to 375 routed cases per provider.

**2. Judge change 2, already shipped, against that baseline.**

- Same suite and repeats at `ba4a7d996`. The code fingerprint tells the two runs apart.
- Pass condition: accuracy within noise, and a step 0 cache read far above 3,704.
- If accuracy drops, the reorder is the first suspect. Revert it rather than tune around it.

**3. Answer-correctness grade before any answer-side change.**

- The routing eval scores tool choice, not answers. Changes 5 and 1 act on answers, so they need a grade the routing
  eval cannot give.
- `GOLDEN_TASKS` is empty and only the owner writes rubrics. This step is the owner's, or it is skipped and the
  answer-side steps below stay unproven.
- A small fixed set would do: the 25 Haiku questions with owner pass/fail per answer.

**4. Ablate repair (change 5, reframed).**

- Compare three arms on the step 3 set: repair as today, no repair (failing sentences removed or marked), and one
  whole-answer re-prompt.
- Score correctness per input token. Only if repair wins is narrowing its scope worth doing.
- The Haiku run says it is not free: 23% of input, and half the answers still partial afterwards.

**5. Ablate change 4.**

- Move the 18 directives into tool descriptions or the loaded group's text. Run the routing suite with the same
  repeats.
- Keep the change only if accuracy holds within noise and input tokens drop.
- The same run should cover the map-path loader call, which spent 11 of the Haiku run's 14 repeated-step calls.
  Today's map text asks for `load_tools` first, so the tool list changes mid-turn. That is the same prefix mutation
  change 2 addresses, and change 2 does not reach it.

**6. Change 3, only if the provider changes.**

- With CLI providers the lever is the prefix order (step 2), not markers.
- `cache_control` becomes real only with the HTTP API (review section 9, item 5). Decide that from step 2's cache
  figures, not before.

**7. Changes 1 and 6 last.** Both need their own evals, and neither has one yet.

- **Change 1 (charts by `evidence_id`)** needs a check that a chart shows the right series. Today the visible card
  faults are which card attaches and how big it is (the off-topic Polymarket card, the 3,327 px trade.xyz card), not
  rows retyped into context. That fault has not been measured.
- **Change 6** needs pinned, point-in-time cases per source. Those rules (no look-ahead, provenance, units) are ours
  to define; the pasted note found nothing to cite on them.

## Open points

- **Run 1 is blocked on provider limits**, not code. The Codex baseline was cut short today.
- **Order of steps 2 and 3:** step 2 is cheap and its change is already live, so it goes first. Step 3 waits on the
  owner.
- **The lab-harness alternative:** the note suggests using the lab's harness or SDK instead of a custom
  `load_tools` / `visualize_data` flow. That is a larger decision than any single step here. It belongs after step 2
  shows how far prefix ordering alone gets.

## Step 1 and 2, first attempt (2026-11-10, 02:28 to 02:50)

- **Setup:** codex2, all 75 cases, alternating arms one run at a time from pinned detached checkouts. Base is
  `3e55e8e45`, new is `ba4a7d996`; each report names its commit with a clean tree, and both arms load the same 168
  host tools.
- **Outcome:** codex2 hit its usage limit during the fourth run, so 2 base runs and 1 new run finished. The default
  Codex account is limited until Nov 12, 15:36.

| Run    | Tool correct | Errors (limit or timeout) | Input tokens | Cached | Input per correct tool |
| ------ | ------------ | ------------------------- | ------------ | ------ | ---------------------- |
| base 1 | 70 of 75     | 0                         | 2.65M        | 27%    | 37.9k                  |
| new 1  | 64 of 74     | 1                         | 2.57M        | 49%    | 40.1k                  |
| base 2 | 65 of 67     | 8                         | 2.42M        | 62%    | 37.3k                  |

**Reading so far (ambiguous; one new run is not a spread):**

- **Accuracy may have dropped.** On the cases that finished, new scored 0.865 against 0.933 and 0.970 for base.
  - Four cases were right in both base runs and wrong in the new one: `trigger-record`, `chain-mvrvz`, `divergence`
    and `lending-compare`.
  - Base itself flipped on 5 cases between its two runs (`backtest`, `chain-sopr`, `chain-hodl`, `chain-search`,
    `quote-size`). So some of the gap may be noise.
- **The cache figure does not separate the arms.** Base's cached share went from 27% to 62% between its own two runs,
  so on Codex it depends on what ran just before, not only on prompt order. Input and output tokens per case barely
  moved (about 3% less input on new; output about 8.2k per run in all three).
- **Still needed:** two more new runs and one more base run. Either wait for codex2 to come back (7:26 AM), or use
  Claude, which shares this session's usage.

Reports: `~/.market-desk/evals/routing-codex2-2026-11-10T07-34-25-182Z.json` (base 1), `…07-42-39-083Z.json`
(new 1), `…07-48-29-125Z.json` (base 2).

## Step 1 and 2 on Claude Haiku, medium effort (2026-11-10, 02:55 to 03:27)

Setup:

- Same pinned checkouts and alternation as the Codex attempt, 3 full runs per arm, all 6 completed.
- Haiku was forced with a wrapper adding `--model claude-haiku-5-5 --effort medium`; the routing eval itself passes no
  effort.
- `lending-compare` errored in all 6 runs: Haiku picked the right tool (`compare_lending`) with more than the 4 chains
  its schema allows, and the eval counts the argument error as a miss. The 25-chat run showed the same Haiku habit. So
  every run scores at most 74 of 75.

| Arm              | Tool correct (3 runs) | Group correct | Input per run  | Cache reads | Cache writes   | Input per correct tool | Run time        |
| ---------------- | --------------------- | ------------- | -------------- | ----------- | -------------- | ---------------------- | --------------- |
| base `3e55e8e45` | 69, 69, 67            | 74, 74, 73    | 2.28M to 2.40M | 28 to 30%   | 1.65M to 1.68M | 33.0k to 35.8k         | 298, 321, 304 s |
| new `ba4a7d996`  | 67, 68, 68            | 72, 74, 74    | 2.74M to 2.90M | 80%         | 0.56M to 0.57M | 40.9k to 42.7k         | 339, 348, 323 s |

**Accuracy: within noise.**

- Tool accuracy averages 0.911 for base and 0.902 for new, under one case apart. The ranges overlap, and group
  accuracy is the same.
- Questions flip within an arm: new's first run missed 5 questions its other two runs got right.
- The Codex reading of a 7-point drop came from one run and did not repeat on Haiku.

**Caching: works as intended.** Cache reads per call rose from about 4.5k (the CLI's own prompt) to about 15.4k. Cache
writes per call fell from about 11.9k to about 3.9k.

**Raw input rose about 20% and runs were slower, for one cause.**

- 50 of 225 new case results had more than 24k input per model call, against 15 of 225 on base. Those cases carry
  about 1.04M extra tokens over three runs, against 0.32M on base.
- Captured CLI output (3 cases, 2 tries per arm) shows why. On new, Haiku sometimes emits a native `tool_use` for a
  research tool (`list_morpho_markets`) instead of the CLI's `StructuredOutput`. The CLI runs with no tools, so that
  call fails and the model answers again.
  - That costs one more API round trip: 3 CLI turns instead of 2, 29.4k input instead of 14.5k, and 5.2 s instead of
    about 2.5 s.
  - Base did not do this in its 6 samples.
- Likely trigger: tool names and the tool map now sit in the system prompt, where the model reads them as callable.
  Not verified beyond these samples.
- **Possible fixes, none made:**
  - a preamble line saying the reply goes only through the structured output;
  - or keep the map in the frozen prefix but out of the system prompt slot, then rerun this comparison.
- Despite this, effective input cost per call should still fall, since cache reads bill at about 0.1× and writes at
  about 1.25× base input. That is an estimate from published ratios, not a measured bill. The extra round trips cost
  time that caching does not win back on these runs.

**Verdict on change 2 (Haiku): keep it for accuracy and cache cost; fix the native-tool slip before calling it a
latency gain.** Not measured on the production model (Opus) or on Codex beyond one pair.

Reports (`~/.market-desk/evals/`): base `routing-claude-2026-11-10T08-00-16-538Z`, `…08-11-16-249Z`, `…08-22-08-024Z`;
new `…08-05-55-424Z`, `…08-17-04-122Z`, `…08-27-31-020Z`.

## Change 2 was reverted on Opus evidence (`b41b45324`, 03:16)

The other session ran the same comparison on the default Claude model (Opus 5), 3 runs per arm:

- tool accuracy fell from 0.933 to 0.947 before to 0.867 to 0.892 after, outside noise, so it reverted the change;
- it recorded a rule (`web/research/AGENTS.md`) to retry caching through the API's `cache_control`, keeping the
  instructions where they were.

So Haiku (within noise) and Opus (a drop) disagree. Per-case reading of its Opus reports:

- **Most new-arm misses chose no tool, usually in a single call:** `flow-pressure`, `calibration`, `chain-mvrvz`,
  `thalex-funding`, `activity`, `freeze`, `flow-watch`. In one run the model named `StructuredOutput`, the CLI's output
  tool, as its research tool (`backtest`).
- **Reading:** with the instructions in the system prompt, the stdin message ends with the bare question. Opus then
  sometimes answers it directly, or mixes up the CLI's output tool with the research tools.
- **The Haiku slip is the same confusion in another form:** a native `tool_use` for a research tool.
- **The doubled-call count does not carry over to Opus.** Base had more doubled-size calls than new there (38 to 46
  against 8 to 14 per run).

A candidate fix, not built: restate the reply rule as one line after the question in stdin, outside the cached prefix,
and rerun 3 Opus runs per arm. It re-applies the CLI system-prompt layout that the recorded rule steers away from, so
it waits on the owner's choice between it and the `cache_control` route.

## The tail line was tried and failed (owner chose it, 17:08 to 17:29 UTC)

Arm: `70fd60759` plus the code of `ba4a7d996` re-applied, plus one sentence sent last on Claude's stdin after the
question, outside the cached system prompt: request a listed tool in `tool_calls` by name; `StructuredOutput` is only how
you reply, never a research tool; otherwise answer in `content`. A test proved the sentence is last (red without it).
Full 75-case suite, Opus 5 (`claude-opus-5[1m]`), CLI 2.1.220, concurrency 2, same case set and critic.

| arm              | runs | tool accuracy              | input per correct route |
| ---------------- | ---- | -------------------------- | ----------------------- |
| base `70fd60759` | 4    | 0.947, 0.947, 0.947, 0.947 | 44,562 to 47,111        |
| prefix + tail    | 3    | 0.907, 0.880, 0.893        | 36,636 to 39,675        |

`--compare` verdict: accuracy and input per correct both differ beyond run-to-run range. The 15:10 base run (1.0) used
a different case set and is excluded; the 17:21 base run came from another session, interleaved with this arm.

Misses: base 16 over 4 runs (4 per run), tail 24 over 3 runs (8 per run).

- **No tool chosen: 12 of the tail arm's 24 misses** (`chain-hodl` 3/3, `recall`, `improve`, `freeze`, `health`,
  `calibration`, `chain-sopr`, `chain-mvrvz`). Base had 1. The restated rule did not stop Opus answering directly.
- **A new wrong tool:** `rule-search` chose `series_label_stats` in 3 of 3 tail runs; base missed it once, with
  `list_data_catalog`.
- The other base misses (`recall` to `asset_memory`, `improve` to `policy_versions`, `quote-size` to `metric_quote`)
  appear in both arms.

**Verdict: discard.** Moving the instructions into the CLI system prompt costs Opus routing accuracy whether or not the
rule is restated after the question; the cost saving (about 17% input per correct route) does not pay for it. Nothing
was committed. Patch kept at
`/private/tmp/claude-501/-Users-cno-hyper-stigmergic-morphogenesisII/56bbc47b-e58c-4944-b850-50f383b3875b/scratchpad/tail/frozen-prefix-tail.patch`.
The remaining caching route is the one the package rule names: the API's `cache_control`, instructions where they were.

Reports (`~/.market-desk/evals/`): base `routing-claude-2026-11-10T15-26-38-260Z`, `…15-42-53-968Z`,
`…15-59-21-929Z`, `…17-21-36-536Z`; tail `…17-15-33-636Z`, `…17-22-20-670Z`, `…17-29-12-818Z`.

## Change 8 (tool guidance on the tool) is preserved but unproven (2026-11-10, 18:30 UTC)

The arm is `e2535772f` ("tool guidance rides on its tool; always-on instructions keep the rules"), now on the pushed
branch `research/tool-guidance-unproven`. Base is `70fd60759`.

| arm              | usable runs                              | tool accuracy | input per correct route |
| ---------------- | ---------------------------------------- | ------------- | ----------------------- |
| base `70fd60759` | 1 full (plus 30 of 75 cases in a second) | 0.947         | 46,665                  |
| arm `e2535772f`  | 1 full                                   | 0.973         | 35,529                  |

One pair is not evidence: repeats on unchanged code moved accuracy by up to 2.7 points today (see the tables above).
The remaining runs are blocked on provider quota, not code. The Claude subscription answers "Claude request failed;
check Claude login status" (5-hour limit, resets 15:00 America/Toronto), and both Codex accounts are limited until
2026-11-12 15:36.

To finish, from checkouts at each commit, with the same suite and critic:
`node web/market-desk/scripts/research/routing-eval.mjs claude --repeat 3` for `70fd60759` and for `e2535772f`.
Land only if accuracy stays inside the measured spread and input per correct route stays lower. Nothing unproven is
live: the frozen-prefix commit `ba4a7d996` is reverted by `b41b45324` on `feat/market-desk-research-chat`.
