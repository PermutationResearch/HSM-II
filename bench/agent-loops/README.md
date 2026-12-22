# Coding loop comparison: `oc persist` and roboomp

Status on 2026-12-22: **ready, not run.** The DeepSeek account answers
`402 Insufficient Balance`, so there are no results and no choice yet.
`scripts/agent-stack.sh` keeps using `oc persist` until there are.

```bash
python3 bench/agent-loops/run.py --out bench/agent-loops/results
```

Run it again to continue after a stop: finished runs are kept. `--report DIR` rebuilds the table.

## What is compared

Six small bug reports, each with a repository, the tests its author would have, hidden tests and a
known fix. Four are Python and two are JavaScript.
They were written before either agent saw them. `run.py --verify` proves that every hidden test
suite fails before the known fix and passes after it.

Both agents get the same omp, model (`deepseek/deepseek-flash`), thinking level (`high`), report,
visible check, 10 minutes and $0.25 for each run. A full comparison is 24 runs and stops at $3.00.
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
- Two runs of each task show large differences only.
- roboomp also sorts reports, looks for duplicates and answers questions. That is not scored.
- The answers are on the same disk. A run whose session mentions them is not counted as passed.

`python3 bench/agent-loops/test_run.py` runs both real agents with a scripted model on this
computer. It is free, and shows that a correct fix is delivered and scored, a wrong one is caught,
and an account refusal is not counted against an agent.
