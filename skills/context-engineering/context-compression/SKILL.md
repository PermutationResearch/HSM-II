---
name: context-compression
description: >-
  HSM-II context compression playbook for shrinking agent-chat prompts without
  losing completion evidence: buildCompactedContextBundle, typed Split->Filter->Reduce,
  memory/context_map handles, blob artifacts, note summaries, and log/output offloading.
  Use when prompt size, latency, lost evidence, or context budget pressure is the issue.
license: MIT
compatibility: HSM-II Company OS agent-chat, typed combinator controller, memory, and blob artifacts.
metadata:
  category: agent-platform
  tags: "context-compression,compaction,split-filter-reduce,buildCompactedContextBundle,context-map,blob-artifacts"
  related-skills: "context-degradation,harness-engineering,llm-tool-skill-reasoning"
---

# Context Compression

Compress context so the worker keeps the right handles and proof, not just fewer characters.

## When to Use

- Agent-chat context grows until latency, cost, or answer quality degrades.
- Long notes, documents, logs, schema dumps, or traces need to be available without sitting inline.
- A summary path risks losing final-answer or execution evidence.

## Procedure

1. Classify payloads by temperature:
   - Hot: current task, operator ask, tool schemas actually needed, finalization contract.
   - Warm: relevant memory snippets, context-map entries, recent notes, top search hits.
   - Cold: full documents, raw logs, trace bundles, blob artifacts, historical runs.
2. Preserve handles:
   - Summaries should include artifact IDs, source paths, run IDs, memory IDs, and retrieval instructions.
   - Do not reduce a payload to prose if the worker must later fetch exact lines or tool output.
3. Use the existing compressors:
   - Next agent-chat notes: `buildCompactedContextBundle`.
   - Rust long prompt shaping: `src/company_os/typed_combinator_controller.rs` (`Split -> Filter -> Reduce`).
   - Operational maps: `docs/company-os/peek-context-map-agent-chat.md` and `context_map` memory artifacts.
4. Separate answer from evidence:
   - Operator-visible answer stays short and derived from `DONE:` / `final_answer`.
   - Evidence lives in NDJSON, run events, memory artifacts, or blob storage.
5. Tune budgets with tests:
   - Smaller budgets should still preserve task intent, required tools, and terminal proof.
   - Larger budgets are acceptable only when retrieval quality is still strong.

## Pitfalls

- Compressing tool schemas until the model no longer knows required arguments.
- Keeping raw logs inline because they are "important".
- Dropping finalization markers, error taxonomy, or source IDs from summaries.
- Confusing context compression with memory deletion.
- Building a one-off summarizer instead of using the existing context-map/blob/tooling paths.

## Verification

- Inspect emitted context or NDJSON for retained IDs, source handles, and finalization signals.
- Run a before/after trace through `evaluate_turn.py` when scoring is affected.
- For code changes, run the focused route or stream tests plus `bash scripts/cargo-reliable.sh check --lib` when Rust context policy changes.
- Confirm the model can retrieve the exact cold artifact through the documented tool path.
