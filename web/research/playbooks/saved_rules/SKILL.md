---
name: saved_rules
description: Reviews the owner's saved rules, signals and Polymarket watches and how they have done. Use when the person asks about "my saved rules", "frozen signals", "my watches", or how they performed since. Not for creating a new rule or a price watch.
title: Saved rules and watches
order: 3
groups:
  - workspace
  - polymarket_studies
patterns:
  - /\b(saved|my|frozen)\b.*\b(rules?|signals?|watch(es)?)\b/i
  - /\b(rules?|signals?|watch(es)?)\b.*\b(since|frozen|performed|done)\b/i
---
# Saved rules and watches

## Guard
- Start from research_market_pulse; review only the products it shows with saved signals. A false start costs a page of empty product reviews; a check costs one call.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
products with saved signals:
active rules:
firing now:
empty products:
step:
```

## Steps
1. Call research_market_pulse once: it covers every product.
2. Only for a product the pulse shows with saved signals, call review_workspace_catalog for that product. Call list_polymarket_watches once.
3. Do not call list_workspace_signals, review_shadow_rules or review_polymarket_rules for products the pulse shows as empty.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Lead with how many active rules there are, each with its condition and current state.
2. Name the products with nothing saved in one sentence. Give one caveat, not one per product.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- Every active rule appears with its condition and current state.
- Empty products are named once, not reviewed one by one.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
