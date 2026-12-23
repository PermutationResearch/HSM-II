---
name: scenario
description: Drafts a hypothetical scenario plan from prediction markets and the macro board. Use when the person asks "what if", for a scenario, or what happens if the Fed, CPI or an election goes one way. Not for placing orders or advice to trade.
title: Scenario plan
order: 7
groups:
  - prediction
  - markets
patterns:
  - /\bscenario\b/i
  - /\bwhat if\b/i
  - /\bif (the )?(fed|cpi|election)\b/i
---
# Scenario plan

## Guard
- Read the relevant markets and the macro board before drafting; a plan built on no reads is not a plan. A false start costs branches with invented odds; a check costs two calls.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
markets read:
macro read:
branches:
positions asked for: yes | no
step:
```

## Steps
1. Read the relevant prediction markets (search_polymarket) and the macro board (get_macro_board), once each.
2. Write the branches in the answer, one per outcome with its market odds by reference. When positions are asked for, give every branch a side, allocation within the budget, leverage, target, stop and a one-line rationale with its condition and invalidation.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Open with the plan in two or three sentences, then the branches as a short list. Say it is hypothetical and places no orders.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- Every branch has its condition and its invalidation; with positions, every branch has a side, size, target and stop.
- The answer says the plan is hypothetical and places no orders.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
