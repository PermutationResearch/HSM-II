# pgrust analytics pilot

Company OS adopts pgrust as an opt-in synthetic analytics experiment. PostgreSQL
continues to own tasks, approvals, budgets, governance, and company memory.
This pilot does not connect to the Company OS database or import company data.

## Run

Requires Node.js, Docker Engine, and Docker Compose. From the repository root:

```bash
node scripts/company-os-pgrust-pilot.mjs up
node scripts/company-os-pgrust-pilot.mjs run --rows 100000 --samples 5
node scripts/company-os-pgrust-pilot.mjs status
node scripts/company-os-pgrust-pilot.mjs stop
```

On a Mac with Colima, a dedicated profile can avoid changing the active Docker
context. Its VM uses two CPUs and 4 GB of memory:

```bash
colima start --profile hsm-pgrust-pilot --cpu 2 --memory 4 --disk 20 --activate=false
node scripts/company-os-pgrust-pilot.mjs up --context colima-hsm-pgrust-pilot
node scripts/company-os-pgrust-pilot.mjs run --context colima-hsm-pgrust-pilot
node scripts/company-os-pgrust-pilot.mjs stop --context colima-hsm-pgrust-pilot
colima stop --profile hsm-pgrust-pilot
```

The Compose project uses dedicated volumes and an internal network, publishes
no host ports, and limits each database to one CPU and 1536 MB RAM. The fixed
password is for synthetic fixtures only. SQL runs through `docker compose exec`;
the runner checks server and database identity before loading data. It does not
read `.env` or any Company OS database URL. Do not combine this Compose file with
the production stack or mount an existing PostgreSQL data volume into pgrust.

`stop` retains data. Each run creates uniquely named fixture schemas, so retries
do not overwrite previous runs. Repeated runs consume disk space; remove only
this pilot's volumes when their evidence is no longer needed.

## What the experiment proves

One deterministic dataset is loaded into PostgreSQL 18.3 heap tables, pgrust
v0.2 heap tables, and pgrust columnar tables. The columnar registration follows
the upstream ClickBench fixture (`cbstore` with `codec=lz4`). Queries compare:

- Workflow run counts, success counts, and total cost in integer microdollars.
- Failures by day and workflow.
- Approval wait totals and maximums by synthetic company and workflow.

All outputs must match PostgreSQL exactly before timing that query. The harness
runs one warmup and then repeated `EXPLAIN (ANALYZE, FORMAT JSON)` measurements,
recording server execution time rather than Docker/psql startup latency. Queries
run sequentially; both databases remain resident. Reports include image IDs and
digests, architecture, server settings, fixture/query hashes, raw timing samples,
and query plans under `runs/pgrust-pilot/<run>/`. Errors produce a failed report
and a nonzero exit. Rows are bounded to 1–1,000,000; samples to 1–20.

These are small synthetic compatibility and timing checks, not production
capacity evidence. EXPLAIN adds instrumentation overhead; cache state, query
order, and local VM limits affect results. Apple Silicon measurements do not
reproduce upstream Graviton4 JIT benchmarks. No SQLx protocol, migration, tenant
security, concurrent settlement, recovery, replication, or restore claim follows
from this pilot passing.

## Adoption boundary

The upstream project explicitly says it is not production ready. Real-company
analytics ingestion is a separate integration: it needs a reviewed export
contract, access rules, provenance, and rebuild/reconciliation behavior. Core
database replacement additionally requires Company OS migration/extension,
authority, locking, crash-recovery, backup, and workload proofs.

Upstream is AGPL-3.0. This repository references its container image; it does not
vendor or modify pgrust code. Review applicable license obligations before
redistributing or modifying it for a product release.

Sources: [pgrust status](https://github.com/malisper/pgrust#status),
[upstream columnar fixture](https://github.com/malisper/pgrust/blob/main/benchmarks/clickbench-rig/create.sql).

## Initial local evidence — 2026-09-08

Run `pilot_442c0efb7ef64b8eba9dd73b457bd607` passed on Linux ARM64 in the
dedicated Colima VM: 100,000 synthetic events per table, three queries across
three engine/layout combinations, five measured executions per combination.
All query outputs matched PostgreSQL. Both containers were healthy afterwards.

| Query | PostgreSQL heap | pgrust heap | pgrust columnar |
|---|---:|---:|---:|
| Workflow economics | 13.047 ms | 6.679 ms | 11.282 ms |
| Daily failures | 4.771 ms | 3.023 ms | 3.793 ms |
| Approval delays | 7.300 ms | 4.195 ms | 6.123 ms |

Values are median EXPLAIN execution times. Defaults are not identical:
`max_parallel_workers_per_gather` was 2 in PostgreSQL and 4 in pgrust; the
pgrust heap economics plan launched two parallel workers. Both used `fsync=on`
and `synchronous_commit=on`. This compares the configured pilot services and
does not isolate a language, executor, or storage-format speedup.

Exact image references recorded in the report:

- `malisper/pgrust@sha256:20dbbc705db8c9a50275aba9c3753dcf41977c1e6bafe7739f9f07e64576e33c`
- `postgres@sha256:80630f83606d8db77d30b3851b16a9f78be2d0d4dda6f7b82a1fdca5ebe3acba`

Raw local evidence: `runs/pgrust-pilot/pilot_442c0efb7ef64b8eba9dd73b457bd607/report.json`
and adjacent query plans. The `runs/` directory is gitignored; this summary is
the durable repository record, and fresh checkouts should generate their own
reports with the commands above.
