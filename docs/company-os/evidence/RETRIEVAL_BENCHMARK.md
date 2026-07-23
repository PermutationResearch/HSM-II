# Retrieval benchmark — dumb hybrid vs. its parts

Bead `hsm-memory-retrieval-benchmark-1lq` · measured 2026-07-20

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
