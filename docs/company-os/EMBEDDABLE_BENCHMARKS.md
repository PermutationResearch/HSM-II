# Embeddable Company OS benchmarks

Company OS provides one small benchmark interface for ordinary software and
governed company work:

```text
manifest -> explicit command -> observations -> budgets -> JSON + Markdown
```

The interface is `schemas/company_benchmark.v1.json`. The implementation is the
standard-library-only `scripts/company-os-benchmark.py` runner. It hides command
sampling, monotonic wall-time measurement, JSON extraction, aggregation,
stability checks, budget evaluation, provenance, and report formatting behind
one manifest.

The elapsed measurement wraps the complete child command. It therefore includes
process startup, compute, blocking, filesystem and network waits, and the effect
of syscalls on user-visible duration. It does not infer which syscall or I/O
operation caused the time. Attribution is a separate observation, described
below.

The runner is deliberately not another Company OS task executor. For managed
tasks it calls the existing eval-pack path, which retains company identity,
task/run traces, tools, spend, approvals, and KPI verification in the canonical
ledger. The benchmark only reads the resulting evidence.

## Run the software example

```bash
python3 scripts/company-os-benchmark.py \
  --manifest docs/company-os/examples/software-benchmark.example.json \
  --root . \
  --out /tmp/software-benchmark.json \
  --markdown /tmp/software-benchmark.md \
  --sha "$(git rev-parse HEAD)" \
  --ref HEAD
```

The command prints the same Markdown report it writes to disk. Exit `0` means
all absolute budgets and stability policies passed. Exit `1` means the workload
failed or a valid result breached policy. Exit `2` means the manifest or
referenced JSON evidence was invalid.

## Embed your software

Declare the executable as an argv array; no shell parses it:

```json
{
  "schema_version": "hsm.company_benchmark.v1",
  "name": "invoice-parser",
  "workload": {
    "argv": ["./target/release/invoice-bench", "fixtures/invoice.json"],
    "warmups": 1,
    "samples": 30,
    "timeout_seconds": 60,
    "result": { "kind": "stdout_json" }
  },
  "policy": { "max_cv": 0.15 },
  "metrics": [
    {
      "name": "invoice.latency_ms",
      "unit": "ms",
      "higher_is_better": false,
      "source": { "kind": "wall_time_ms" },
      "budget": 100,
      "regression_budget": 0.10
    },
    {
      "name": "invoice.accepted_records",
      "unit": "records",
      "higher_is_better": true,
      "source": { "kind": "json_path", "path": "accepted_records" },
      "budget": 500
    }
  ]
}
```

When `stdout_json` is selected, the command's final non-empty stdout line must
be a JSON object:

```json
{"accepted_records": 512, "evidence_refs": ["fixture:invoice-v3"]}
```

Earlier stdout lines may contain ordinary logs. They are not persisted in the
benchmark result. Use stable `evidence_refs` to link a metric to a fixture,
trace, task, run, receipt, or external result.

For programs that already write an artifact, select `json_file` instead:

```json
{
  "kind": "json_file",
  "path": "runs/{phase}-{sample}/summary.json"
}
```

The safe placeholders `{phase}` and `{sample}` are expanded in argv, cwd, and
result paths. Environment variables such as `${HSM_META_HARNESS_DATA_DIR}` are
also expanded. The runner supplies `COMPANY_OS_BENCHMARK_NAME`,
`COMPANY_OS_BENCHMARK_PHASE`, and `COMPANY_OS_BENCHMARK_SAMPLE` to the command.

## Benchmark Company OS tasks

Company tasks use the same interface through the existing quality-pack adapter.
First configure a company eval pack, start Company OS, and choose an explicit
writable artifact directory:

```bash
export HSM_META_HARNESS_DATA_DIR="$PWD/.meta-harness"

python3 scripts/company-os-benchmark.py \
  --manifest docs/company-os/examples/company-task-benchmark.example.json \
  --root . \
  --out /tmp/company-task-benchmark.json \
  --markdown /tmp/company-task-benchmark.md \
  --sha "$(git rev-parse HEAD)" \
  --ref HEAD \
  --mode company-eval-pack
```

The example invokes `scripts/run_company_eval.sh`, once per sample, and reads
each candidate's `summary.json`. It reports actual quality score, finalize rate,
error rate, latency, and tokens per task. Those values come from Company OS
tasks and run evidence rather than model self-report.

Task benchmarks can consume provider spend by exposing a numeric field from a
receipt-bound summary and adding a lower-is-better metric such as
`company_task.cost_usd`. Economic gates should always retain a quality floor;
cheaper failure is not value.

Do not use warmups for expensive or mutating task packs unless the pack is
specifically designed for disposable warmup work. Use isolated fixtures or
idempotent setup, distinct `{sample}` candidate IDs, and the existing Company OS
approval and capability model.

## Results and comparisons

The JSON result validates against
`schemas/company_benchmark_result.v1.json`. It contains:

- manifest digest and source revision;
- median, population standard deviation, CV, direction, and absolute budget;
- every retained sample's numeric observations;
- evidence references without raw command logs;
- an overall `pass` or `fail` verdict with reasons.

Its `schema_version: 1` and metric projection are also accepted by
`scripts/compare_bench.py`, so two revisions or model candidates can use the
existing relative-regression comparison:

```bash
python3 scripts/compare_bench.py \
  --base /tmp/baseline.json \
  --head /tmp/candidate.json \
  --threshold 0.10 \
  --min-samples 3 \
  --max-cv 0.25 \
  --markdown /tmp/comparison.md \
  --json-out /tmp/comparison.json
```

The absolute manifest budget answers “is this acceptable?” The relative
comparison answers “did this candidate get worse?” Use both for promotion.
`regression_budget` is a per-metric maximum relative regression. The comparator
uses the baseline result's reviewed value; when it is absent, `--threshold` is
the fallback. This lets latency use a 10% cliff budget while a stable economic
or quality metric uses a different policy. A zero-valued baseline is supported:
remaining at zero passes, while moving in the worse direction fails rather than
pretending an infinite percentage is meaningful.

## Wall time, I/O, syscalls, and profiles

Three kinds of observation are intentionally kept distinct:

| Question | Company OS source | What it proves |
| --- | --- | --- |
| Did the product/task become slower? | `wall_time_ms` | Complete elapsed behavior, including waits and orchestration |
| Did the process consume more CPU or OS work? | `resource_usage` | Unix child-process CPU time, block operations, context switches, and page faults |
| Which operation or function caused it? | emitted `json_path` metrics, trace/flamegraph evidence, or CodSpeed | Application-specific bytes/requests/syscalls or profiling attribution |

For example, a manifest can collect CPU time without changing the workload:

```json
{
  "name": "invoice.cpu_time_ms",
  "unit": "ms",
  "higher_is_better": false,
  "source": { "kind": "resource_usage", "stat": "cpu_time_ms" },
  "regression_budget": 0.10
}
```

Available Unix resource stats are `cpu_time_ms`, `user_cpu_time_ms`,
`system_cpu_time_ms`, `input_blocks`, `output_blocks`,
`voluntary_context_switches`, `involuntary_context_switches`,
`minor_page_faults`, and `major_page_faults`. These operating-system counters
are useful clues, not portable byte counts or syscall traces. Block units vary
by platform and cached I/O may report zero. For business-relevant facts such as
bytes read, API requests, cache hits, database queries, or provider spend, the
workload should emit an exact numeric value and expose it with `json_path`.

Do not add `strace` or `perf` transparently to every benchmark. They are
Linux-specific, require runner capabilities, and can perturb the workload.
Attach their outputs or a flamegraph as evidence for an opt-in diagnostic run.
CodSpeed remains the better optional provider for low-variance CPU simulation,
differential flamegraphs, and a polished history UI; Company OS consumes that
evidence without transferring admission authority to the vendor.

## Economic value and smaller models

The interface is model-neutral. A Company OS eval pack can bind a candidate to
Luna or another smaller model, then expose quality, completion rate, latency,
tokens, and receipt-backed cost through its `summary.json`. The same absolute
and relative policies decide whether that candidate is promotable.

Cost must never stand alone. A useful model promotion policy has at least:

- a quality and successful-finalization floor;
- a latency or throughput objective;
- a token, dollar, or compute ceiling;
- evidence binding the measurements to the candidate, pack, and source revision.

The workload may also emit a domain-owned economic metric such as accepted
invoices per dollar or verified tasks per hour. Company OS should not invent
that formula globally: the business owner defines it, the runner measures it,
and the admission policy keeps the underlying quality floor visible. This makes
smaller models valuable when they deliver cheaper verified outcomes, not merely
cheaper attempts.

## Ideal operating shape

The intended system has three complementary lanes:

1. The embeddable end-to-end lane catches large product, workflow, I/O, and
   economic regressions with paired runs and coarse noise-aware thresholds.
2. An optional precision lane such as CodSpeed catches small CPU regressions and
   supplies differential profiles and deeper history.
3. Company OS normalizes both providers' evidence, applies per-metric policy,
   and emits the single required admission verdict enforced by branch
   protection or the deployment/promotion controller.

JSON results and CI artifacts provide a durable vendor-independent history
today. Ingested diagnostics preserve failure lifecycle in Company OS. A trend
dashboard over retained results is a useful later view, but it should read this
evidence contract instead of becoming a second benchmark authority.

## Company OS visibility and authority

The raw absolute result or a relative comparison can be normalized by
`scripts/company-os-diagnostics.mjs --producer benchmark` and ingested through
`POST /api/company/companies/{company_id}/diagnostics`. Failed metrics then
appear in the Company Console diagnostics workbench with their source revision,
raw evidence reference, and lifecycle. A later complete passing snapshot closes
the finding; it does not erase the historical run.

The benchmark runner returns evidence and never promotes a model, changes a
budget, approves a task, or mutates runtime policy. Company OS remains the
constitution and ledger. Operators and independent verifiers decide whether a
valid benchmark result is sufficient for merge, rollout, or promotion.
