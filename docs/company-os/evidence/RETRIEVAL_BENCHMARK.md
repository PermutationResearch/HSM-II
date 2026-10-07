# Retrieval benchmark — dumb hybrid vs. its parts

Bead `hsm-memory-retrieval-benchmark-1lq` · measured 2026-07-20

> **Superseded full-blend numbers.** The "full blend" row measured on
> 2026-07-23 (recall@10 0.1784) predates the adaptive retrieval controller
> (bead `hsm-adaptive-retrieval-controller-49z2`, 2026-08-04). Read
> "Adaptive controller re-measurement (2026-08-04)" and "Router policy v2
> (2026-09-06)" at the end of this document before quoting any full-blend
> figure. The 2026-07-23 arms remain valid as the two-channel baselines.

## Question

Does the "dumb hybrid" recipe (FTS5 BM25 + dense vectors) beat BM25 alone, and
by enough to justify the embedding cost — before comparing it to HSM-II's own
embedding + context + graph-centrality blend?

## Task (read this before quoting any number)

The only vendored LongMemEval variant is `longmemeval_oracle.json`, where each
question's haystack **is** its answer set (verified 50/50 sampled), so recall@k
would be trivially 1.0. The harness therefore **pools all 940 distinct sessions
across the 500 questions into one corpus** and asks each question to find its
own answer sessions among the rest as distractors — the same task shape as the
upstream `_s`/`_m` variants, built deterministically from what is present.

**These numbers are NOT comparable to published LongMemEval scores.** They are
comparable *between the arms measured here*, which is exactly what the
adopt/reject decision needs. Random-ranking recall@10 over this corpus is
0.0106, so every real arm below beats random by ~50–70×.

Embedder for the vector arms: local Ollama `qwen3-embedding:0.6b` (1024-dim),
inputs **head-truncated to 2000 chars** (the 0.6b runner dies on longer inputs
under memory pressure). This is a *weak* semantic signal — a small model over
session heads, not full sessions. Fusion is min-max normalized per arm.

## Results (500 queries, 940 sessions)

Two fusion methods are compared on the *same* two channels: **min-max** score
fusion (the "dumb hybrid" recipe) and **weighted Reciprocal Rank Fusion**, which
is HSM-II's own primitive — `company_memory_hybrid::reciprocal_rank_fusion_weighted`,
imported and run as production code, not reimplemented.

| Arm | fusion | weights (sem/kw) | r@1 | r@5 | r@10 | r@20 | hit@10 |
|---|---|---|---|---|---|---|---|
| BM25 only | — | 0.0 / 1.0 | 0.3226 | 0.6335 | 0.7315 | 0.8066 | 0.8360 |
| semantic only | — | 1.0 / 0.0 | 0.2483 | 0.4266 | 0.4933 | 0.5725 | 0.6260 |
| hybrid 70/30 | min-max | 0.7 / 0.3 | 0.2971 | 0.5868 | 0.6873 | 0.7842 | 0.8000 |
| **hybrid 30/70** | **min-max** | **0.3 / 0.7** | **0.3301** | **0.6503** | **0.7517** | **0.8231** | **0.8460** |
| rrf 70/30 | HSM-II RRF | 0.7 / 0.3 | 0.2846 | 0.5167 | 0.6133 | 0.7168 | 0.7400 |
| rrf 30/70 | HSM-II RRF | 0.3 / 0.7 | 0.2906 | 0.5951 | 0.7242 | 0.8212 | 0.8200 |

Artifacts: `runs/retrieval_bench_{bm25,semantic,hybrid_70_30,hybrid_30_70,rrf_70_30,rrf_30_70}.json`
(each carries the embedder model, dimensions, `max_chars`, fusion, and wall times).

## Cost / latency

- **Embedding (index-time, one-off):** 300 s wall to embed 1440 texts locally
  (940 sessions + 500 queries) on `qwen3-embedding:0.6b`; free (local). Plus
  1024 floats/session of vector storage.
- **Retrieval:** ~16.6 s for 500 queries over 940 sessions in-memory for every
  vector arm; BM25 alone is FTS5-only with no vector cost. Per-query cost is
  negligible for all arms at this scale.

So the hybrid's marginal cost over BM25 is the embedding compute + vector
storage; its marginal benefit is the recall lift below.

## Verdict for the dumb-hybrid family

- **Reject semantic-only.** With this embedder it is the weakest arm —
  worse than BM25 at every cutoff.
- **Reject the semantic-heavy 70/30 default.** It is *worse than BM25*: a weak
  semantic signal weighted at 0.7 drags the fusion below the keyword baseline.
  If the recipe is adopted with semantic-dominant weights, it is a regression.
- **Hybridize keyword-dominant (~30/70).** This is the only arm that beats
  BM25, and it does so at every cutoff (r@10 0.7517 vs 0.7315, r@1 0.3301 vs
  0.3226, hit@10 0.8460 vs 0.8360). A modest but consistent lift: even a weak
  local embedder adds value when *subordinated* to BM25.

**Caveat that bounds this conclusion:** the semantic ceiling here is depressed
by the 0.6b model over 2000-char heads. A stronger embedder and/or full-session
embeddings would raise the semantic and hybrid arms and could shift the optimal
weight upward. The direction of the finding (keyword-dominant fusion wins with a
weak embedder; semantic-heavy loses) is robust; the exact crossover weight is
embedder-dependent.

## Fusion method: min-max vs HSM-II's RRF

- **Min-max beats RRF at both weightings** (r@10 0.7517 vs 0.7242 keyword-dominant;
  0.6873 vs 0.6133 semantic-heavy), and RRF costs ~1.7× the retrieval wall time
  here because both channels must be ranked to depth before fusing.
- **RRF keyword-dominant (0.7242) does not beat BM25 alone (0.7315).** On this
  task only min-max 30/70 clears the keyword baseline.
- **Why this is the expected shape, not a bug:** RRF is deliberately rank-only —
  it throws away score magnitude so heterogeneous, non-comparable channels can be
  combined safely. That is exactly the wrong trade when one channel (BM25) is
  well-calibrated and the other (a 0.6b embedder over truncated heads) is weak:
  min-max keeps the magnitude information that says "the keyword hit is much
  stronger than the vector hit."
- **The caveat that matters:** this measures RRF in a **two-channel** setup.
  HSM-II uses it across *more* channels (context, lineage, centrality signals),
  which is the regime RRF is designed for. Nothing here says RRF is the wrong
  choice inside the full blend — only that, for fusing these two channels with a
  weak embedder, min-max wins.

## Still open on the bead

> **Historical (as of the 2026-07-20 measurement).** The full-blend head-to-head
> through the Postgres-scoped write and retrieval path was measured afterwards:
> see "Full HSM-II blend measurement (2026-07-23)", "Adaptive controller
> re-measurement (2026-08-04)", and "Router policy v2 (2026-09-06)" below.
> Context signals, graph centrality, and chunk lineage are still not measured
> as separate channels.

One component of the HSM-II side — its **fusion primitive** — is now measured
above. The rest is not: **context signals, graph centrality, chunk lineage and
the Postgres-scoped retrieval surfaces** are untouched, because reaching them
means ingesting this corpus as scoped company memories (a separate adapter arc,
not a benchmark change). `/dream` consolidation is likewise unmeasured.

So the honest state is: the dumb-hybrid family is fully characterized, HSM-II's
fusion has been isolated and compared, and the *full* blend head-to-head still
requires the ingestion adapter.

## Decision (2026-07-23, closes the benchmark bead)

**Hybridize, keyword-dominant:** adopt the 30/70 (keyword/semantic) MIN-MAX
hybrid — the only measured arm that beats BM25 alone on this task — and reject
semantic-only, semantic-heavy weights, and RRF for this two-channel
configuration (slower and never better here; see the fusion caveat above for
why this does not indict RRF inside the full many-channel blend).

Follow-ups filed per the acceptance criteria:

- `hsm-adopt-minmax-hybrid-retrieval-mfp` — adopt the 30/70 min-max default in
  the recipe surface (BM25-only stays as the zero-cost fallback).
  **ADOPTED 2026-07-23:** `HybridWeights::default()` in
  `src/eval/hybrid_retrieval.rs` is now `semantic: 0.30 / keyword: 0.70`
  (min-max fusion), with `HybridWeights::keyword_only()` as the selectable
  zero-embedding-cost BM25 fallback (the benchmark's keyword arms use it).
  The measured regime carried by the default's documentation: local
  `qwen3-embedding:0.6b` embeddings over 2000-char session heads.
- `hsm-full-blend-retrieval-ingestion-oe3` — the ingestion arc measuring the
  full Postgres-coupled HSM-II blend and the `/dream` consolidation pass on
  the identical corpus, which this benchmark could not reach and explicitly
  leaves open.

## Full HSM-II blend measurement (2026-07-23, closes the oe3 ingestion arc)

Harness: `src/eval/full_blend_bench.rs` (gated on `HSM_RUN_FULL_BLEND_BENCH`
+ live `HSM_COMPANY_OS_DATABASE_URL` + local Ollama). The pooled corpus was
ingested as `shared`-scope memories under a throwaway eval company through the
canonical write path (PII minimization applied), with the production chunk
substrate (memory_artifacts + memory_chunks, production character chunker,
per-chunk derived L0/L1 summaries, live chunk embeddings) and the SAME
per-session artifact vectors as the other arms injected at entry level
(MRL-truncated 1024→768 for pgvector). All 500 queries then ran through
`hybrid_search_memory_debug` (default weights, `l0_l1` surface, limit 200),
before and after `intelligence_operator::dream_routing_tick`.

| arm | recall@1 | recall@5 | recall@10 | recall@20 | hit@10 | wall |
|---|---|---|---|---|---|---|
| full blend (production, many-channel RRF) | 0.0980 | 0.1481 | **0.1784** | 0.1974 | 0.2020 | 231s/500q |
| full blend after `/dream` tick | 0.0980 | 0.1481 | 0.1784 | 0.1974 | 0.2020 | 233s/500q |
| (best 2-channel arm: min-max 30/70) | 0.3301 | 0.6503 | 0.7517 | 0.8231 | 0.8460 | — |
| (BM25 alone) | — | — | 0.7315 | — | 0.8360 | — |

Artifact: `runs/retrieval_bench_full_blend.json`.

**The RRF-in-many-channels question is answered, and not kindly.** On this
single-shot recall task the production blend reaches barely a quarter of the
recall of plain BM25 over full session text. The shape (strong recall@1
0.098, shallow gains after) plus the channel probe pins the causes:

1. **Non-informative channels at material weight.** Recency (0.45) and
   temporal (0.65) always fire and carry no signal for this corpus, jointly
   out-weighting the one good channel (vector, 0.9). RRF fuses ranks, so two
   full-length noise rankings systematically dilute the informative one.
2. **Chunk-AND FTS.** Postgres `plainto_tsquery` ANDs all non-stop terms of a
   natural-language question and must find them inside one 1600-char chunk's
   L0/L1 summaries — sparse but precise (it drives the decent recall@1).
   FTS5-over-full-session-text in the 2-channel arms has no such handicap.
3. **`l0_l1` surface.** Both FTS and stored vectors work on title+summaries
   at this surface; summaries are heads, so mid-session content is invisible
   to FTS (entry vectors used the 2000-char-head artifact embeddings, the
   same information the 2-channel semantic arm had).

The `/dream` routing tick was a measured no-op for retrieval on this corpus:
it consolidates persona task statistics, none of which exist for the eval
tenant. A memory-content consolidation pass remains unmeasured because none
exists today.

**Measurement integrity note.** Two earlier full runs were invalid and their
numbers (0.0285, 0.0642 recall@10) must not be cited: the first ingested no
chunks (the blend's FTS channel is chunk-based), and the second was scrambled
by a production bug — `cache_weave_matches_for_prompt` ran inside the ranked
search since 2026-06-30, replacing fused relevance order with an
alphabetical-by-source sort for every consumer (Console memory search, agent
context selection). Fixed in `2a27e34`; the probe test in
`full_blend_bench.rs` now pins answer-on-top behavior. Chasing the second
run's stall also surfaced and fixed an embedding-cache eviction deadlock
(`8a2d06d`).

Follow-up candidates (not filed as beads here): re-weight or gate the
recency/temporal channels when the query carries no temporal intent; consider
a `Full`-surface FTS option with OR/websearch semantics; measure again after
either change.

## Adaptive controller re-measurement (2026-08-04, policy `adaptive-retrieval-v1`)

Bead `hsm-adaptive-retrieval-controller-49z2` landed the controller on
2026-08-04 and re-ran `hsm_full_blend_gate` over the identical pooled corpus.
The artifact `runs/retrieval_bench_full_blend.json` was overwritten that day;
this document was not updated until 2026-09-06, so the 0.1784 figure above
was quoted for a month after it stopped being true.

What changed in code against the three causes above:

1. **Noise channels.** Temporal and recency channels admitted only on a
   temporal signal (`src/company_os/adaptive_retrieval.rs`); lexical + dense
   fused by min-max convex combination (keyword 0.70 / semantic 0.30,
   `HSM_MEMORY_FUSION_WEIGHT_LEXICAL/DENSE`); weighted RRF kept only as a
   second stage over the enabled time/community channels.
2. **Strict AND.** `websearch_to_tsquery` OR semantics for every intent
   except global synthesis (`LexicalMode::WebsearchOr`).
3. **Summaries, not bodies.** `RetrievalSurface::Full` for every intent
   except global synthesis.

| arm | recall@1 | recall@5 | recall@10 | recall@20 | hit@10 |
|---|---|---|---|---|---|
| exact route (lexical only, forced) | 0.3223 | 0.6360 | 0.7315 | 0.8066 | 0.8360 |
| semantic route (min-max 0.7/0.3, forced) | 0.3301 | 0.6513 | 0.7517 | 0.8231 | 0.8460 |
| auto route (classifier v1, production default) | 0.2800 | 0.5156 | **0.6009** | 0.7243 | 0.6820 |
| stored-text reference, body only (30/70) | 0.3269 | 0.6491 | 0.7367 | 0.8141 | 0.8400 |
| stored-text reference, all indexed fields (30/70) | 0.3426 | 0.6631 | 0.7380 | 0.8193 | 0.8400 |

The forced routes reproduce the two-channel baselines exactly, so causes 2
and 3 were closed by the controller and the stored text lost nothing. The
auto route, which is what production runs when `HSM_MEMORY_RETRIEVAL_PATH`
is unset, stayed below the BM25 baseline, and the gate asserted no floor on
it: the number was printed and ignored.

## Router policy v2 (2026-09-06)

**Cause.** The offline route trace (`HSM_FULL_BLEND_ROUTES_ONLY=1
target/debug/hsm_full_blend_gate`, no database) routes the 500 questions as
exact_factual 169, semantic 211, temporal 117, research 2, global_synthesis 1.
Under v1 the 117 temporal-phrase questions ("first", "before", "since",
"after", "latest", "last month", ...) admitted the recency and temporal
channels with no anchor date. Without a filter, recency is `ORDER BY
updated_at DESC` and temporal anchors at `now()`: both rank by ingestion
order, and the second-stage RRF let them inject candidates the content
channels never scored. Cause 1 had survived inside one route.

**Change** (`ADAPTIVE_RETRIEVAL_POLICY_VERSION = "adaptive-retrieval-v2"`):
the temporal and recency channels are admitted only behind an explicit
bitemporal filter (`valid_at`, document or event date range). A temporal
phrase alone keeps the `temporal` intent for telemetry, records reason code
`temporal_phrase_without_filter_ranks_on_content` on both skipped channels
(catalogued in `REASON_CODE_CATALOG.v1.json`), zeroes the temporal budget,
and ranks on content. Literature: Jones & Diaz 2007 (ACM TOIS, content-only
ranking for atemporal query profiles), Efron & Golovchinsky 2011 (SIGIR),
Campos et al. 2014 (ACM CSUR), and LongMemEval's time-aware expansion, which
helps only with a strong time-range extractor.

| arm | recall@1 | recall@5 | recall@10 | recall@20 | hit@10 |
|---|---|---|---|---|---|
| exact route (forced) | 0.3206 | 0.6355 | 0.7315 | 0.8066 | 0.8360 |
| semantic route (forced) | 0.3301 | 0.6513 | 0.7517 | 0.8231 | 0.8460 |
| auto route (classifier v2, production default) | 0.3301 | 0.6455 | **0.7399** | 0.8154 | **0.8440** |

recall@1 and recall@5 of the exact route move by tie order between runs
(memory ids are minted per eval company); every gated cutoff reproduces
exactly. Auto-route breakdown, new in the artifact as
`auto_metrics_by_route`:

| auto route | queries | recall@10 | hit@10 |
|---|---|---|---|
| exact_factual (lexical only) | 169 | 0.7250 | 0.8698 |
| semantic | 211 | 0.7307 | 0.7773 |
| temporal (content only under v2) | 117 | 0.7799 | 0.9231 |
| research | 2 | 0.7500 | 1.0000 |
| global_synthesis | 1 | 0.5000 | 1.0000 |

A confirmation run the same day reproduced every route except the single
`global_synthesis` question, whose community-summary ranking moved from
0.50 to 0.25 recall@10 (auto 0.7394 / 0.8440); that route is not
reproducible run to run and is 1/500 of the partition.

**Gate changes** (`src/bin/hsm_full_blend_gate.rs`,
`src/eval/full_blend_bench.rs`): the auto route now has floors
(`AUTO_RECALL_AT_10_FLOOR` 0.7379, `AUTO_HIT_AT_10_FLOOR` 0.8420: the
recorded 0.7399 / 0.8440 minus one query-swing of 0.0020 for the
non-reproducible global question; ratchets, never lowered without a
recorded reason); the artifact carries
`auto_route_distribution` and `auto_metrics_by_route`; per-question traces
(intent, matched signals, admitted channels, skip reasons) are written to
`runs/retrieval_bench_auto_routes.json`; `HSM_FULL_BLEND_ROUTES_ONLY=1`
prints the routing without a database.

**Verification recorded for v2.** `cargo check --lib --bin
hsm_full_blend_gate --test adaptive_retrieval_routing` clean;
`cargo test --test adaptive_retrieval_routing` 2/2 (public-seam policy
test); live gate against local Postgres passed every floor (exact
0.7315/0.8360, semantic 0.7517, auto 0.7399/0.8440 and 0.7394/0.8440 on the
confirmation run) with the eval company deleted afterwards. The inline unit tests in `adaptive_retrieval.rs` were
rewritten to the v2 policy but were **not executed** in that session: the
root test link needs more free disk than the machine had, so run
`bash scripts/cargo-reliable.sh test --lib adaptive_retrieval` before
relying on them.

**Remaining gap and next candidates, filed as beads:**

- The auto route still trails always-semantic by 0.0118 recall@10 because
  169 factual-prefix questions ("what is the name of ...") run lexical-only;
  score every arm per auto route and decide whether they keep dense retrieval:
  `hsm-retrieval-factual-prefix-route-measure-zssj` (Bendersky & Croft 2008
  verbose-query weighting; BM25-capable engine only if lexical parity is
  insufficient afterwards).
- Explicit-filter temporal queries still fuse time by second-stage RRF
  injection; convert to a boost over the content-fused list and measure with
  anchored questions: `hsm-retrieval-temporal-boost-not-vote-7zqb`.
- Fact-augmented keys and contextual chunk prefixes, bodies kept as the
  value: `hsm-retrieval-fact-keys-contextual-chunks-ovgw` (LongMemEval;
  Anthropic 2024; RAPTOR).
- Chunk-level dense scoring with MaxP aggregation and a stronger embedder or
  late chunking; the semantic ceiling is still the 0.6b head-truncated
  embedding: `hsm-retrieval-chunk-maxp-dense-x0n9` (Dai & Callan 2019;
  Günther et al. 2024).

Sources: Bruch, Gai & Ingber 2023 <https://arxiv.org/abs/2210.11934>;
LongMemEval <https://arxiv.org/abs/2410.10813>; Jones & Diaz 2007
<https://841.io/doc/temporal-profiles-journal.pdf>; Campos et al. 2014
<https://dias.users.greyc.fr/publications/cs2014.pdf>; Dai & Callan 2019
<https://arxiv.org/abs/1905.09217>; RAPTOR <https://arxiv.org/abs/2401.18059>;
Contextual Retrieval <https://www.anthropic.com/news/contextual-retrieval>;
Late Chunking <https://arxiv.org/abs/2409.04701>; PostgreSQL text search
controls <https://www.postgresql.org/docs/current/textsearch-controls.html>.
