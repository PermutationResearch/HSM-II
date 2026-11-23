---
name: cards
description: Creates and edits research cards and dashboards. Use when the person asks to show, put, plot or chart something on a card or dashboard, or to move, edit, remove or undo one. Not for one-off answers that need no card.
title: Research cards and dashboards
order: 10
groups:
  - present
  - markets
patterns:
  - /\bdashboard\b/i
  - /\b(card|cards)\b/i
  - /\bundo (that|it)\b/i
  - /\b(show|put|plot|chart|graph)\b.*\b(in|as|on) (a |the |my )?(chart|graph|card|dashboard)\b/i
  - /\b(make|change|set) it\b.*\b((\d+|one|two|three|four|five|six|ten)\s*(years?|months?|weeks?|days?)|frozen|refresh)\b/i
  - /\b(remove|delete|move) (that|this|it|the)\b.*\b(card|chart)\b/i
---
# Research cards and dashboards

## Guard
- Pick a source from create_card's closed list before creating anything; if none has the series, say so and name the nearest real source. A false start costs a card built on a substituted series; a check costs reading the list.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
card:
source:
view:
dashboard:
step:
```

## Steps
1. Pick the card source from create_card's closed list. If no listed source has the series asked for, do not substitute or invent one: say it is not available and name the nearest real source instead.
2. FX, index and commodity history (USD/JPY, EUR, gold, S&P 500) comes only from hyperliquid_candles, as perpetual-contract prices: say so in the answer, and never present it as a cash-market rate.
3. For a new card call create_card once with a short title and the view asked for (the first allowed view otherwise). It reads the source first and saves nothing if the data is missing.
4. For "that", "it" or "my X dashboard", use a card_id from this conversation, or call list_cards once to find it, then call update_card (dashboard to move, params or view to edit, remove, or undo).

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. One or two sentences: what the card shows, its source, and where it lives (this conversation or which dashboard). The card shows its own figures and age; do not restate them.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- The card exists with a listed source, or the answer says the series is not available.
- FX, index and commodity history is labeled as perpetual-contract prices.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
