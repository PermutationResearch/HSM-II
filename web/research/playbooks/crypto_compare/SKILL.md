---
name: crypto_compare
description: Compares two crypto assets over a window: return, drawdown and volatility. Use when the person asks to compare two of BTC, ETH, SOL or BNB. Not for venues or for one asset alone.
title: Compare two crypto assets
order: 8
groups:
  - markets
patterns:
  - /^(?!.*\bfunding\b).*\bcompare\b.*\b(btc|eth|sol|bnb|bitcoin|ether(eum)?|solana)\b.*\b(and|vs\.?|versus|with)\b.*\b(btc|eth|sol|bnb|bitcoin|ether(eum)?|solana)\b/i
---
# Compare two crypto assets

## Guard
- Confirm both assets and the window from the question; if the window is missing, use the tool's default and say which it used. A false start costs a comparison over the wrong period; a check costs one sentence.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
assets:
window:
ahead and by how much:
drawdown / volatility:
step:
```

## Steps
1. Call compare_crypto_assets once with both assets and the window asked for.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Lead with which finished ahead and by how much; then drawdown and volatility. Do not re-table the card.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- The answer leads with which finished ahead and by how much over the stated window.
- It does not re-table what the card shows.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
