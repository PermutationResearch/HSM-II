# AWS deployment architecture

**Status:** preparation contract only. This document does not claim that AWS
resources, credentials, DNS, or production deployments exist.

## Target

Company OS remains a PostgreSQL + SQLx application on AWS:

| Concern | Target | Boundary |
|---|---|---|
| Authoritative ledger | Amazon RDS for PostgreSQL, Multi-AZ | Separate staging and production deployments |
| API and workers | ECS/Fargate services | API, executor, reconciler, and read-only work scale independently |
| Artifacts and traces | Amazon S3 | PostgreSQL stores metadata, pointers, and digests; large bodies stay in S3 |
| Credentials | AWS Secrets Manager backed by KMS | One secret per database lane/environment; never commit values |
| Metrics/logs/traces | CloudWatch plus OTLP collector | Preserve bounded Prometheus/OTLP names and tenant-safe labels |
| Data layer | Rust SQLx + repository migrations | No Prisma and no DynamoDB ledger replacement |

Review environments may continue using isolated Neon branches while this AWS
path is prepared. If the requirement becomes all-AWS review infrastructure,
use disposable non-production PostgreSQL databases and run the same migration
and compatibility gates.

## Database contract

Each environment has one database with distinct LOGIN principals for:

- `HSM_COMPANY_OS_MIGRATION_DATABASE_URL` — forward migrations only;
- `HSM_COMPANY_OS_DATABASE_URL` — ordinary runtime CRUD and governed writes;
- `HSM_COMPANY_OS_EXECUTOR_DATABASE_URL` — constrained execution settlement;
- `HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL` — reconciliation and recovery;
- `HSM_COMPANY_OS_READ_ONLY_DATABASE_URL` — company-scoped reads and verification.

Production application processes set `HSM_COMPANY_OS_AUTO_MIGRATE=0`. A
release/migration job runs `hsm_console --migrate-only` with the migration
principal, then ECS rolls out the image. The runtime image must be built from
the same migration set that the release job applies.

The existing role, RLS, trigger, `SECURITY DEFINER`, advisory-lock, append-only
ledger, and `pgvector`/`pgcrypto` expectations remain mandatory. RDS approval
is conditional on proving those expectations on a disposable candidate.

## ECS service shape

Start with separate stateless services or task definitions for:

1. API/Console HTTP traffic;
2. durable worker execution;
3. executor settlement;
4. reconciliation/recovery;
5. optional read-heavy or analytics workers.

Scale each lane from its own queue age, active-run count, pool checkout
latency, error rate, and p95/p99 latency. Do not scale from HTTP request count
alone: one agent run can hold resources much longer than a CRUD request.

The repository's pool formula remains the first admission gate:

```text
B = max_connections - reserved - headroom - fixed_pools
API pool    <= floor(0.60 * B / API replicas)
worker pool <= floor(0.40 * B / worker replicas)
```

Recalculate whenever ECS replica counts or worker lanes change. Preserve at
least 20% database headroom and reserve capacity for migrations, backups, and
incident access.

## S3 contract

Set `HSM_OBJECT_STORE=s3` and use an AWS S3 endpoint, region, bucket, and
environment-specific key prefix. Use an IAM role or short-lived credential
delivery where the deployment platform supports it; the current S3 adapter's
explicit access-key fields remain the compatibility interface until an IAM
credential adapter is introduced.

Required controls:

- separate staging and production buckets or prefixes;
- server-side encryption with a KMS key;
- lifecycle rules for traces and temporary artifacts;
- object versioning and deletion protection appropriate to retention policy;
- PostgreSQL pointer/digest verification for every materialized artifact.

## Observability contract

The first AWS deployment must capture:

- request and run arrival rates;
- run, transaction, provider, tool, and review service-time distributions;
- pool checkout p50/p95/p99 and timeout counts;
- database CPU, IOPS, WAL, dead tuples, autovacuum lag, lock waits, and deadlocks;
- queue depth/age, retries, recoveries, and terminal settlement latency;
- model turns, tokens, tool calls, provider throttles, and spend;
- artifact bytes, object count, retention deletion, and egress;
- human-review active seconds and approval queue latency.

Do not put `company_id`, `task_id`, `run_id`, principals, or free text into
Prometheus labels. Keep those values in governed records and run evidence.

## Promotion gates

No AWS provider is considered approved until a disposable RDS candidate passes:

1. exact role and membership bootstrap;
2. required extension installation;
3. all SQLx migrations with the migration principal;
4. tenant RLS and forged-tenant refusal tests;
5. advisory-lock, `SKIP LOCKED`, claim, settlement, and recovery races;
6. representative mixed workload with p95/p99 and queue evidence;
7. Multi-AZ failover during active claims and terminal settlement;
8. backup/PITR restore with role, extension, receipt, and RLS verification;
9. representative vector retrieval quality and latency;
10. cost per successful workflow across compute, database, provider, S3, and review labor.

The deterministic [whole-product cost model](./COST_MODEL.md) now supplies the
versioned 1×/10×/100× calculation and later-actuals backtest seam for gate 10.
Its checked-in inputs are estimates: this gate remains closed until the exact
deployment replaces them with dated provider prices, invoices, workload and
retention measurements, review/support labor evidence, and a later observed
backtest.

Aurora PostgreSQL is an evidence-gated alternative. Select it only when the
same workload proves ordinary RDS misses an approved SLO, recovery objective,
I/O envelope, or scaling requirement at an acceptable comparative cost.

## Rollout sequence

1. Create staging resources and Secrets Manager entries outside the repository.
2. Run the compatibility gates against staging before any application cutover.
3. Deploy the migration job, apply forward migrations, and verify `/api/company/health`.
4. Run the mixed workload and record the first passing/first failing scale artifacts.
5. Exercise restore and failover before loading customer data.
6. Deploy production with separate secrets, bucket, KMS key, database, and ECS service.
7. Keep scale forecasts advisory until prediction-versus-observation backtests exist.

See also:

- `DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md` for lane authority;
- `POSTGRES_POOL_CAPACITY_MODEL.md` for connection budgeting;
- `POSTGRES_PITR_PLAN.md` for recovery objectives;
- `../research/company-os-scale-forecasting-study-2026-08-30.md` for the scale-calibration program.
