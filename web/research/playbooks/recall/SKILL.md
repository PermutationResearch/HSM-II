---
name: recall
description: Recovers what an earlier conversation found or decided. Use when the person says "last time", "earlier", "what did we decide", "remind me". Not for current figures: those need a fresh read.
title: What did we find or decide before
order: 2
groups:
  []
patterns:
  - /\b(last time|previously|the other day|remind me)\b/i
  - /\b(earlier|before|yesterday|last week)\b.{0,24}\b(chat|conversation|session|we (found|looked|discussed|said)|you (said|found))\b/i
  - /\bwhat did (we|i|you)\b/i
  - /\bwe (found|decided|said|discussed|concluded|agreed)\b/i
  - /\b(remind me|recall)\b/i
---
# What did we find or decide before

## Guard
- Read the matching saved conversation before saying anything about it. A false start costs a confident misremembering presented as the record; a check costs one read.

## State
Keep this block current as you work. Render it on "show state" or "save state", and when handing off:
```state
subject:
conversations matched:
read:
found / decided:
current figures needed: yes | no
step:
```

## Steps
1. Call research_memory_threads to list saved conversations; pick the ones whose titles match the subject.
2. Read the best match with research_memory_recover (and research_memory_read_message for long messages). Read before answering.
3. Do not answer from general knowledge or from this conversation alone when the question is about an earlier one.

## Evaluation
- A figure ships only when a tool result in this run returned it; cite it by reference, and say "single source" when no second read confirms it.
- Never attribute to a source a number it did not return, and never restate a figure from memory or an earlier conversation as current.
- Before presenting a stance, state what would invalidate it; if nothing could, it is not a stance.

## Answer
1. Cite the earlier conversation by its title and say what it found or decided, in one or two sentences.
2. If no saved conversation matches, say so plainly; never fill the gap with a guess.
3. Memory is conversational context, not evidence: if the question needs current figures, say they may have changed and offer to re-check.

## Completion
Before answering, check the draft against each line; if one fails, go back to the step that fixes it, never forward to the person.
- The answer names the earlier conversation by title, or says plainly that none matched.
- Nothing in it is general knowledge passed off as the record.

## Commands
- show state: render only the state block as it stands now
- save state: render the state block, with its evidence handles, for pasting into a new conversation
- resume from:: continue from a pasted state block: re-run the guard, then pick up at its step
- refresh: rerun the guard and the data steps, keep the plan
- just the number: this run only: the figure with its reference and age, no narrative
