# Company memory valid time: closing the supersession gap

Status: slices 1 and 2 built (storage, write path, as-of retrieval;
contradiction marking, reviewer resolution, context-repo kinds, validity
labels). See "Build status" below. Date: 2026-10-13.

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

Symmetrically, a successor with no `valid_from` starts where its predecessor
stops: at its earliest change's `effective_at`, otherwise at its own
recording time (migration `20261013042000`). Without this, an as-of query
before an unspecified replacement returned both versions. A successor that
only corrects a fact is not bounded, since the corrected fact never held.

Contradictions: prompt recall keeps both rows and renders each with
`contested_with="<other ids>"` in its fence header (the shared preamble says
what it means), only while the `contradicts` edge has no
`metadata.resolution` and both rows are current. A human owner or admin
resolves the pair through `POST .../memory-contradictions/resolve`: either
`compatible` (both hold, for example in different scopes) or `supersede`,
keeping one and stating a `change`, `correction`, or nothing, exactly as a
write would.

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

### Slice 2: built

Migration `20261013042000__memory_successor_start.sql`:
`company_memory_successor_started_by(...)` and a replaced
`company_memory_visible_at` that bounds a successor's start (see above).

Rust:

- `task_note_fence.rs`: `MemoryProvenance.contested_with`; the fence header
  carries `contested_with="..."` (at most five ids, so the 200-character
  attribute cap never cuts one) and the shared preamble explains it.
- `memory_arbitrator.rs`: `unresolved_contradictions(...)`, used by all four
  prompt-recall paths (worker memory section, shared/agent addons, the
  context map, and the hybrid memory context addon).
- `memory_contradictions.rs` (nested under `company_memory`):
  `GET .../memory-contradictions` lists unresolved pairs;
  `POST .../memory-contradictions/resolve` takes
  `{"memory_ids":[a,b],"resolution":"compatible"|"supersede","keep_memory_id"?,"supersession"?}`.
  It requires a principal token whose holder is an attested human owner or
  admin, refuses a reviewer keeping their own claim, and writes a governance
  receipt (and a refusal receipt outside the rolled-back transaction).
  Supersede follows the admission rules: the replaced claim's `valid_to`
  narrows in the statement that clears `is_latest`, the kept claim gets
  `valid_from` only if it is unverified, and the `supersedes` edge records the
  kind with `source: "contradiction_resolution"`.
- Search results (`GET .../memory`) carry `contested_with` on every hit, and
  on an explicit `valid_at` search a `validity_basis` of `current`,
  `valid_time`, or `system_time_fallback`.
- `context_repo.rs`: a publish records `supersession: change` with
  `effective_at` = publish time on the edge only, not in `valid_to`, because
  rollback deletes that edge and reinstates the predecessor, and widening
  `valid_to` again would be refused.
- Generic edge API (`POST .../memory/:id/edges`): refuses the reserved
  metadata keys (`supersession`, `effective_at`, `resolution`,
  `resolved_by`, `resolved_at`, `kept_memory_id`) and keeps them when an
  upsert replaces an edge's metadata. Before this, any mutation-authorized
  principal could forge a correction or erase a reviewer's resolution by
  re-posting the edge.

Tests: `memory_contradictions::tests::*` (marking and compatible resolution,
supersede resolution, non-human refusal, reserved keys, as-of
`validity_basis` with the successor-start rule) and
`task_note_fence::tests::contested_memory_names_the_conflicting_ids`, plus the delete gate and the contested-pair `supersedes` refusal.

- Contradiction edges are human-gated outside the resolve endpoint too:
  `DELETE .../memory-edges/:edge_id` on a `contradicts` edge requires the same
  attested human owner or admin (refusals leave a `memory_edge_delete_refused`
  receipt), and the generic edge API refuses a `supersedes` edge between two
  memories with an unresolved contradiction (409), since retiring one side
  would end the contradiction without that decision.

- Memory entries in an unresolved contradiction cannot be deleted out from
  under it. `DELETE .../memory/:id` was already limited to an attested human;
  it now also returns 409 (`memory_contradiction_unresolved`, naming
  `contested_with`, with a `memory_delete_refused` receipt) until the pair is
  resolved, since deleting one side would cascade the `contradicts` edge and
  end the conflict without a recorded decision. Promotion rollback
  (`POST .../promote/rollback/:id`), which deletes the promoted memory, refuses
  the same way, and so does deleting a task's AgentChat conversation
  (`DELETE .../tasks/:id/conversation`, 409 with a
  `task_conversation_delete_refused` receipt). For the conversation this is a
  trade-off chosen on 2026-10-13: a user's erasure of their own conversation
  now waits until any contested memory it wrote is resolved.

### Not built

- Two deletion paths are left as they were, on purpose: the retention
  collector (company retention policy) and the `hsm_dream_snapshot_dedupe`
  operator binary. Each can still remove one side of a contested pair.
- Supersessions from admission still default to unspecified unless the writer
  states a kind; measure the mix before requiring one.

## Risks

| Risk | Response |
| --- | --- |
| Widening the immutability exemption lets verified content change | Exempt only narrowing `valid_to`, only with `is_latest := false` in the same statement; test 4 covers both refusals. |
| Writers keep omitting `valid_from`, so most supersessions stay `unspecified` | Measure the kind mix after a week. If `unspecified` dominates, require an effective time on the trusted ingest paths rather than defaulting to `NOW()`. |
| Exclusive end changes results for rows ending exactly now | Negligible in practice; called out in the change log. |
| Existing snapshot drift on memory entries (confirmed, below) | Ship after the rebase migration `20261013120000` is applied; supersession UPDATEs on pre-09-27 rows fail until then. |

## Resolved: memory-entry ledger drift since 2026-09-27

`20260927010000` added `embedding_space`, `embedding_surface` and
`embedding_source_digest` to `company_memory_entries_stored` without appending
ledger events. The drift check (`company_memory_entry_append_transition`,
latest body in `20260915030000`) compares normalized whole-row snapshots, and
normalization only rewrites timestamps, so the three new NULL keys count as
drift.

**Confirmed on the operating database, 2026-10-13.** The probe ran as
`hsm_company_migration_owner` (via `company_migration_login`, which is a
member), read-only, with `TimeZone=UTC`:

- All 707 live rows (30 companies) have a last event without
  `embedding_space`. Their last events range from 2026-08-14 to 2026-09-22.
  Every one drifts under the trigger's own normalized comparison, and in every
  case the drift is exactly the three new keys. No row has a non-NULL value in
  the new columns.
- In a rolled-back transaction, an UPDATE and a DELETE of such a row both
  failed with "memory entry projection drift: event version 1 does not match
  the projection". The supersession UPDATE in this design would fail the same
  way.
- The Postgres log since 2026-09-18 shows no runtime occurrence apart from
  that probe, so the failure is latent: nothing has tried to update or delete
  a pre-09-27 row since the column change.
- Memory edges are unaffected. `memory_edges` gained no column after
  `20260809160000`, and both it and `company_memory_edge_events` are empty.

**Fix:**
`migrations/20261013120000__memory_entry_ledger_rebase_after_embedding_identity_columns.sql`
on branch `fix/memory-entry-ledger-embedding-rebase`. It follows
`20260904080000`/`20260905020000`. For each live row whose drift is exactly
the three new keys, it appends one `memory_entry_changed.v1` event, from the
last snapshot verbatim to `to_jsonb(row)` under `TimeZone=UTC`, attributed to
`migration:20261013120000`. A fail-closed guard then refuses any remaining
drift instead of rebasing it. In a rolled-back dry run on the operating
database it appended 707 events, left 0 drift in
`company_memory_entry_projection_drift`, and the UPDATE and DELETE both
succeeded. `tests/memory_entry_ledger_embedding_rebase.rs` stages the
migration chain so that rows are written before `20260927010000`.

Ordering for this design: `20261013041000__memory_supersession_valid_time.sql`
sorts before the rebase but adds no column, so the two do not conflict. The
supersession path still needs the rebase applied before it can touch any
pre-09-27 memory. An empty-database `#[sqlx::test]` will not show this.
