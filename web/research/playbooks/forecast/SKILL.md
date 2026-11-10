---
name: forecast
description: Reports the third-party daily crypto forecast watchlist. Use when the person asks for "the forecast", "top longs / shorts", or bullish versus bearish pairs. Not for the desk's own signals or price predictions: it is a third-party list.
title: Daily crypto forecast
order: 5
groups:
  - markets
patterns:
  - /\bforecast\b/i
  - /\bbull(ish)?\b.*\bbear(ish)?\b/i
  - /\b(top|best) (longs|shorts)\b/i
---
# Daily crypto forecast

## Guard
- Read get_daily_crypto_forecast and its list day first; if the list is not today's, say how old it is. A false start costs an old list presented as current; a check costs one call.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
list day:
longs named:
shorts named:
step:
```

## Steps
1. Call get_daily_crypto_forecast once.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Refer to the watchlist card; name at most three pairs per side if asked. Say it is a third-party opinion from the source, not a desk signal, and give the list day.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- The answer says the forecast is a third-party opinion and gives its list day.
- At most three pairs per side are named.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
