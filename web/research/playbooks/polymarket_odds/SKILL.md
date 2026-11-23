---
name: polymarket_odds
description: Reads prediction-market prices on Polymarket and Kalshi, and compares the same outcome across them when the rules agree. Use when the person asks about odds, prediction markets, Polymarket, Kalshi, the most traded markets, or what markets price for the Fed or an election. Not for calibration studies or saved watches.
title: Prediction market odds
order: 6
groups:
  - prediction
patterns:
  - /\b(top|biggest|largest|most (traded|active|popular)|trending|hottest)\b[^.]{0,40}\bmarkets?\b/i
  - /\bpolymarket\b/i
  - /\bkalshi\b/i
  - /\bodds\b/i
  - /\bprediction markets?\b/i
  - /\bpricing (for|of|in)\b.*\b(fed|election|cut|hike|rate)\b/i
---
# Prediction market odds

## Guard
- Read the resolution rules before comparing venues; compare a pair only when the event, date and threshold match. A false start costs a fake arbitrage between different questions; a check costs reading two rule texts.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
subject:
venues read:
markets and resolution dates:
pair compared: yes | no (why)
step:
```

## Steps
1. For the top, most traded or trending markets, call top_prediction_markets once (both venues unless one is named) and compare the two lists by subject; volumes are in different units, so never rank one venue against the other.
2. Otherwise call search_polymarket once with a specific query, and search_kalshi once with the same subject (unless the person names one venue). If Kalshi's events miss, search again once with a series ticker from its series list.
3. When both venues list the same outcome and the rules you read agree on the event, date and threshold, call compare_prediction_venues with that exact pair. If the rules differ, say how instead of comparing.
4. Call a book tool only for the single market the question is about, and only if a book, depth or liquidity is asked for.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Quote each venue's midpoint (or best bid/ask) as an indicative price, not a calibrated probability; name the market and its resolution date. For a pair give the gap in percentage points as a quote difference before fees, not an arbitrage.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- Each price is a quoted midpoint or bid/ask named with its market and resolution date, never a calibrated probability.
- A cross-venue gap is given in points before fees, only for rules that match.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
