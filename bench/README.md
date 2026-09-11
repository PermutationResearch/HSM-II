# Performance gate

The gate measures `company_os_core::workflow_definition::compile_workflow_markdown`.
That public compiler is on the workflow authoring and preview path, and each
sample performs the real parser, validation, canonical JSON serialization, and
content hashing over a production-shaped, committed definition. The workload
uses no database, model, network, or generated input.

The release-mode Rust workload runs in one process on one thread. It loads the
fixture once and discards one warmup pass of 1,024 compilations. Each of 30
monotonic-clock samples times the same fixed batch and reports amortized
nanoseconds per compilation, which prevents sub-millisecond scheduler jitter
from making a healthy runner look unstable. `scripts/run_bench.py` reports the
median and population standard deviation; build and process startup time are
excluded.

## Run locally

Measure the current checkout:

```bash
python3 scripts/run_bench.py \
  --out /tmp/head.json \
  --sha "$(git rev-parse HEAD)" \
  --ref HEAD \
  --mode local
```

Measure commit A and commit B in separate checkouts on the same machine, then:

```bash
python3 scripts/compare_bench.py \
  --base /tmp/a.json \
  --head /tmp/b.json \
  --threshold 0.10 \
  --min-samples 20 \
  --max-cv 0.15 \
  --markdown /tmp/bench-comment.md \
  --json-out /tmp/bench-compare.json
```

Exit code `0` means pass, `1` means regression or unstable measurement, and `2`
means invalid arguments or result input. Latency fails when head is more than
10% slower than its paired base. Stored-baseline comparisons use a looser 25%
cliff threshold. Set repository variables `PERF_FAIL_THRESHOLD` and
`PERF_STORED_THRESHOLD` to intentionally change those budgets, and explain the
change in the pull request.

These thresholds detect large cliffs; they are not precision claims. Normal
GitHub-runner wall-clock variation makes this gate unsuitable for deciding
whether a 3–8% CPU change is real. Do not tighten the budgets to use it as a
microbenchmark service.

## Baselines and CI

Pull requests, merge-queue groups, and pushes to `main` measure their base and
head on the same GitHub runner. CI injects the head's workload adapter into the
base checkout, so even the pull request introducing the harness gets a valid
paired comparison and workload changes cannot compare different fixtures.
Passing main runs publish the head result as the `benchmark-baseline` artifact.
On later main runs, CI also compares against the most recent retained artifact
with the 25% cliff threshold. If no artifact is retained yet, the paired check
remains authoritative and the current passing run bootstraps one.

Artifact publication is used instead of a CI bot commit so protected `main`
remains immutable to workflow code. `bench/baseline.json` is the committed,
reviewable seed and schema example; the latest successful main artifact is the
rolling operational baseline.

The `benchmark` job fails when comparison fails. Configure the `main` ruleset to
require the `benchmark` status check; merges are then blocked on regressions,
insufficient samples, excessive coefficient of variation, or missing metrics.
Re-run once if the hosted runner was obviously unhealthy. Do not weaken the
budget to hide noise.

CodSpeed can be added later as a complementary provider for lower-variance CPU
measurements, profiling, and history. It does not automatically replace this
end-to-end wall-clock gate, and this gate does not reproduce CodSpeed simulation
or flamegraphs. Company OS owns the reviewed admission policy; either provider's
observations must enter that policy as evidence rather than becoming an
independent source of merge authority.

When the production hot path moves, update `bench/workload.rs` and its fixture
together, document why the replacement is representative, and reseed
`bench/baseline.json` on a stable machine. Benchmark changes deserve the same
review as threshold changes because they redefine what the required check
protects.
