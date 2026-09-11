# Performance merge gate

Performance CI work in this repository follows this contract. The executable
implementation lives in `bench/`, `scripts/run_bench.py`,
`scripts/compare_bench.py`, and `.github/workflows/benchmark.yml`.

For repository teams embedding their own software or Company OS task metrics,
see `docs/company-os/EMBEDDABLE_BENCHMARKS.md`. That adapter-neutral interface
reuses this gate's metric projection without redefining this workflow's sealed
thresholds.

## Contract

Every pull request to `main`, merge-queue group, and push to `main` builds the
workflow compiler workload in release mode and runs a representative benchmark.
All events compare their base SHA and head SHA on the same runner. A latency
regression greater than 10% fails the `benchmark` job. Main additionally
compares against the most recent retained successful-main artifact with a 25%
cliff budget, then publishes a new baseline artifact after a passing run. The
first main run, or a run after artifact expiry, uses its paired comparison and
bootstraps a fresh rolling artifact.

Each metric document uses schema version 1 and records the Git revision,
measurement time, runner platform, comparison mode, and metrics. Each metric
contains a stable name and unit, median value, sample count, population standard
deviation, and direction. The workload discards one warmup and retains 30
monotonic-clock samples by default. A sample may use a fixed inner batch and
report amortized per-operation time when the hot path is too short to isolate
from scheduler jitter. Fewer than 20 samples or a coefficient of variation
above 0.15 is a failure, never a silent pass.

Lower-is-better metrics regress when `(head - base) / base` exceeds the budget.
Higher-is-better metrics regress when `(base - head) / base` exceeds it. A base
metric missing from head, a unit or direction change, malformed JSON, or a
workload failure also fails the check.

The benchmark must remain deterministic, single-threaded, free of network and
service dependencies, and under two minutes on `ubuntu-latest`. Build, install,
and process startup are not metrics. Use a real public product path and a small
committed fixture; never replace the workload with synthetic arithmetic merely
to make CI green.

## Scope and measurement providers

The repository-owned benchmark is the durable gate for large workflow-compiler
regressions, end-to-end elapsed behavior, and vendor-independent enforcement.
It is a wall-clock cliff detector running on GitHub-hosted infrastructure. It
does not claim the low variance needed to distinguish small CPU changes.

The paired 10% budget and historical 25% budget are intentionally unsuitable
for micro-regression claims. They must not be presented as evidence that a 3%,
5%, or similarly small change is faster or slower. Tightening these thresholds
without a lower-variance instrument would turn ordinary runner noise into merge
failures.

CodSpeed may be added as a complementary measurement provider for approximately
3–8% CPU regressions, simulation or macro-runner measurements, differential
flamegraphs, and performance history. Adopting it must not silently remove this
wall-clock gate: simulation and wall time observe different behavior, especially
for I/O, syscalls, multi-process work, and end-to-end product paths.

Company OS owns the admission rule and the evidence contract; a measurement
provider supplies observations but does not grant merge authority. Provider
results must be normalized into Company OS diagnostics and evaluated under the
reviewed constitution before the required status check turns green. GitHub
branch protection remains the external enforcement mechanism. This keeps the
law stable if a future implementation uses this benchmark, CodSpeed, or both.

## Merge blocking

The workflow failure is the merge signal, but a repository administrator must
make it required:

1. Open repository **Settings → Rules → Rulesets** (or branch protection).
2. Edit the rule covering `main`.
3. Enable **Require status checks to pass before merging**.
4. Add the required check named `benchmark`.
5. Keep bypass limited to intentional administrator recovery.

Fork pull requests receive no repository secrets. Measurement runs in a
read-only job. PR comment write permission exists only in a separate job that
downloads the generated markdown report, so untrusted benchmark code never runs
with a write token.

## Baseline policy

`bench/baseline.json` is a committed, reviewable seed and schema example.
Passing main runs publish `benchmark-baseline`, retained for 90 days, as the
rolling operational baseline; subsequent main runs retrieve it for the 25%
cliff comparison. The workflow deliberately does not push a baseline commit
back to protected `main`.

Changing the workload, fixture, threshold, metric name, or baseline changes the
gate contract. Make that change explicitly, include before/after evidence from
the same machine, and explain it in review. Routine product pull requests must
not update the baseline to absorb a regression.

## Company OS evidence

The workflow also normalizes each complete paired comparison into
`company-os-diagnostics.json`. Failed metrics are authoritative `benchmark`
diagnostics; a passing comparison is an empty complete snapshot. Ingest that
artifact through `POST /api/company/companies/{company_id}/diagnostics` so the
Company Console can group regressions, link the raw comparison and check
receipt, and mark a regression fixed only after a later complete benchmark no
longer reports it. Agent explanations remain separate inferred annotations.

The sealed values live under `change_admission.benchmark` in
`config/company-os-harness-constitution.json`. The constitution check rejects
missing gate assets or policy drift. Repository branch protection remains the
external enforcement point for the required `benchmark` check.
