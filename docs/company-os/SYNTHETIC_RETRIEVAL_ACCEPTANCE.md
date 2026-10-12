# Synthetic retrieval acceptance

This fixture measures controlled Company OS retrieval behavior. It is **SYNTHETIC** and does not establish representative customer quality, customer-corpus coverage, or memory ingest admission.

`tests/fixtures/company-os-retrieval-synthetic-v1.json` contains current, superseded, expired, future, and foreign-tenant source rows, positive queries, an unknown-query abstention case, and a foreign-tenant negative. The runner reuses `BenchCorpus` and the existing retrieval scorer. Fixture setup writes only to the SQLx-owned disposable database. Rankings and context come from the public production PostgreSQL retrieval/context seams.

The five arms are lexical, vector, hybrid, reranked, and context. The lexical and context arms need PostgreSQL. Vector, hybrid, and reranked arms require genuine configured embeddings. Enable them explicitly with `HSM_RETRIEVAL_ACCEPTANCE_REAL_EMBEDDINGS=1`; the runner calls the configured production embedder and revision-fenced vector writer. The reranked arm additionally requires an actual service in `HSM_MEMORY_RERANK_URL`. No constant, handcrafted, token-hash, or lexical substitute vectors are generated. An unavailable service creates a blocked arm, not a passing score. A reranker that never actually reranks also leaves its arm blocked.

Under the parent-owned disposable PostgreSQL environment:

```bash
HSM_RETRIEVAL_ACCEPTANCE_DATABASE_IS_DISPOSABLE=1 \
  bash scripts/company-os-retrieval-acceptance.sh /absolute/new-report.json
```

The output includes the fixture hash, source commit, per-arm configuration hash, actual per-case retrieval latency, ranked source IDs, recall/precision, supporting citation chunks, current-source checks, and abstention outcomes. Negative queries are scored separately as abstention; the inherited aggregate scorer treats empty answer sets as zero recall, so its aggregate recall is not the acceptance decision. All five arms must be measured and pass for the runner to succeed. Failed or blocked acceptance still writes its report. Reports are never overwritten.

Current-time validity and current-version retrieval are defaults. Explicit historical timestamps and `latest_only=false` remain available for history. Normal supersession retains predecessor provenance. Explicit eligible expiry or deletion removes linked capture material; verified memory content and revision history retain their existing protections.

For a regression mutation, revert only the current-version/current-time defaults in `HybridSearchOptions` and the HTTP default propagation. Run the focused `public_retrieval_defaults_to_current_claims_and_preserves_explicit_history` test and confirm its current-only assertion fails, then restore the fix and confirm it passes. This procedure is not itself execution evidence; retain the actual red and green logs.
