# PEEK Context Maps For Company OS Agent-Chat

Company OS agent-chat now has a product-compatible slice of the PEEK idea from
arXiv:2605.19932: keep a compact, reusable orientation cache for recurring
company contexts.

PEEK's core claim is that long-context agents need more than raw context,
trajectory logs, or task-level strategies. They need reusable orientation
knowledge: what the context contains, how it is organized, and which entities,
schemas, constants, and source locations have historically mattered.

## Company OS Mapping

| PEEK concept | Company OS implementation |
| --- | --- |
| Context map | `company_memory_entries` with `artifact_type = context_map` |
| Distiller | Current/manual slice: agent or operator writes compact reusable orientation into memory |
| Cartographer | Current/manual slice: structured memory body with stable sections |
| Evictor | Prompt-side cap: newest/broadcast context maps only, fixed character budget |
| Agent prompt injection | Rust Company OS `/agent-chat` context and Next operator-chat system prompt |

## How To Write A Context Map

Use the memory API with a shared row:

```json
{
  "scope": "shared",
  "kind": "broadcast",
  "artifact_type": "context_map",
  "title": "Company OS orientation map",
  "body": "Stable entities, schemas, source-of-truth routes, important files, tool affordances, recurring traps, and verification rules.",
  "tags": ["artifact:context_map", "ctx:company-os"]
}
```

Keep the body compact and stable. Good context maps contain:

- Source-of-truth tables, APIs, routes, and files.
- Stable entity names and schema relationships.
- Known invariants and policy boundaries.
- Historically useful search terms, tools, or paths.
- Common traps and stale assumptions to verify.

Avoid:

- Raw logs.
- Large copied docs.
- Mutable counts or statuses unless they identify where to verify them.
- Secrets, credentials, or customer PII.

## Runtime Behavior

Agent-chat injects context maps before ordinary recent memory. The prompt tells
the model to use the map for orientation, then verify mutable facts with tools
or memory search before acting.

## Trace-driven proposals (implemented)

When `HSM_PEEK_CONTEXT_MAP_FROM_TRACE=1` (default), successful agent runs
persist an `agent_run_traces` row and enqueue a **context_map_proposal**:

1. **Distiller (heuristic v2)** — `src/company_os/context_map_peek.rs` extracts
   orientation tool paths, tool names, and short `tool_end` snippets with source-trace provenance.
2. **Cartographer** — `proposed_body` carries keyed `PEEK_CONTEXT_MAP_V2` entries;
   `proposed_edits` records matching upserts. Later observations of the same source
   replace stale snippets when an operator promotes the proposal.
3. **Evictor** — `HSM_PEEK_CONTEXT_MAP_MAX_CHARS` (default 8000) caps the full
   serialized map. Low-priority entries are removed first without cutting a
   retained fact or its provenance; prior manual maps have the highest priority.
4. **Governance** — proposals stay `proposed` until an operator approves via API.

### APIs

| Method | Path | Purpose |
|--------|------|---------|
| GET | `/api/company/companies/{id}/context-map-proposals` | List pending + history |
| POST | `/api/company/companies/{id}/context-map-proposals/{id}/verify` | `{ "decision": "approve" \| "reject", "verifier": "…" }` |

On **approve**, the server merges the proposal into the latest `context_map` memory
row (marks prior `is_latest=false`, inserts new shared `artifact_type=context_map` entry).

### Env

```bash
HSM_PEEK_CONTEXT_MAP_FROM_TRACE=1   # default on; set 0 to disable auto-propose
HSM_PEEK_CONTEXT_MAP_MAX_CHARS=8000
```

LLM-based distiller/cartographer (closer to [peek-dspy](https://github.com/0xtotem/peek-dspy)) is a follow-up slice.
