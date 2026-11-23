---
name: venue_compare
description: Compares BTC across Backpack and Hyperliquid (with the Polymarket reference) as one saved run with a receipt. Use when the person asks to compare Backpack and Hyperliquid, their difference, basis or spread, or which is cheaper. Not for other assets or for funding.
title: BTC across Backpack and Hyperliquid
order: 4
groups:
  - markets
patterns:
  - /^(?!.*\bfunding\b).*\b(backpack|hyperliquid)\b.*\b(compare|vs\.?|versus|difference|basis|spread|cheaper)\b/i
  - /^(?!.*\bfunding\b).*\b(compare|vs\.?|versus)\b.*\b(backpack|hyperliquid)\b/i
---
# BTC across Backpack and Hyperliquid

## Guard
- Run compare_venue_prices once and read its freshness before quoting; if either venue is stale or missing, say so instead of comparing. A false start costs a spread between a live and a stale price; a check costs one call.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
venues read:
difference (bps):
lower venue:
Backpack spread:
freshness:
step:
```

## Steps
1. Call compare_venue_prices once; it reads both venues and Polymarket and saves the run with a receipt.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Lead with the difference in bps and which venue is lower; then the Backpack spread. The card shows the rest; do not re-list it.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- The difference in bps and the lower venue come from the run's receipt.
- Both legs were fresh, or the answer says which was not.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
