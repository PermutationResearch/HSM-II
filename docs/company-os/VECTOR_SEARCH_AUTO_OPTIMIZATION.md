# Vector search auto-optimization

**Status:** measurement and proposal substrate implemented; no automatic index
mutation and no production candidate comparison completed.

## Decision

Company OS will adopt the useful part of Amazon OpenSearch Service
auto-optimize: compare multiple vector-index configurations against an explicit
quality, latency, build-time, and memory contract. It will not move the Company
OS source of truth out of PostgreSQL and it will not let a benchmark apply DDL.

The architecture is:

```text
PostgreSQL Company OS (authority)
    -> tenant-scoped id + vector Parquet snapshot (derived, mode 0600)
    -> candidate builders and query benchmark
       (pgvector IVFFlat/HNSW first; OpenSearch may be another sink)
    -> deterministic Pareto report and one proposal
    -> human-reviewed maintenance change
    -> repeat benchmark and canonical retrieval gate
```

Any search sink returns candidate memory IDs only. PostgreSQL must re-apply the
current tenant, scope, retention, and authorization filters before content is
returned. The Parquet projection deliberately excludes titles, bodies,
summaries, and tool payloads. It is a reproducible measurement corpus, not a
memory database and not verification evidence.

## What the AWS feature actually does

The AWS post published 2025-12-08 describes a managed experiment, usually
finishing in 30–60 minutes for datasets with more than one million vectors. The
job evaluates HNSW parameters (`m`, `ef_construction`, `ef_search`), engine,
quantization/compression, and memory- versus disk-optimized configurations
against operator-supplied recall and latency requirements. It produces several
recommendations; the operator chooses a trade-off and starts a separate vector
ingestion pipeline. The article reports examples with 50.7–75% estimated cost
savings and recall changes from +0.9% to +8.4% versus defaults. GPU acceleration
for the later index build is a separate OpenSearch 3.1+ capability.

The post does **not** mention Parquet. It says the ingestion pipeline can use an
Amazon S3 data source. Company OS uses Parquet here because a typed columnar
snapshot is a good offline carrier for vectors and digests; that is our design,
not an AWS claim.

Source: [Auto-optimize your Amazon OpenSearch Service vector database](https://aws.amazon.com/blogs/big-data/auto-optimize-your-amazon-opensearch-service-vector-database/).

## Current measured state

Read-only inventory on 2026-09-15 found:

| Signal | Current value |
|---|---:|
| `company_memory_entries_stored` rows | 182,473 |
| rows with `embedding_vec` | 55,236 |
| embedding coverage | 30.27% |
| companies | 30 |
| stored-entry relation size | 1,563 MB |
| entry IVFFlat index | 294 MB, `idx_scan = 0` in current stats window |
| chunk IVFFlat index | 40 MB, `idx_scan = 0` in current stats window |
| pgvector | 0.8.4 |
| stored vector width | 768 |

The largest three tenants have 47.09%, 45.37%, and 11.73% embedding coverage.
This means Company OS is not ready to claim index optimization: a benchmark over
only the embedded minority can improve ANN numbers while silently reducing
whole-corpus retrieval coverage. `idx_scan = 0` is a statistics-window signal,
not proof that an index is permanently unused.

The checked-in optimizer therefore requires 95% embedding coverage and the
existing end-to-end retrieval quality ratchets (`retrieval_recall@10 >= 0.7379`,
`retrieval_hit@10 >= 0.842`). ANN recall is a separate measurement: it compares
an approximate index's neighbors with an exact vector-search baseline. Its floor
and the p95 latency ceiling are intentionally `null` today because no approved,
evidence-backed values were found. Both must be set before the tool can make a
recommendation.

## Implemented surface

[`scripts/company_os_vector_optimizer.py`](../../scripts/company_os_vector_optimizer.py)
has three commands:

```bash
# Read one tenant's current coverage. The URL is read from the named variable
# and is never written to a report.
python3 scripts/company_os_vector_optimizer.py inventory \
  --company-id "$COMPANY_ID"

# Export only memory_id, embedding, and updated_at to a mode-0600 Parquet file.
python3 scripts/company_os_vector_optimizer.py export-parquet \
  --company-id "$COMPANY_ID" \
  --out /private/tmp/company-os-vectors.parquet

# Evaluate measured candidates bound to the Parquet and query-set digests.
python3 scripts/company_os_vector_optimizer.py evaluate \
  --measurements /path/to/vector-candidate-measurements.json \
  --out /private/tmp/company-os-vector-recommendation.json
```

The configuration is
[`config/company-os-vector-optimizer.v1.json`](../../config/company-os-vector-optimizer.v1.json).
Selection is deterministic: among candidates that meet every floor and ceiling,
choose the smallest measured index, then lower p95 latency, then lower build
time, then higher recall. The report also includes the full Pareto frontier. A
report is always `proposal_only` and contains no apply command.

The measurement input is deliberately small and engine-neutral:

```json
{
  "schema": "hsm.company_os.vector_optimizer_measurements.v1",
  "inventory": {"total_row_count": 1000, "embedded_row_count": 1000},
  "dataset": {
    "format": "parquet",
    "sha256": "sha256:<64 lowercase hex characters>",
    "row_count": 1000
  },
  "candidates": [{
    "candidate_id": "ivfflat-lists-100-probes-10",
    "engine": "pgvector",
    "parameters": {"algorithm": "ivfflat", "lists": 100, "probes": 10},
    "dataset_sha256": "sha256:<same Parquet digest>",
    "query_set_sha256": "sha256:<frozen labeled query-set digest>",
    "query_count": 500,
    "ann_recall_at_10": 0.97,
    "retrieval_recall_at_10": 0.75,
    "retrieval_hit_at_10": 0.85,
    "p95_latency_ms": 20,
    "index_bytes": 300000000,
    "build_seconds": 45
  }]
}
```

## Next measurement, in order

1. Repair and backfill embedding coverage per tenant, preserving the existing
   embedding-space/model provenance. Do not hide missing vectors with an ANN
   index change.
2. Freeze a tenant-safe query pack with relevance labels and a digest. Random
   vectors or self-neighbor queries do not establish retrieval quality.
3. Set an operator-approved ANN-recall floor and p95 latency ceiling, and run
   the existing canonical labeled-retrieval quality gate before comparing
   indexes. Do not substitute ANN recall for end-to-end relevance.
4. Benchmark current IVFFlat settings, tuned IVFFlat `lists`/`probes`, and HNSW
   `m`/`ef_construction`/`ef_search` on disposable tables built from the exact
   Parquet snapshot. Record recall@10, hit@10, p50/p95/p99 latency, index bytes,
   build duration, insert throughput, and the query plan.
5. Feed those measurements into the selector. Review the proposal and execute
   any `REINDEX CONCURRENTLY` or index replacement in a maintenance window with
   the free-disk checks from
   [`MEMORY_INDEX_MAINTENANCE.md`](./MEMORY_INDEX_MAINTENANCE.md).
6. Re-run the canonical retrieval gate after the change. Faster ANN with lower
   end-to-end retrieval quality is a failed optimization.

OpenSearch can later be included as a candidate for million-scale or
cross-service search, but it remains a derived sink. At the current largest
tenant size (about 30,000 embedded rows), finishing coverage and proving that
the existing pgvector path is used are higher-value than adding another vector
database.
