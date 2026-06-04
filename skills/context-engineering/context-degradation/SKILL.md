---
name: context-degradation
description: >-
  Diagnose and fix HSM-II Company OS context degradation: lost-in-middle in long
  log_tail or note bundles, reasoning leaks in operator UI, companion/worker
  double narration, stale context_map/memory retrieval, truncation, and wrong
  skill activation. Use when agent-chat gets worse as context grows.
license: MIT
compatibility: HSM-II Company OS agent-chat, context_map, memory arbitrator, and meta-harness traces.
metadata:
  category: agent-platform
  tags: "context-degradation,lost-in-middle,reasoning-leak,log-tail,context-map,memory,agent-chat"
  related-skills: "harness-engineering,context-compression,llm-tool-skill-reasoning"
---

# Context Degradation

Use this playbook when behavior fails because the model saw too much, too little, stale, or badly shaped context.

## When to Use

- Long worker logs or note bundles cause missed instructions, repeated routing, or no final answer.
- Reasoning/prose leaks into the operator UI instead of a crisp `DONE:` answer.
- Companion narration duplicates or contradicts worker output.
- Memory, `context_map`, or skill selection appears stale, noisy, or over-broad.

## Procedure

1. Name the degradation mode before changing budgets:
   - Lost-in-middle: required evidence exists but is buried.
   - Truncation: final answer, error, or tool output is cut off.
   - Contamination: reasoning scaffolding, route stubs, or companion prose is mirrored.
   - Retrieval drift: memory/context-map hits are stale or unrelated.
   - Skill drift: the catalog blurb caused the wrong playbook/tool to load.
2. Inspect the shaping layer:
   - `buildCompactedContextBundle` and note compaction in `web/company-console/app/lib/agent-chat-server.ts`.
   - `HSM_AGENT_CHAT_SUMMARY_MAX_CHARS`, stream route caps, and `docs/company-os/HTTP_API_LINE_BUDGET.md`.
   - `src/company_os/context_policy.rs`, `typed_combinator_controller.rs`, and context-map docs when Rust context shaping is involved.
3. Move bulky evidence out of the answer channel:
   - Keep IDs, artifact handles, summaries, and source footnotes in context.
   - Store full logs/documents as memory or blob artifacts, then retrieve only relevant slices.
   - Preserve finalization signals (`DONE:`, `final_answer`, `execution_verified`) outside lossy summaries.
4. Harden the mirror:
   - Strip routing stubs, worker scaffolding, and reasoning preambles before operator-visible text.
   - Prefer the last `DONE:` marker when present.
5. Add a regression prompt or trace case:
   - Long-log worker turn.
   - Memory recall with distractors.
   - Companion enabled/disabled boundary.
   - Wrong-skill activation case.

## Pitfalls

- Raising max character limits instead of changing structure.
- Summarizing away the only terminal proof that a run finalized.
- Loading every relevant skill into every turn.
- Using `log_tail` as a database of record.
- Treating stale memory retrieval as a model-quality issue before checking filters and artifact types.

## Verification

- Re-run the smallest affected agent-chat or stream-shaping test.
- Re-score a trace with `scripts/meta-harness/evaluate_turn.py` if finalization or worker evidence changed.
- Check that UI text contains the operator answer, not route stubs or reasoning.
- For memory/context-map work, verify the retrieved source IDs or context-map artifact are present in the emitted context.
