# Dolt as a Design Reference for Data Branching — Design Note

Beads: `hsm-dolt-prolly-tree-design-reference-xq9` (this note is its deliverable),
`hsm-dolt-versioned-eval-corpora-m7e` (trial verdict in §6).
Date: 2026-07-29. Evidence: local experiments on Dolt 2.2.2 (Homebrew) plus a
sourced research pass; experiment transcripts summarized in the bead comments.

## 1. Why this note exists

The fork ledger (`migrations/20260723020000__run_forks.sql`,
`src/company_os/run_fork.rs`) branches **execution**: a fork pins a
`fork_point_sequence` on the parent run, each branch gets an exclusive
`workspace_slug` and `budget_scope`, the Gate selects a winner set-once, and
losers are archived, never deleted. No table **data** is branched today.
Scenario Lab (`company_scenarios`) runs against synthetic JSONB
`data_inputs`/`assumptions`, not forked live state. If Scenario Lab ever needs
to fork live company state, we need branch/diff/merge semantics for rows.
Dolt is the most complete existing answer to that problem; this note extracts
what transfers and what must NOT be copied.

## 2. The load-bearing storage ideas (prolly trees)

- **PK-sorted content-defined chunking.** Tables are stored as PK-ordered row
  streams cut into ~4KB chunks by a rolling hash computed over *keys only*, so
  editing a value never moves chunk boundaries. Chunks are content-addressed;
  interior nodes reference children by hash; the root hash commits to the whole
  table (and the schema).
- **History independence.** The same logical rows always produce the same tree
  regardless of write order — equal content ⇒ equal root hash. This is what
  makes "did anything change?" an O(1) hash compare.
- **Structural sharing ⇒ O(diff) everything.** Diff walks two trees and prunes
  hash-equal subtrees; storing N versions costs base + Σ(diffs). Measured
  (§6): two full versions of a 15MB dataset fit in 5.5MB after GC, and a
  32-row diff over 500 large-JSON rows computed in ~85ms.
- **PK discipline determines cost.** Monotonic PKs (ledger-style) touch only
  the rightmost spine on append — near-minimal churn. Random UUIDv4 PKs
  scatter edits across chunks. Keyless tables degrade to multiset semantics —
  never use them for anything merged.

Transfer: if we ever build branchable rows over Postgres, the minimum viable
skeleton is (a) content-hash row identity per dataset/table version, (b) a
PK-ordered Merkle summary so version compare and diff don't scan, (c) an
append-only version graph. That is "a poor man's prolly leaf layer" and is
likely sufficient — we do not need the full tree unless datasets get large.

## 3. Merge semantics: what we measured, and the one rule that matters

Dolt merges are three-way and **cell-level** per (PK, column). Local results
(Dolt 2.2.2):

| Experiment | Result |
| --- | --- |
| Append-only log, disjoint PKs on two branches | merges CLEAN |
| Same PK inserted on both branches, different payload | conflict, surfaced as rows in `dolt_conflicts_<table>` (`base_*`/`our_*`/`their_*`), resolved by DML |
| Balance 100; both branches independently apply +10 (both write 110) | **merges SILENTLY to 110 — not 120** |
| Same cell, different resulting values (115 vs 130) | conflict |

The third row is the design lesson: **cell-level merge is set reconciliation,
not transactional replay.** Two branches that each performed a valid
transaction merge to a state as if only one happened, with no conflict raised.
Any derived/aggregate/settlement table merged cell-wise will be silently wrong
by construction.

**Rule for our fork ledger, if it ever grows data branching:**
branch and merge only append-only event logs (safe when PKs cannot collide —
content-hash IDs, UUIDv7, or branch-scoped ranges; never sequences), then
**re-derive** all settlement/derived state on the merged log. Never merge
state cells. This composes perfectly with what we already have: task terminal
settlement is already append-only + set-once, and the fork ledger already
treats branches as append-only history.

Two more transferable facts:

- **"Merged clean" ≠ "invariants hold."** Dolt routes post-merge FK/unique/
  check violations to a separate `dolt_constraint_violations` channel — a merge
  of two individually-valid branches can violate constraints on union. A
  branchable-state seam needs both gates (conflicts AND invariant re-check),
  which for us maps naturally onto the existing evidence-gate machinery.
- **Conflicts-as-queryable-rows** (not text markers) is the right interface for
  Gate-style adjudication: the Gate already judges branches; conflict rows are
  exactly the evidence shape it could consume.

## 4. What a minimal branchable-state seam for Scenario Lab would require

1. Scope: an explicit allowlist of **event-log tables** that fork (everything
   else is derived and re-computed per branch). No cell-merge surface at all.
2. Branch identity: reuse the fork ledger — a scenario branch is a fork row
   whose `workspace_slug` analog is a data-branch ID stamped into every
   branched row (branch-scoped PK ranges or (branch_id, event_id) keys).
3. Pinning: scenario reads resolve through (branch_id, as-of version); the
   base branch stays immutable for the scenario's lifetime (snapshot
   isolation, which Postgres gives us cheaply via the existing append-only
   pattern + a high-water-mark sequence per branch — no engine change).
4. Settlement: merging a scenario back is: append the surviving branch's
   events onto main (disjoint-PK guarantee makes this conflict-free), then
   re-derive state, then run invariant gates. Losing branches archive, as the
   fork ledger already does for execution.

Nothing here requires adopting Dolt. It requires copying its discipline.

## 5. Where our eval data actually lives today (gap analysis)

- `company_eval_packs` + `recorded_fixtures` JSONB (Postgres): pack content is
  mutable in place; `company_eval_runs.scorer_version` pins the **harness** git
  sha but nothing pins the **pack/fixture content** an eval ran against.
- Retrieval benchmark: `external/LongMemEval/` (15MB JSON, its own git repo),
  pooled-distractor construction in `src/eval/` (`longmemeval_bench.rs`,
  `full_blend_bench.rs`), predictions under `runs/` (gitignored — no
  provenance).
- Scenario Lab fixtures: JSONB blobs on `company_scenarios`, versionless.

The reproducibility gap is real but narrow: eval runs cannot prove *which
dataset bytes* they ran on. That needs a content hash recorded per run — with
or without Dolt.

## 6. Sidecar trial verdict (bead m7e)

Measured on the real LongMemEval oracle (500 rows, 15MB source JSON), v1 =
as-shipped, v2 = curation edit (25 retyped, 5 dropped, 2 added):

| Property | Result |
| --- | --- |
| Store size, both full versions, post-GC | 5.5MB (vs 15MB raw source) |
| `dolt_diff('lme-v1','lme-v2', …)` typed counts | exact (25/5/2), ~85ms |
| `AS OF '<tag>'` pinned reads while HEAD advances | correct at both tags |
| Import path | JSON `{rows:[…]}` via `dolt table import`, no code |

Operational notes: single Apache-2.0 Go binary; MySQL wire (Rust `mysql`/
sqlx-mysql work); since v1.81.10 Dolt can push/pull data to a plain **Git
remote**, so datasets could live beside code with zero new infrastructure.
Shallow clone is documented for branch/tag tips → CI must pin by **tag**, not
bare hash. CLI hashes are ANSI-colorized even when piped — scripts must read
`commit_hash` from the `dolt_log` system table. Doltgres (PG wire) declares
its production 1.0 gate 2026-08-06 at ~3.3× Postgres latency, no extensions —
not a candidate yet.

**Verdict: qualified GO, smallest possible footprint.**

- GO for **file-independent, row-shaped, multi-version** corpora — the
  retrieval-benchmark family (curated LongMemEval variants, pooled-distractor
  sets) — as a Dolt repo pushed to a Git remote, pinned by tag, read by eval
  harnesses over the MySQL wire or exported to JSONL at a pinned tag. Every
  claimed property was measured, not assumed.
- NO-GO for replacing anything in Postgres: eval packs, scorecards, and
  Scenario Lab fixtures stay where they are. Their gap is closed by the
  cheaper move: add a content-hash column stamped into each eval run
  (dataset_version pinning inside Postgres), which we should do regardless.
- Escape path (anti-lock-in): datasets round-trip losslessly to JSONL
  (`dolt table export` / the same import path used here); no query surface
  beyond vanilla SQL is used; the Git-remote storage means the escape is
  `git clone` + export. Adopting Doltgres is explicitly deferred until well
  after its 1.0 proves out.

## 7. Explicit non-goals

- No Dolt/Doltgres as a runtime dependency of Company OS.
- No cell-level merge surface anywhere in our stack, ever (§3).
- No migration of Postgres-resident eval/governance tables.
