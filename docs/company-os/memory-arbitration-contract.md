# Company OS Memory Arbitration Contract

Memory has three separate properties: replayable evidence, authorization of the write, and retained database history. Retrieval quality proves none of them. The September 22 evidence-review migration adds an enforced publication path; it does not retroactively verify existing notes.

## Storage roles

| Layer | Role | Runtime authority |
| --- | --- | --- |
| `company_memory_entries` | Current retrieval rows, including legacy/manual assertions | A row alone is not verified evidence |
| `company_memory_quarantine` | Retained generated/imported candidates | Cannot enter shared retrieval until reviewed |
| `memory_revs` + `governance_events_stored` | Frozen verified claims, explicit parent revisions, evidence predicates, candidate/review/commit/archive history | Authoritative history for the evidence-review lane |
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
| Worker completes task | Retained candidate, never automatic shared-memory publication | authenticated writer attribution; review must supply settled evidence IDs and a deterministic predicate |
| Attested human note | An explicitly asserted note; no verified label | authenticated human authority, actor, source message/run, tags |
| Trace-to-skill | `trace_skill_promotions` first; exact candidate exposure and verifier gate before skill publication; optional memory is a separate retained candidate | exact body hash, trace id, verifier, promoted ids |
| Eval/meta-harness | `runtime_policy_deltas` first; active runtime policy only after activation | source artifact, evidence, reviewer, activator |
| Imported beliefs / derived claims | Retained candidates | artifact identity and a reviewable predicate, not a source paragraph or similarity score |

## Evidence review

`GET /api/company/companies/:company_id/memory-candidates` returns pending claims and their expected parent digest. `POST .../memory-candidates/:candidate_id/review` accepts an approve/reject decision. Approval requires the current parent digest and `ReplayVerificationV1`.

The write transaction takes the memory authority lock, revalidates identity and scope, requires an independently attested human owner/admin, and rejects self-review. It loads only tenant-bound immutable settled task-event results, checks their hashes and occurrence identities, and executes the closed predicate interpreter without a model. A false predicate, missing bytes, stale parent, or foreign evidence refuses the write. Refusal receipts are recorded outside the rolled-back transaction.

Direct asserted writes require host-verified human authority. Request source labels such as `human` or `manual` do not grant it. Ordinary tool/agent writes become candidates even when the caller chooses a trusted-looking source label. Bundle and legacy imports retain candidate IDs separately from published memory counts.

Candidate, review, and commit events and the immutable `memory_revs` row commit atomically. Content changes require a reviewed successor. Deletion of a verified retrieval row records archive history and retains the revision. Existing rows without a revision are reported as `asserted`; no backfill invents evidence.

The predicate proves only its encoded proposition. Human review binds that proposition to the frozen claim's meaning; a content hash alone does not prove a paragraph true.

## Supersession and valid time

Admission decides whether a write supersedes an earlier fact; the writer says what the supersession means. `supersession: {"kind":"change","effective_at":...}` ends the predecessor's `valid_to` at that instant, in the same statement that clears its `is_latest`. This is the one change a verified row accepts besides embeddings and lineage flags, and it can only narrow the window. `{"kind":"correction"}` says the predecessor never held; its `valid_to` is untouched and as-of retrieval never returns it. Without a kind, the supersession is unspecified, and as-of retrieval ends the predecessor at its successor's recording time without writing that time back. The kind is stored on the `supersedes` edge (`metadata.supersession`, `metadata.effective_at`); no recording time is ever stored as valid time.

Validity windows are half-open, `[valid_from, valid_to)`. Retrieval with `valid_at` and `latest_only=true` returns the version that held at that instant, through `company_memory_visible_at`; a successor without `valid_from` starts where its predecessor stops. Each hit of such a search names its `validity_basis` (`current`, `valid_time`, or `system_time_fallback`). Design: `claudedocs/2026-10-13-memory-valid-time-design.md`.

The supersession kind, its effective time, and a contradiction's resolution are reserved edge metadata. Only admission, context-repo publish, and contradiction resolution write them; the generic edge API refuses them and preserves them on upsert.

## Contradictions

A conflicting write without authority dominance is kept and linked by a `contradicts` edge. Until the pair is resolved, prompt recall and search mark each claim `contested_with` the other. Only an attested human owner or admin resolves a pair, through `POST .../memory-contradictions/resolve`: `compatible` keeps both, and `supersede` keeps one under the supersession rules above. A reviewer cannot keep their own claim. Both outcomes and refusals leave governance receipts. The same human gate applies to deleting a `contradicts` edge, and the generic edge API refuses a `supersedes` edge between two memories whose contradiction is unresolved. Deleting a memory that is one side of an unresolved contradiction, directly, by rolling back its promotion, or by deleting the task conversation that wrote it, is refused until the pair is resolved; retention and operator dedupe are exempt.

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
- Promotion and archive must be retained governance events.
- Generated/imported claims cannot become verified runtime memory through an ordinary memory write or embedding refresh.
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

The acceptance test is: completed task -> retained candidate -> frozen settled evidence -> deterministic predicate + independent human review -> immutable revision -> retrieval projection. Dropping embeddings must not change the committed revision or its approval decision.

Deployment and replay limits are tracked in [evidence replay and cache boundaries](evidence-replay-and-cache-boundaries.md). A whole-database rebuild from a single event stream is not established by this memory lane.
