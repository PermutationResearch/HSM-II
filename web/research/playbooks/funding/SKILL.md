---
name: funding
description: Reads perpetual funding for one coin directly from requested venues with get_funding, with historical coverage and simple annualization; predicted next rates remain separate. Use when the person asks what funding is now, whether it is positive or negative, how it has moved, or how it compares across Hyperliquid, Binance, Bybit or Backpack. Not for Thalex or Deribit funding, trade.xyz stock perps, setting up a watch or schedule, or a company's fundraising.
title: Perp funding across venues
order: 12
groups:
  - perps
patterns:
  - /^(?!.*\b(thalex|deribit|trade\.xyz|hip-?3|every|schedule|watch|alert|round|raised?|raising|venture)\b).*\bfunding\b/i
---
# Perp funding across venues

## Guard
- Read get_funding directly for every requested supported venue (Hyperliquid, Bybit, Binance or Backpack). Hyperliquid's predicted Binance and Bybit rows do not count as reading either venue. A false start costs a comparison of forecasts or unequal windows as realized carry; a check costs the requested venue reads.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
coin:
venues read:
highest annualized:
sign (longs pay or receive):
intervals (hours):
requested and observed windows:
realized or predicted:
freshness:
step:
```

## Steps
1. The perps group is already loaded, so your first reply calls get_funding directly, with no load_tools call, for each requested supported venue and the same coin. Use the requested days for every historical read; when no venue is specified, start with Hyperliquid. Call Backpack only when requested.
2. For a position or interactive carry comparison, call compare_funding with the retained get_funding evidence handles, every requested venue, and the explicit symbol, side, USD-equivalent notional and holding hours. Completed funding task results are accepted. Missing venues remain unavailable in the table. This is local arithmetic, available after the lookup budget; its comparison is already displayed. It does not fetch markets or measure fees. Do this before optional true_cost reads; cost_simulator is a hosting illustration and does not accept perp cost results.
3. Compare actual first and last payment times, payment counts, intervals and observation times. Bybit and Binance read their own realized history. Backpack accepts a payment limit rather than days; do not claim its window matches the others without checking the returned coverage. State a missing venue, truncated window or nonuniform interval explicitly.
4. Keep Hyperliquid-published predicted next Binance/Bybit payments in a separate forecast comparison, with source, interval and next-payment time. Never substitute them for realized history.
5. For a requested position-cost estimate, call true_cost only for Hyperliquid, with the explicit side, notional and holding time. Treat it as an unchanged-recent-rate scenario with today's book and stated fees. Do not call a gross funding difference net profit or estimate another venue's costs from Hyperliquid's.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Compare venues on tool-returned simple annualized figures only when their realized windows are comparable and payment intervals are established. Annualization is not compounding or an expected return. Unknown intervals or unequal coverage limit the comparison; never invent an annualized value.
- Preserve units: rates are decimal per payment, *_pct fields are percent, and position costs are USD or basis points. Use returned percentage fields and evidence references instead of mental conversion.
- Positive funding means longs pay shorts; negative funding reverses that direction. Distinguish a past realized payment from a forecast or a future scenario. Missing funding or unfilled book depth makes the complete cost unavailable, never zero.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Lead with the observed difference and who pays or receives, qualified by the actual period and coverage. Name any unavailable venue or unestablished interval before a ranking. Separate realized comparisons, predicted next payments and modeled future costs. Let the cards show the figures instead of re-listing them.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- Every venue's figure comes from this run's get_funding result.
- Every requested venue was read directly or is explicitly unavailable; a predicted row is never a substitute.
- Actual coverage and payment intervals support any realized annualized comparison; otherwise state the limitation.
- Predicted Binance and Bybit rows are labeled as next-payment forecasts published by Hyperliquid.
- Any carry or cost statement names direction, units and assumptions; an incomplete modeled total remains unavailable.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
