---
name: data_check
description: Decides whether recorded data is deep and fresh enough to research before any study runs. Use when the person asks "is there enough data", "can we test this", "is the data usable / thin / stale", or about data coverage. Not for running the study itself, and not for live prices.
title: Is there enough data
order: 1
groups:
  - catalog
patterns:
  - /\benough\b.*\b(data|history|observations|rows)\b/i
  - /\b(data|history)\b.*\benough\b/i
  - /\bdata (coverage|availability|check)\b/i
  - /\bcan (we|i) (research|test|study)\b/i
  - /\bis (the )?data (usable|thin|stale)\b/i
---
# Is there enough data

## Guard
- Name the exact metrics and symbol before calling anything; if the question does not say which data, ask which market or metric. A false start costs a verdict about the wrong data; a check costs one question.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
metrics:
symbol:
rows / minimum:
newest row age / limit:
verdict: usable | thin | stale | unavailable
step:
```

## Steps
1. Find the metric ids with list_data_catalog if you do not already know them, then call check_data for exactly those metrics (with the symbol when the source needs one).
2. If any metric is thin, stale, unavailable or live_only, stop there: do not call optimize_research, score_custom_research_rule, run_research_sensitivity, any forest or threshold study, or any other test on that data.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Lead with the verdict and its numbers: complete rows with matured outcomes against the policy minimum, and the newest row's age against its limit.
2. Say what would make it usable (more recorded days, a live collector, a different window). Never present a result computed on thin data.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- The verdict names every metric asked about, with rows against the minimum and age against the limit.
- No study, score or optimization was run on data the verdict calls thin or stale.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
