---
name: lending
description: Reads lending rates across protocols, protocol TVL and amount borrowed, and Morpho markets: borrow and supply rates, utilization and collateral. Use when the person asks about Morpho, borrowing or lending rates, APY, utilization or collateral. Not for funding rates.
title: Lending rates
order: 9
groups:
  - lending
  - onchain
patterns:
  - /\bmorpho\b/i
  - /\b(borrow|lending|lend)\b.*\b(rate|apy|cost|against)\b/i
  - /\b(borrow|supply) apy\b/i
  - /\butili[sz]ation\b/i
  - /\bcollateral\b/i
---
# Lending rates

## Guard
- For Morpho markets, read list_morpho_markets for the chain and collateral asked about before quoting them, and flag thin or fully borrowed markets. A false start costs a curve-set rate presented as a market rate; a check costs one call.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
chain:
collateral:
markets read:
thin / fully borrowed:
trend market (if asked):
step:
```

## Steps
1. For one asset across protocols ("where to park USDC", the best rate), call compare_lending without chains: it covers Ethereum, Base and Arbitrum at once, so do not ask which chain.
2. For a protocol's total TVL or amount borrowed ("how much is borrowed on Aave vs Morpho"), call protocol_state for each protocol named.
3. For Morpho markets on one chain, call list_morpho_markets once (chain robinhood unless another is named; collateral set to an exact symbol when one is named).
4. For a trend, call get_morpho_market_history for the single market the question is about, by its market_id.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Lead with the borrow APY and how much is supplied for the markets asked about. Name every market flagged thin or fully_borrowed as having a curve-set rate, not a market rate, and do not compare it with funded markets.
2. Rates are variable and before rewards; say so once.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- Every quoted rate names its market; thin and fully borrowed markets are labeled curve-set and not compared with funded ones.
- The answer says once that rates are variable and before rewards.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
