# Coding loop comparison: `oc persist` and roboomp

Run on 2026-12-22. **Choice: keep `oc persist`.** Neither agent solved clearly more tasks, and the
fixed `oc persist` took well under half the time and cost of roboomp.

| Agent                        | Hidden tests passed | Finished by itself | Finished but failed | Median time | Median cost |
| ---------------------------- | ------------------- | ------------------ | ------------------- | ----------- | ----------- |
| roboomp                      | 6/12                | 12/12              | 6                   | 193 s       | $0.0144     |
| `oc persist`, as found       | 7/12                | 3/12               | 0                   | 149 s       | $0.0095     |
| `oc persist`, to-do fix only | 8/12                | 6/12               | 2                   | 111 s       | $0.0069     |
| `oc persist`, both fixes     | 7/12                | 11/12              | 5                   | 76 s        | $0.0052     |

Raw records: `results` (first two rows), `results-persist-todo-fix`, `results-persist-fixed`.
Costs are omp's list-price estimates. The runs used a free Codex plan and were not billed.

- Pass counts from 6 to 8 out of 12 are within chance. They do not show that one agent, or either fix,
  solves more tasks.
- Finishing is not being right: about half of the finished runs of roboomp and the fixed `oc persist`
  failed the hidden tests. Review what either one delivers.
- Both agents failed `job-graph` every time.

**The two fixes** are in `scripts/persist/extension.ts` of the separate `optchat` checkout, which was not
committed there when this was written. Ticking off a to-do item cancelled a passed check. A command
that ended after the check also cancelled it, which is right, but the agent was told to rerun a
failed check instead of the final one. It then repeated "done" until the round limit. One of the
12 runs with both fixes still ended at that limit; its session was not kept, so the reason is unknown.

```bash
python3 bench/agent-loops/run.py --out bench/agent-loops/results
```

Run it again to continue after a stop: finished runs are kept. `--report DIR` rebuilds the table.

## Our own agent and plain Claude Code

Run on 2026-12-23 with Claude Haiku on a Claude subscription, six runs of each task. Not comparable
with the table above, which used another model.

| Agent                        | Hidden tests passed | Finished but failed | Median time | Median cost | Records                              |
| ---------------------------- | ------------------- | ------------------- | ----------- | ----------- | ------------------------------------ |
| `tools/agent`                | 29/36               | 7                   | 28 s        | $0.0057     | `results-claude-haiku`               |
| Claude Code alone            | 25/36               | 11                  | 29 s        | $0.0089     | `results-claude-haiku`               |
| `tools/agent`, earlier rules | 17/36               | 19                  | 15 s        | $0.0028     | `results-claude-before`, `-before-2` |

With Claude Sonnet, two runs of each task (`results-claude-sonnet`): both passed 12/12. `tools/agent`
took 18 s and $0.0466 (medians), Claude Code alone 19 s and $0.0965.

The earlier agent trusted a check that already passed. It is now told to reproduce the problem first
and to try the neighbouring cases before it stops. `job-graph` (2/6) and `invoice-split` (3/6) remain
its weak spots on Haiku.

```bash
python3 bench/agent-loops/run.py --out DIR --agents code-agent,claude --model haiku
```

### Ten tasks, and two changes that did not help

Four tasks were added later on 2026-12-23 (`retry-call`, `route-match`, `stock-ledger`, `text-wrap`),
written before any agent ran on them. `tools/agent` with Haiku:

| Variant                                        | New tasks | All ten | Median cost | Records                          |
| ---------------------------------------------- | --------- | ------- | ----------- | -------------------------------- |
| as it is                                       | 18/24     | 48/60   | $0.0052     | `results-ten-tasks`              |
| told to test each promise in the documentation | 22/24     | 50/60   | $0.0063     | `results-ten-tasks-promise-rule` |
| sent back once to review its work              | 11/12     | not run | $0.0148     | `results-new-tasks-review-round` |

Neither was kept. 50 against 48 is chance, and `invoice-split` fell from 5/6 to 1/6 with the new rule.
After 12 runs each the rule led 12 to 10, so do not judge a rule on fewer than about 60 runs. The review
round nearly tripled the cost for no visible gain.

Sonnet passed the new tasks 12/12 at $0.0441 (`results-new-tasks-sonnet`). The model matters more than
the wording of the rules.

## All four on one model

Run on 2026-12-23: the same six tasks, three times each, all through the same omp login on
`openai-codex/gpt-6-luna` with thinking `high`. `omp` is plain omp, with nothing around it.
`code-agent` is ours in Blood (`tools/agent`): omp only carries the conversation there, and the
tools, rules, checks and sandbox are ours.

| Agent      | Hidden tests passed | Said done but failed | Median time | Median cost | Total cost |
| ---------- | ------------------- | -------------------- | ----------- | ----------- | ---------- |
| omp        | 13/18               | 5                    | 70 s        | $0.0051     | $0.0961    |
| code-agent | 11/18               | 7                    | 67 s        | $0.0024     | $0.0461    |
| persist    | 10/18               | 8                    | 73 s        | $0.0053     | $0.0992    |
| roboomp    | 10/18               | 8                    | 189 s       | $0.0139     | $0.2636    |

| Task            | omp | code-agent | persist | roboomp |
| --------------- | --- | ---------- | ------- | ------- |
| csv-import      | 3/3 | 3/3        | 3/3     | 3/3     |
| invoice-split   | 1/3 | 0/3        | 0/3     | 0/3     |
| job-graph       | 0/3 | 0/3        | 0/3     | 0/3     |
| monthly-billing | 3/3 | 3/3        | 2/3     | 3/3     |
| session-cache   | 3/3 | 2/3        | 2/3     | 1/3     |
| version-range   | 3/3 | 3/3        | 3/3     | 3/3     |

- 10 to 13 out of 18 is within chance. No agent was shown to solve more tasks than another, and
  nothing here says that code-agent is better than plain omp.
- code-agent cost about half as much as omp and persist, and roboomp nearly three times as much as
  omp. code-agent sends much less text to the model with each request.
- Its rules were adjusted earlier on these same six tasks, which favours it.
- Other work ran on the computer at the same time, so only large differences in time mean anything.

```bash
python3 bench/agent-loops/run.py --out DIR --agents persist,roboomp,omp,code-agent --repeats 3
```

## What is compared

Ten small bug reports (the first tables use six of them), each with a repository, the tests its author would have, hidden tests and a
known fix. Six are Python and four are JavaScript.
They were written before the agents saw them. `run.py --verify` proves that every hidden test
suite fails before the known fix and passes after it.

Both agents get the same omp, model (`openai-codex/gpt-6-luna`), thinking level (`high`), report,
visible check, 10 minutes and $0.25 for each run. A full comparison is 24 runs and stops at $3.00.
Each record lists the omp login it used.
Pass or fail comes from the hidden tests, never from what the agent says. roboomp is scored on the
branch it pushed, because a pull request is what it delivers.

## How roboomp runs here

`roboomp_task.py` calls roboomp's own triage job, with its real prompts, tools, worktree and gates.
Only the GitHub API is simulated, so no bot account is needed. Calls the simulation does not answer
are listed in each record. Two settings differ from a plain install:

- omp uses your normal login. roboomp gives it an empty data folder otherwise.
- The omp sandbox extension may also write to roboomp's Git folder for that run. Without this,
  `git commit` fails, because roboomp keeps Git data outside the checkout. Using roboomp on this
  computer for real would need the same change.

Setup: `git clone https://github.com/stencil-hq/roboomp` (tested at `d06e2b0f`), install it and
`omp-rpc` from the omp `v19.8.6` tag into a Python 3.12 environment, and set `ROBOOMP_PYTHON`.

## Limits

- Small tasks in new repositories. This says little about work in a large codebase.
- Two runs of each task show large differences only, with one small model.
- The `oc persist` fixes were made after seeing the first results. Only `oc persist` was changed and run again.
- roboomp also sorts reports, looks for duplicates and answers questions. That is not scored.
- The answers are on the same disk. A run whose session mentions them is not counted as passed.

`python3 bench/agent-loops/test_run.py` runs the four real agents with a scripted model on this
computer. It is free, and shows that a correct fix is delivered and scored, a wrong one is caught,
and an account refusal is not counted against an agent.

## A small model on a sandbox's CPUs

Run on 2026-12-23 on E2B: `tools/agent` with `qwen3:8b` in Ollama, 8 CPUs and 8 GB per run, a
40-minute limit. **Not useful:** 0 of 19 runs passed the hidden tests (a twentieth gave no result),
and most ran to the time limit. The model writes about 4.5 tokens a second there.
`qwen2.5-coder:7b` writes its tool calls as plain text, so it did no work at all.

It did show a fault in our agent: when the check passed from the start, a run that changed nothing
still ended as done. Such a run is now sent back once and then fails. All 6 runs that changed
nothing were reported as not done.

```bash
python3 bench/agent-loops/run.py --out DIR --agents code-agent --model qwen3:8b --url http://127.0.0.1:11434/v1 --minutes 40
```
