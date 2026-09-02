---
name: luna-sol-dual-model
description: Route Codex engineering work through gpt-5.6-luna for repository execution and gpt-5.6-sol for compact, judgment-heavy analysis. Use for complex architecture, cross-module decisions, tricky bugs, or when the user asks for Luna execution with Sol reasoning.
---

# Luna execution + Sol reasoning

Keep execution and judgment as separate lanes.

## Routing contract

`gpt-5.6-luna` is the default owner of repository reads, searches, commands,
edits, tests, and verification. Luna may finish ordinary scoped work directly.

Before modifying code for any of these triggers, ask `gpt-5.6-sol` for analysis:

- architecture or API design with durable tradeoffs;
- decisions spanning modules, packages, runtimes, or data stores;
- intermittent or tricky bugs whose root cause is not already proved;
- security, concurrency, migration, or failure-recovery judgment;
- three failed fix hypotheses or materially conflicting evidence.

Use a Sol agent with no inherited conversation history when the environment
supports model-specific agents. This makes the Task Packet the complete input
and prevents accidental full-context transfer. Sol analyzes and plans only;
Luna continues execution.

## Task Packet

Send 1–3K tokens containing only facts that can change the judgment:

```text
TASK PACKET
Goal and acceptance condition:
Observed failure and reproduction:
Relevant code and data flow:
Core constraints/invariants:
Recent changes and dependency facts:
Attempts and results:
Competing hypotheses / confidence:
Decisions requested from Sol:
```

Prefer precise file/line references and short excerpts over entire files.
Exclude generic repository maps, unrelated diffs, long logs, secrets,
credentials, and conversational history. Mark claims as observed, inferred, or
unknown. If the packet would exceed 3K tokens, compress repeated evidence and
retain the error, boundary, causal chain, constraints, and open decision.

Ask Sol to return:

1. ranked root cause or design options with evidence and confidence;
2. impact scope and risks;
3. a minimal ordered implementation plan with named files/seams;
4. regression and broader verification requirements;
5. uncertainties that Luna must resolve before editing.

Do not resend the original packet. A follow-up contains only new evidence,
which prior conclusion it challenges, and the remaining question.

## Return to Luna

Luna checks Sol's plan against the live working tree and authority constraints.
For a bug, keep root-cause-first and test-first discipline: reproduce, add the
smallest failing regression test, implement one causal fix, run focused tests,
then proportionate broader checks. If evidence contradicts Sol, stop the edit,
collect the delta, and request one compact follow-up rather than improvising or
replaying full context.

The final report distinguishes Luna-observed evidence from Sol inference and
states exactly which verification commands ran and whether they passed.
