---
name: funding
description: Reads perpetual funding for one coin with get_funding, which on Hyperliquid also returns the predicted next rates for Binance and Bybit. Use when the person asks what funding is now, whether it is positive or negative, how it has moved, or how it compares across Hyperliquid, Binance, Bybit or Backpack. Not for Thalex or Deribit funding, trade.xyz stock perps, setting up a watch or schedule, or a company's fundraising.
title: Perp funding across venues
order: 12
groups:
  - perps
patterns:
  - /^(?!.*\b(thalex|deribit|trade\.xyz|hip-?3|every|schedule|watch|alert|round|raised?|raising|venture)\b).*\bfunding\b/i
---
# Perp funding across venues

## Guard
- Read get_funding on Hyperliquid for the coin before quoting any venue: Binance and Bybit come from that same read as predicted next payments, not from those venues. A false start costs a comparison against a venue that was never read; a check costs one call.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
coin:
venues read:
highest annualized:
sign (longs pay or receive):
intervals (hours):
freshness:
step:
```

## Steps
1. The perps group is already loaded, so your first reply calls get_funding directly, with no load_tools call: venue hyperliquid and the coin. It returns the current rate, its hourly history, the mean annualized and the predicted next rates for Binance and Bybit.
2. Call get_funding with venue backpack only when the person asks about Backpack.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Compare venues on the annualized figures the tool returned, never on per-payment rates with different intervals; do not compute ratios or convert a decimal to a percent yourself.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Lead with which venue pays the most and whether funding is positive (longs pay shorts) or negative; then the interval caveat. The card shows the rest; do not re-list it.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- Every venue's figure comes from this run's get_funding result.
- Binance and Bybit are labeled as predicted next payments published by Hyperliquid.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
