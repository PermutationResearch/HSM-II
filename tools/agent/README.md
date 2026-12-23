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

`bench/agent/compare.py` plants two bugs and asks for one feature in this
repository's own scripts. On 2026-12-23 every run passed:

| | Runs | Median time | Mean cost | Mean actions |
|---|---|---|---|---|
| This agent, Haiku | 18 | 7.8 s | $0.0031 | 5.6 |
| Claude Code alone, Haiku | 12 | 10.4 s | $0.0103 | 10.4 |
| This agent, Sonnet | 9 | 7.9 s | $0.0467 | 4.1 |
| Claude Code alone, Sonnet | 9 | 12.1 s | $0.1302 | 10.1 |

These are small tasks; larger ones are not measured.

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
