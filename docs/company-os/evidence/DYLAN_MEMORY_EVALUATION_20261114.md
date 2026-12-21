# DYLAN memory retrieval: preliminary evaluation

Measured 2026-11-14. This is a vector-index experiment, not a benchmark of
Company OS's complete memory search or a production adoption decision.

## Follow-up: Company OS PostgreSQL query versus DYLAN

Later on 2026-11-14, a follow-up ran the **SQL text extracted directly from
`entry_vector_scored_ids`** against an isolated PostgreSQL 16 / pgvector 0.8.4
fixture, alongside the authors' DYLAN CLI at commit
`250a52390005e500548ca6b4cf82b3bfab7e550a`. The actual Company OS Rust runtime,
its full-precision in-memory vector cache, HTTP layer, and hybrid ranking were
not run. The fixture supplies simplified tables and stubbed digest/ancestry
functions, one synthetic company and shared scope; it is not an authorization,
freshness, temporal, or project-ancestry test. The query source file SHA-256 was
`50814339cb0b7de18f5ce706dd3003bde17818d18ed5509f431722de0b7dc27d`.

The experiment used 940 public pooled LongMemEval session vectors and 500
pre-embedded questions, truncated from 1024 to 768 dimensions and normalized.
Each vector received synthetic group labels. The matching PostgreSQL context or
entity filter and DYLAN label selected all, roughly 10%, or roughly 1% of the
vectors. Each filtered query's group was chosen from its first judged answer:
this is convenient for neighbor testing but **not a realistic or independent
relevance evaluation**. The 1% groups have only 9–10 candidates, so top-10
agreement there is nearly trivial. No filters were derived from actual company
metadata. There was no pgvector ANN index on the fixture.

| Filter | PostgreSQL p50 / p95 per query | DYLAN ef 32 neighbor recall@10 | DYLAN ef 128 neighbor recall@10 |
| --- | ---: | ---: | ---: |
| All | 0.934 / 1.541 ms | 99.28% | 99.86% |
| Approximately 10% | 0.281 / 0.402 ms | 99.98% | 100% |
| Approximately 1% | 0.208 / 0.341 ms | 100% | 100% |

Recall here is top-k set overlap with the PostgreSQL query. Even DYLAN's exact
scan had 99.88% overlap on the unfiltered slice; numerical behavior and ties
were not separately diagnosed. For the unfiltered judged questions, PostgreSQL
and DYLAN exact each had answer recall@10 0.4864; DYLAN ef 128 had 0.4854.
These are vector-only results, not quality scores for the full memory search.

PostgreSQL p50/p95 are from 500 individual `psql` executions in one session;
DYLAN timings in the [aggregate results](dylan-pg-vector-20261114.json) are
batch process times including index loading and output writes. They do not
include embedding generation, equivalent request overhead, index maintenance,
or concurrency, so **do not use them as a speedup comparison**. DYLAN index
construction took 0.353 seconds for this tiny dataset. The test was on macOS
ARM64, outside the authors' documented Linux/GCC support.

Reproduce with [the isolated runner](../../../scripts/company-os-dylan-pg-bench.py):

```bash
python3 scripts/company-os-dylan-pg-bench.py \
  --dylan /path/to/dylan \
  --postgres-bin /opt/homebrew/opt/postgresql@16/bin \
  --embeddings runs/longmemeval_embeddings.json \
  --corpus external/LongMemEval/data/longmemeval_oracle.json \
  --output /private/tmp/dylan-pg-results.json
```

The runner creates its own temporary database cluster and Unix socket, has no
network listener, and stops and removes that cluster after the run. The results
file must not already exist. No live company database was accessed.

**Full-search comparison remains open.** Company OS has no DYLAN dense-candidate
adapter to substitute into `hybrid_search_memory_debug`, and the existing full
blend gate cannot compare that candidate. An offline Cargo dependency resolution
attempt also failed because `addr2line v0.25.1` was not cached. A meaningful
end-to-end test needs a reviewable experimental adapter and the same frozen,
company-scoped workload through the complete baseline and candidate paths.
Do not treat the component results as a deployment recommendation.

## Integration hypothesis

Company OS's `company_memory_search` uses the hybrid path in
`src/company_os/company_memory_hybrid.rs`: lexical and dense candidates, with
additional signals admitted by the retrieval controller. PostgreSQL remains
the authoritative source of memory and scope. DYLAN could be evaluated as a
derived candidate generator for the dense channel, followed by authoritative
tenant/scope, retention, and freshness checks and the existing fusion and
ranking. Labels are search predicates, not an authorization mechanism. The
current system uses cosine distance (`<=>`); DYLAN uses squared L2, so this
experiment unit-normalizes both stored and query vectors after truncation to
768 dimensions. This makes exact L2 and cosine rankings equivalent for
nonzero vectors, subject to floating-point ties.

The authors' [paper](https://arxiv.org/pdf/2611.12539) describes a
label-filtered in-memory graph index; their
[research implementation](https://github.com/CUHK-DBGroup/DYLAN) documents
Linux/GCC as its supported environment. The inspected repository did not list
a license file; check permission and dependency licenses before distributing or
integrating it. Its C++ implementation, index lifecycle, metric conversion,
and index-to-authority consistency require further engineering.

## Small offline probe

- Authors' source commit: `250a52390005e500548ca6b4cf82b3bfab7e550a`.
- Host: macOS ARM64, AppleClang, portable non-x86 SIMD configuration, installed
  OpenMP. This is outside the implementation's documented supported platform.
- Data: `runs/longmemeval_embeddings.json`, SHA-256
  `e2a6fb9b86fff05685204752b37c5383492937d49487b4ca0734c920c02d321b`;
  940 session vectors and 500 query vectors, 1024 dimensions truncated to 768
  then unit-normalized. Labels were assigned synthetically by row modulo ten;
  each query searched one group of about 94 vectors. They are not real Company
  OS metadata, permissions, or judged relevance labels.
- Index: 3,459,647 bytes on disk; CLI build took 0.787 s including process
  startup and file I/O. Query numbers below are batch wall times for 500 queries,
  including CLI startup, index load, and output writes; median of three runs
  after a warm-up. This is not per-request service latency or a throughput test.

| DYLAN CLI mode | Median batch | Recall@10 against exact filtered vector top 10 |
| --- | ---: | ---: |
| Exact scan | 74.3 ms | Reference |
| Approximate, ef 32 | 83.4 ms | 0.9992 |
| Approximate, ef 64 | 82.6 ms | 0.9998 |
| Approximate, ef 128 | 80.2 ms | 1.0000 |

Timing varied noticeably on this small dataset. A separate preliminary run
produced different batch timings; no speedup or slowdown conclusion is
supported. Recall here measures agreement with exact *vector neighbors*, not
answer relevance or user-visible search quality. It does not measure DYLAN
versus Postgres, Company's hybrid search, update/delete behavior, or
authorization. The existing historical end-to-end baseline and its important
qualifications are in [RETRIEVAL_BENCHMARK.md](RETRIEVAL_BENCHMARK.md); its
numbers cannot be compared directly with this filtered-vector probe.

Reproduce, after separately obtaining and building the authors' CLI:

```bash
python3 scripts/dylan-memory-eval.py \
  --dylan /path/to/dylan \
  --embeddings runs/longmemeval_embeddings.json
```

The runner writes only into an automatically removed temporary directory and
prints aggregate results. Exact timings depend on hardware and load. No live
memory data was read or modified.

## What remains before a decision

Local PostgreSQL ports 5432 and 55432 were unavailable and Docker's daemon was
unavailable during this probe; no full production-path comparison ran. In an
isolated PostgreSQL environment, use the same frozen, appropriately scoped
dataset and query embeddings for: (1) the current `hybrid_search_memory_debug`
route and (2) a candidate that substitutes DYLAN's dense candidates while
retaining all other stages. Record index build/update costs and memory, p50/p95
end-to-end latency, filtered exact-neighbor recall, judged memory relevance,
and scope/retention/freshness outcomes across realistic filter selectivities.
Include inserts, edits, and deletes. Compare held-out queries and identical
embedding spaces and surfaces. Do not infer production benefit from the probe
or promote a candidate without the existing review and governance gates.
