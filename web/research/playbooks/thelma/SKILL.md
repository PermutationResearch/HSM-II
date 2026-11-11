---
name: thelma
description: Reports what THELMA says about stocks and how fresh its pipeline is. Use when the person asks about THELMA, its view of a stock, its top names or its pipeline. Not for live stock prices.
title: THELMA data
order: 11
groups:
  - equities
  - catalog
patterns:
  - /\bthelma\b/i
---
# THELMA data

## Guard
- Read get_thelma_panel (or THELMA's catalog entry for pipeline questions) and the last good run date before quoting it. A false start costs stale scores presented as current; a check costs one call.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
symbol:
last good run:
scores / verdict read:
step:
```

## Steps
1. For what THELMA says about a stock or its top names (expected return, scores, verdict, constraints), call get_thelma_panel, with the symbol when one is named.
2. When the question also asks who reports earnings (this week, a date), call earnings_calendar, then get_thelma_panel once without a symbol and match the reporting names against its targets (it covers a fixed universe, so most reporters are not in it); report THELMA's view for the names it covers and say how many reporters it does not cover.
3. For THELMA's pipeline state or its recorded data, call list_data_catalog and read THELMA's entry; only then research_workspace for THELMA if metrics are asked about.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Say what THELMA provides to the research chat today and how fresh it is (last good pipeline run). Do not describe data the tools did not return.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- Every THELMA figure came from the panel or catalog in this run, with its run date.
- Nothing describes data the tools did not return.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
