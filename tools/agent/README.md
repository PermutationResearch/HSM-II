# agent

Does one coding task in a private copy of a folder, checks the result itself,
and leaves a diff for you to review.

    agent run --check "npm test" "Fix the date parser"

It needs [`checkout`](../checkout) and [`code-index`](../code-index) on the
`PATH`. It takes the place of `scripts/agent-stack.sh`, `oc persist` and our omp
extensions for this kind of work.

    blood build -o agent

## How it works

1. Opens a checkout of the folder.
2. Runs the check once, so that the model starts from what fails now. If it
   passes already, says so: such a check cannot show that the task is done.
3. Gives a model the task and seven tools: `bash`, `read`, `edit`, `write`,
   `code_search`, `code_grep` and `papercut`.
4. When the model stops, runs the check. If it fails, the model gets the output
   and goes on. The run ends when the check passes, when the money or the time
   is spent, or when a round changes nothing.
5. Prints the diff and the commands to apply or discard it.

A run that stopped early, say at a usage limit, goes on in the same checkout
with `agent resume NAME`. `--engine`, `--model` and
`--url` go on with another model, which is told the whole task.

In a Tern tab the run shows on the tab while it works, and lands in Tern's
inbox when it is done or has stopped.

## Measured

With Haiku on 2026-12-23, on six bug reports scored by tests no agent sees
([bench/agent-loops](../../bench/agent-loops/README.md)):

| | Hidden tests passed | Median time | Median cost |
|---|---|---|---|
| This agent | 29/36 | 28 s | $0.0057 |
| This agent before it had to reproduce the problem | 17/36 | 15 s | $0.0028 |
| Claude Code alone | 25/36 | 29 s | $0.0089 |

29 against 25 is within chance; 29 against 17 is not. On Haiku it says "done"
when it is wrong about one time in five, so review the diff.

On ten reports, four of them new, Haiku passed 48/60.

With Sonnet, two runs of each of the six reports: both passed 12/12, this agent in 18 s
for $0.0466, Claude Code alone in 19 s for $0.0965. It also passed the four
new ones, 12/12. Use Sonnet (`--model sonnet`) when the check does not show the
problem.

On three simple tasks with a check that shows the problem
(`bench/agent/compare.py`) both pass every time. This agent takes 16 s and
$0.0061 a run, Claude Code alone 10 s and $0.0103.

## Which model

- `--engine claude` (the default) runs the Claude program with your plan. All
  its own tools are off. It is found on the `PATH`, in `$CLAUDE_BIN`, or in the
  desktop app. `--budget` stops it by cost.
- `--engine codex` does the same with Codex. It does not say what it costs, so
  only `--minutes` limits it.
- `--engine local --model NAME --url URL` talks to an OpenAI-style server such
  as Ollama, and runs the loop itself. `$AGENT_API_KEY` is its key.

## What it may do

Every command, read and write runs under macOS `sandbox-exec`, so a link or `..`
does not lead out:

- Writes only in the checkout and a temporary folder of its own.
- No network, unless you say `--network local` or `--network all`.
- No reading of SSH, cloud, GitHub or agent logins, keychains, or `.env` files.
- None of your environment variables except `PATH`, `HOME`, the user name and
  the language.
- No starting apps or background jobs, and no signals to other programs. What a
  command leaves running is stopped when it ends.

It can still read your other files, and what it reads goes to the model.

Git commands that throw away uncommitted work are refused. If
`HSM_COMPANY_OS_NATIVE_GUARD_HOOK` is set, as in a governed run, that hook must
allow each action and record it, or the action fails.

Long output is cut short for the model, with all of it in a file it can read.

Every action is written to `~/.local/state/agent/NAME/log.jsonl`, which the
agent cannot change.

## Not carried over

- The row-script edit format. `edit` replaces exact text.
- Allowing single websites. The network is off, local or on.
- The model-step receipts that `company-os-run-evidence.ts` sends to Company OS.
  Actions are recorded through the hook; model turns are only in the log.
- A chat window. Use omp or Claude for that.

## Tests

    blood build -o agent && node --test cli.test.mjs

A stand-in model plays the steps, so the tests cost nothing.
