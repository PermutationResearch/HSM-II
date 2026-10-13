# Company memory valid time: closing the supersession gap

Status: slice 1 built on `feat/memory-valid-time` (storage, write path,
as-of retrieval); slice 2 (contradiction marking and review resolution) not
built. See "Build status" below. Date: 2026-10-13.

Decisions taken on 2026-10-13: a verified (reviewed) predecessor's `valid_to`
may be narrowed, only by the write that supersedes it; ingest paths are not
yet required to supply an effective time.
Scope: `company_memory_entries` and `memory_edges` in Company OS. The eval-only
graph in `src/eval/memory_graph.rs` is the reference model, not the target.

## Summary

Company memory already stores valid time. `company_memory_entries` has
`valid_from` and `valid_to` (migration `20260411100000`), and every prompt
recall path filters on them. The gap is that nothing closes a fact's validity
when a newer fact replaces it. Supersession only flips `is_latest`, which
records a change of belief, not the moment the old fact stopped being true.

As a result:

- An as-of query for a past date (`valid_at` with the default
  `latest_only=true`) cannot return a fact that was true then and has since
  been replaced. With `latest_only=false` it returns the old and new versions
  together, because both have open validity windows.
- A replaced fact and a corrected fact look identical. "Alice was CFO until
  October" and "we were wrong, Alice was never CFO" both become
  `is_latest = false` plus a `supersedes` edge.
- A `contradicts` admission leaves both claims current, so prompt recall
  injects both with no marker.

The proposal: record the kind of each supersession in the existing
`supersedes` edge metadata, close the predecessor's `valid_to` only when the
writer supplies an effective time, define as-of retrieval in terms of valid
time instead of `is_latest`, and mark unresolved contradictions in recall.
No new columns are needed, which keeps the event-sourced snapshot ledgers out
of the blast radius.

This corrects an earlier suggestion in this session to add
`valid_at`/`invalid_at` to `memory_edges`. In Graphiti, facts are edges, so
validity lives there. Here, facts are `company_memory_entries` rows and edges
relate them, so validity belongs on the entries, where it already is.

## Current state (evidence)

| Piece | Where | What it does today |
| --- | --- | --- |
| Valid-time columns | `migrations/20260411100000__memory_graph_versioning_provenance.sql` §3 | `valid_from`/`valid_to` on entries, NULL = unbounded. Also `document_date`, `event_date`. |
| Who sets them | `src/company_os/memory_engine.rs:1174` | Only the ingest path, from the caller's payload. Ordinary writes leave both NULL. |
| Prompt recall filter | `memory_arbitrator.rs:1913`, `company_memory.rs:1343`, `:1840`, `http_companies.rs:4667`, `agents.rs:2445` | `is_latest AND valid_from <= NOW() AND valid_to >= NOW()` (inclusive end). |
| Search API as-of | `company_memory.rs:339`, `:459` | `valid_at` filters the window; `latest_only` defaults to `true` and is applied independently. |
| Supersede | `memory_arbitrator.rs:1365` | Predecessor `is_latest = false`; successor gets `supersedes_memory_id`, `version + 1`, and a `supersedes` edge with `{"source":"memory_admission"}`. `valid_to` is untouched. |
| Contradict | `memory_arbitrator.rs:1415` | Successor inserted plus a `contradicts` edge. Both rows stay `is_latest`. |
| Admission choice | `memory_admission.rs:420` | Deterministic: a same-key conflict from a dominant trusted authority supersedes; a non-dominant one contradicts; equal trusted authority from another source quarantines for review. It never decides change vs correction. |
| Verified immutability | `migrations/20260927010000__memory_embedding_revision_fences.sql:37` | Rows with a `memory_revs` revision reject any change except embeddings, `updated_at`, `is_latest`, `supersedes_memory_id`. `valid_to` is not exempt, so a verified predecessor cannot have its validity closed today. |
| System-time history | `migrations/20260809160000__memory_event_sourcing.sql` | `company_memory_entry_events` and `company_memory_edge_events` hold whole-row `to_jsonb` snapshots per change, with `created_at = clock_timestamp()`. This is the transaction-time axis; it already exists. |

## Model

Two time axes, using names that already exist here:

- **Valid time**: `[valid_from, valid_to)` on the entry. When the fact held in
  the world. NULL bounds are unbounded.
- **System time**: the entry's event ledger. When Company OS believed it.
  `is_latest` is the current-system-time projection of that ledger.

Every supersession gets a kind, stored on the `supersedes` edge as
`metadata.supersession`:

| Kind | Meaning | Effect on predecessor |
| --- | --- | --- |
| `change` | The world changed at `effective_at` | `valid_to := effective_at`, `is_latest := false` |
| `correction` | The predecessor was never true | `is_latest := false`; `valid_to` untouched; excluded from as-of results through the edge |
| `unspecified` | The writer did not say | `is_latest := false` only, as today |

Rules:

1. `change` requires an `effective_at`. It is the successor's `valid_from`
   when the writer sets one, or an explicit `effective_at` on the request.
   The arbitrator never takes `NOW()` as a valid time. Recording time is
   system time, and substituting it would invent evidence the contract
   forbids.
2. `correction` is never inferred. It comes from an explicit writer field or
   a reviewer resolving a contradiction.
3. Admission keeps choosing *whether* to supersede (authority dominance).
   The writer or reviewer chooses *which kind*. Default: `unspecified`.
4. Closing `valid_to` only narrows: allowed when the old value is NULL or
   later than `effective_at`, and `effective_at` is not earlier than
   `valid_from`.

Correction does not use an empty or `-infinity` window. That would encode a
belief change as a valid-time fact, and `-infinity` would pass through the
snapshot timestamp normalizer, which is untested with it.

## Retrieval semantics

All search queries call one SQL predicate,
`company_memory_visible_at(company_id, id, is_latest, valid_from, valid_to, valid_at, latest_only)`,
so the rule lives in one place:

| Query | Result |
| --- | --- |
| No `valid_at` | Unchanged: `latest_only` filters to `is_latest`; validity is not consulted. |
| `valid_at = T`, `latest_only = true` (the API default) | The version that held at `T`: window contains `T`; a superseded row is kept only while its supersession had not yet taken effect at `T`; a corrected row never. |
| `valid_at = T`, `latest_only = false` | Every row whose own window contains `T`, superseded or not. |

This replaces the earlier draft's "keep `is_latest` when `latest_only` is set
and label the response". Under the old rule an as-of query with the default
`latest_only=true` could never return a replaced fact, which is the gap this
work closes. For `T = now` the two rules agree except for a scheduled change
(effective in the future), which now correctly keeps the predecessor until it
takes effect.

Interval end is exclusive everywhere: `valid_to > T` instead of
`valid_to >= T`, including the prompt-recall queries that compare with
`NOW()`, so a predecessor closed at `T` and a successor starting at `T` never
both match `T`.

When a superseded row's end comes from its `supersedes` edges: a `change`
edge ends it at `metadata.effective_at`; an unspecified edge (no kind, which
includes every edge written before this change and the context-repo path)
ends it at the successor's `created_at`. The earliest edge wins, and the row's
own `valid_to` still applies. Nothing is written back, so no valid time is
invented. A superseded row with no `supersedes` edge stays hidden, as it was
under `is_latest`.

Contradictions: prompt recall keeps both rows, but renders each with a
`contested` marker naming the other memory id, and only while the
`contradicts` edge has no `metadata.resolution`. A reviewer resolves a
contradiction by issuing a `change` or `correction` supersession, or by
setting `metadata.resolution = "compatible"` (both hold, for example in
different scopes).

Out of scope: "what did we know at system time S" (bitemporal as-of). The
event ledger can answer it by replay, but nothing needs it yet.

## Build status

### Slice 1: built

Migration `20261013041000__memory_supersession_valid_time.sql`, with no
`ADD COLUMN` (both memory tables are projections of whole-row JSON snapshots;
see the companies drift precedent `20260904080000`/`20260905030000`):

1. `memory_verified_content_immutable()` also exempts `valid_to`, but only
   when it narrows (or first sets) the window in the same UPDATE that changes
   `is_latest` from true to false. No later migration had redefined the
   function, so the body was built from `20260927010000`.
2. `CHECK (valid_from IS NULL OR valid_to IS NULL OR valid_from <= valid_to)`
   on `company_memory_entries_stored`, `NOT VALID`. Existing rows are not
   scanned; measure violations, then `VALIDATE CONSTRAINT` separately.
3. `company_memory_visible_at(...)` and its helper
   `company_memory_superseded_visible_at(...)`: SECURITY INVOKER, so RLS
   applies to the caller; EXECUTE granted to PUBLIC because the repo's
   default privileges revoke it. The existing `idx_memory_edges_to` index
   serves their edge lookup, so no new index was added.

Rust:

- `memory_arbitrator.rs`: `MemoryWriteRequest.supersession:
  Option<SupersessionIntent>` (`Change { effective_at }` or `Correction`;
  serde `{"kind":"change","effective_at":...}` / `{"kind":"correction"}`).
  With no explicit intent, an ingest payload's `valid_from` is read as a
  change at that instant. The `Supersede` arm narrows the predecessor's
  `valid_to` in the statement that clears `is_latest`, sets the successor's
  `valid_from` if empty, and writes the kind (and `effective_at`) into the
  `supersedes` edge metadata.
- `company_memory.rs`: `POST .../memory` accepts an optional `supersession`
  body field.
- `company_memory.rs`, `company_memory_hybrid.rs`: the 12 search queries that
  combined `latest_only` with `valid_at` now call `company_memory_visible_at`;
  the 6 prompt-recall `NOW()` comparisons use an exclusive end.

Tests (`#[sqlx::test]` on the 5499 cluster):

- `memory_arbitrator::tests::change_supersession_ends_predecessor_at_effective_time`
- `memory_arbitrator::tests::correction_hides_predecessor_from_history_but_unspecified_does_not`
- `memory_arbitrator::tests::verified_predecessor_accepts_change_but_not_other_validity_edits`
- `memory_capture_removal_tests::as_of_retrieval_returns_the_version_that_held_then`
  (through `hybrid_search_memory_debug`)

### Slice 2: not built

- Contradictions: render a `contested` marker in prompt recall while a
  `contradicts` edge has no `metadata.resolution`, and let a reviewer resolve
  it through `POST .../memory-candidates/:id/review` with a supersession kind
  or `resolution = "compatible"`.
- The context-repo supersede path (`context_repo.rs`) still writes edges
  without a kind, so its supersessions are unspecified.
- Result metadata that labels hits whose end came from the
  successor-recording fallback (`validity_basis: "system_time_fallback"`).
- `docs/company-os/memory-arbitration-contract.md` write rules.

## Risks

| Risk | Response |
| --- | --- |
| Widening the immutability exemption lets verified content change | Exempt only narrowing `valid_to`, only with `is_latest := false` in the same statement; test 4 covers both refusals. |
| Writers keep omitting `valid_from`, so most supersessions stay `unspecified` | Measure the kind mix after a week. If `unspecified` dominates, require an effective time on the trusted ingest paths rather than defaulting to `NOW()`. |
| Exclusive end changes results for rows ending exactly now | Negligible in practice; called out in the change log. |
| Possible existing snapshot drift on memory entries (below) | Run the probe before the migration; if drifted, write rebase events first, as the companies ledger did. |

## Open question: memory-entry ledger drift since 2026-09-27

`20260927010000` added `embedding_space`, `embedding_surface` and
`embedding_source_digest` to `company_memory_entries_stored`. The drift check
(`company_memory_entry_append_transition`, latest body in
`20260915030000`) compares normalized whole-row snapshots, and normalization
only rewrites timestamps. It does not drop new NULL keys. On reading the code,
any row whose last event predates 09-27 should now fail its next UPDATE with
"memory entry projection drift". The supersession UPDATE in this design is
one of those UPDATEs.

This is unverified. A read-only probe on 2026-10-13 failed with
`permission denied for function app_current_company_id` under both the
read-only and app roles. Probe, with an owner role and `SET TimeZone='UTC'`:

```sql
SELECT count(*) FILTER (WHERE NOT (e.snapshot ? 'embedding_space')) AS stale_snapshots,
       count(*) AS live_rows
  FROM company_memory_entries_stored s
  CROSS JOIN LATERAL (
    SELECT snapshot FROM company_memory_entry_events ev
     WHERE ev.memory_id = s.id
     ORDER BY aggregate_version DESC LIMIT 1) e;
```

A non-zero `stale_snapshots` confirms it, and the fix is a rebase migration
following `20260904080000`, before this design ships.
