# Company OS Memory Arbitration Contract

This contract turns the scattered memory surfaces into one deterministic runtime rule:

**Postgres Company OS memory is the product source of truth. Hypergraph, vector, file, and experimental stores are derived acceleration layers until an adapter proves the same provenance, rollback, and tenancy guarantees.**

## Storage roles

| Layer | Role | Runtime authority |
| --- | --- | --- |
| `company_memory_entries` | Durable company facts, decisions, playbooks, skill notes, operator-visible memory | Canonical write/read surface |
| `memory_artifacts` / `memory_chunks` | Ingest provenance, chunking, summaries, embeddings | Derived from canonical memory/artifacts |
| `memory_edges` / JSON-LD / hypergraph exports | Relationship graph and federation view | Derived from canonical rows |
| Vector indexes | Retrieval acceleration | Rebuildable derived layer |
| Read-only Markdown / Git context projections | Human review, diff, and operator-held archival copies | Derived outbound view; never imported or read as runtime authority |
| Local files and run artifacts | Evidence and historical records | Inputs to promotion, not runtime truth by default |
| `agent_run_traces` / eval traces | Behavioral evidence | Inputs to promotion, not memory until verified |
| pgrust / bf-tree style substrates | Future storage/index adapters | Behind this contract only |

## Write rules

| Producer | Default write | Required provenance |
| --- | --- | --- |
| Worker completes task | `company_memory_entries` only when the completion contains durable facts, decisions, reusable process, or customer/company context | `written_by`, `source`, `run_id`, `policy_version` where available |
| Agent chat | Shared memory only after explicit operator action or tool call | actor, source message/run, tags |
| Trace-to-skill | `trace_skill_promotions` first; `company_skills` + optional shared memory only after verifier approval | trace id, verifier, promoted ids |
| Eval/meta-harness | `runtime_policy_deltas` first; active runtime policy only after activation | source artifact, evidence, reviewer, activator |
| Connectors/email/docs | Artifact/chunk rows first, then memory if promoted as durable knowledge | connector account/session, source URI, ingest hash |

## Read order for worker context

1. Company context markdown.
2. Active RuntimePolicy metadata (`runtime_policy_versions.is_active = true`).
3. Active goals and task goal ancestry.
4. Team roster and current assignments.
5. Available `company_skills` catalog, including promoted trace-to-skill rows.
6. Task-local stigmergic notes and related task completions.
7. Company memory:
   - agent-scoped rows for the worker identity;
   - shared rows;
   - broadcast rows where supported by the caller;
   - derived vector/chunk retrieval as a ranked supplement, never as a silent replacement.

## Determinism requirements

- Every memory row that affects runtime must carry a source lane: `human`, `worker`, `trace2skill`, `roodb_promotion`, `ladybug`, connector name, or eval lane.
- Derived indexes must be rebuildable from canonical rows and artifacts.
- A worker run should cite the active runtime policy version in telemetry.
- Promotion and rollback must be governance events.
- No eval, trace, embedding, hypergraph, or file artifact becomes runtime memory without an explicit promotion row or memory write.
- A Markdown or Git projection may be reviewed or committed by an operator, but it must be generated from canonical rows and have no back-sync, import, or runtime-read path.

## Substrate decision

`pgrust` and `bf-tree` are useful research candidates, but neither should replace the canonical Product OS memory surface in one jump. The near-term architecture is:

```text
company_memory_entries / artifacts / chunks
        |
        +--> vector index
        +--> hypergraph / JSON-LD export
        +--> optional pgrust/bf-tree adapter experiment
```

The adapter acceptance test is simple: completed task -> canonical memory row -> derived index refresh -> next worker context sees the row with provenance and the same active policy version.
