# Company OS scale and forecasting study

**Date:** 2026-08-30  
**Status:** Repository-grounded architecture study; no deployment change  
**Question:** What would Company OS need as it scales, can its current forecasting tools credibly predict the outcome, and what changes if the target platform is AWS?

## Executive answer

Company OS should remain a PostgreSQL system on AWS. The lowest-risk initial production database is Amazon RDS for PostgreSQL with Multi-AZ deployment, separate staging and production databases, and S3 for bulky artifacts. Aurora PostgreSQL is a later optimization candidate if measured failover, read-scaling, I/O, or storage requirements justify its extra operational surface. DynamoDB is not required and is not a credible replacement for the Company OS ledger without a major redesign.

The repository already contains useful scale-analysis components, but it does **not** contain a calibrated whole-system scale forecaster:

- Workflow Economics is a strong deterministic calculator. It can answer: “If workflow volume, price, variable cost, fixed cost, model/tool cost, review rate, review seconds, labor rate, or procurement delay becomes X, what happens to margin, payback, break-even, and failure thresholds?” Its sensitivity bands are explicitly scenarios, not statistical confidence intervals.[^economics-contract][^sensitivity]
- The resilience capacity vector can describe present execution, budget, skill, human-review, provider, queue/SLA, memory, and quality conditions. Only execution slots and the configured daily budget currently have authoritative ceilings; several other dimensions deliberately expose a null/unknown limit.[^capacity-review][^capacity-vector]
- The PostgreSQL pool model can reject an impossible connection configuration. It cannot infer RPS, transaction time, lock contention, or the correct pool size without measurements.[^pool-model][^pool-gate]
- The generic Scenario Lab and the legacy LLM scenario simulator create narratives and rehearsals, not calibrated predictions. Their “confidence” values are heuristic or model-authored, and no backtest establishes forecast reliability.[^scenario-lab][^legacy-simulator]
- The only direct 30-day revenue forecast found is explicitly an 8% placeholder with a fixed 0.66 confidence.[^placeholder-forecast]
- The repository task trail records no post-baseline workflow-economics observations from which to review prediction versus outcome.[^calibration-gap]

The right next step is therefore not a database rewrite. It is a measured capacity program that turns existing receipts, traces, queue state, spend, and human-review evidence into calibrated workload coefficients. Workflow Economics should consume those coefficients as the financial layer.

## Update — 2026-09-15

The repository now includes a versioned deterministic whole-product cost model
at `config/company-os-cost-model.v1.json`, an executable calculator and backtest
seam at `scripts/company-os-cost-model.mjs`, and the operating contract in
`docs/company-os/COST_MODEL.md`. It evaluates baseline and degraded-provider
scenarios at 1×, 10×, and 100× across provider usage, compute, database,
third-party APIs, retained storage, egress, observability, human review, and
support.

This closes the missing-model artifact identified by the original study, but it
does **not** make Company OS cost forecasting calibrated. The checked-in inputs
remain planning estimates. Promotion evidence still requires dated workload and
retention measurements, exact provider and infrastructure prices, observed
invoices and labor, and a later-actuals backtest bound to the same model ID,
configuration digest, scale, scenario, and workload counts. Until that evidence
exists, the model MUST NOT be used as release authority.

## Confidence of this study

This study distinguishes four evidence states:

| Label | Meaning here |
|---|---|
| **Implemented** | A production code path or schema exists. |
| **Tested** | A source test or repository-recorded run checks the claimed behavior. |
| **Calibrated** | Predictions have been compared with later observations or the scale boundary has been measured under representative load. |
| **Planned/claimed** | A document or interface describes a target that is not supported by calibration evidence. |

I inspected repository source, tests, migrations, documents, and checked-in run artifacts. I did not run the full Rust/PostgreSQL suites or a live load test for this study. The documented 53 ms/3 ms economics measurement is a historical repository record, not a measurement made in this session.[^economics-capacity-record]

The bounded stress harness writes evidence under `runs/company-os-stress`, but no checked-in stress result was present when this study was written. The contract test proves that the harness is bounded and checks isolation; it does not execute the harness or prove a throughput result.[^stress-harness][^production-proof-contract]

Network access to `docs.aws.amazon.com` was unavailable during the study. The AWS references below are first-party URLs selected for the deployment proof plan, but AWS feature compatibility has not been live-verified in this session. No AWS provider capability is treated as proven until the proposed compatibility gate runs.

## What exists today

### 1. Workflow Economics: credible conditional arithmetic

The canonical economics contract requires typed, provenance-bearing evidence and refuses unknown required values rather than turning unknown into zero. It defines exact fixed-point formulas for value/revenue, variable and human cost, total cost, contribution, margin, and break-even.[^economics-contract] The implementation additionally derives cost per attempted, terminal, and successful workflow, break-even price, payback, and other receipt-bound outputs.[^economics-calculator]

The sensitivity engine varies explicit axes including volume, exception/retry/review behavior, labor, model/tool cost, fixed cost, price/value, and procurement delay. It evaluates a bounded grid, detects failure thresholds, represents discontinuities, and caps the grid at 200 cells.[^sensitivity]

**Assessment:** implemented and well tested as deterministic what-if arithmetic; not calibrated as a predictor of what the input values will become.

This distinction is crucial:

```text
Current capability:
assumed future workload/cost inputs -> deterministic economics outputs

Missing capability:
tenant and traffic growth -> future workload/cost inputs with validated error bounds
```

### 2. Economics evidence: sound lineage, narrow capacity evidence

The evidence path uses immutable, tenant-bound outcome and spend lineage. It distinguishes attempted, admitted, terminal, successful, retried, censored, and reopened work instead of counting mutable task state.[^economics-contract]

The focused capacity test builds a snapshot over 4,003 events representing 2,001 attempted runs and checks that attempts do not inflate successful or terminal outcomes. A second test exercises 400 settled outcomes.[^economics-capacity-test] The canonical contract records a 53 ms first materialization and 3 ms cached replay on local PostgreSQL, while warning that the test's 60-second bound is only a pathological-regression guard.[^economics-capacity-record]

**Assessment:** implemented, correctness-tested, and narrowly benchmarked. This is not a full API/worker/database throughput benchmark and should not be extrapolated to tenant capacity.

### 3. Current-state capacity and resilience: useful observation, incomplete ceilings

Company OS already emits eight separate capacity dimensions rather than hiding them in one score:

1. execution slots;
2. daily budget;
3. skills;
4. human review;
5. provider quota;
6. queue/SLA;
7. memory/context growth;
8. quality.

The architecture review states that execution and budget have authoritative ceilings while other limits are partial or unknown.[^capacity-review] The code exposes null throughput or limit values for human review, queue, and memory where there is no measured owner, which is the correct behavior.[^capacity-vector]

The transactional capacity guard locks the company policy row and counts occupied canonical task slots, including reserved Beads claims. It is an enforcement mechanism, not a predictive model.[^capacity-guard]

**Assessment:** implemented and tested as present-state observation and admission control; not calibrated for future saturation.

### 4. PostgreSQL connection budgeting: a valid invariant, not a throughput model

The connection model defines:

```text
B = max_connections - reserved - headroom - fixed_pools

API pool cap    = min(measured API concurrency, floor(0.60 * B / API replicas))
worker pool cap = min(measured worker concurrency, floor(0.40 * B / worker replicas))
```

and fails deployment if all pools plus reserves exceed `max_connections`.[^pool-model] The code opens four pairwise-distinct least-privilege runtime lanes with defaults of 20 runtime, 4 executor, 4 reconciler, and 10 read-only connections per process.[^database-pools]

The initial documented envelope is `M=300`, two API replicas, four worker replicas, and a recommendation to begin at 32 API and 12 worker connections rather than the mathematical cap.[^pool-model] The admission script verifies arithmetic boundaries, and its contract test checks the exact-capacity and one-over cases.[^pool-gate][^production-proof-contract]

**Assessment:** implemented and mechanically tested. It protects the server from aggregate pool overcommit, but a safe connection count says nothing about sustainable RPS or latency.

### 5. Scenario Lab and prediction tools: rehearsal, not forecasting science

The generic Scenario Lab accepts names such as `forecast` and `capacity`, but its type inference is keyword matching, its recommendations are rule-generated, and its generic confidence starts from a fixed heuristic. The source explicitly labels legacy confidence as non-statistical and states that the generic path did not use an external simulator.[^scenario-lab]

The legacy scenario simulator asks an LLM to invent branch labels, narratives, and confidence values. Despite its “parallel” description, it currently awaits each branch sequentially, then averages the model-reported confidence. Tests cover parsing, defaults, and serialization—not forecast accuracy.[^legacy-simulator]

**Assessment:** implemented for structured thinking and operator rehearsal; uncalibrated and unsuitable for capacity commitments.

### 6. Pilot metrics: the right calibration substrate, not yet populated enough

The pilot collector records manual baseline time, agent runtime, human intervention, tool calls, error rate, recovery time, and cost per run. It refuses effect estimates for one-arm, underpowered, or missing observations. Its minimum of ten runs per arm is explicitly a noise floor, not a statistical power calculation.[^pilot-metrics]

The task trail records that the approved workflow-economics baseline had zero later snapshots, events, runs, or reports and therefore no prediction-versus-observation window.[^calibration-gap]

**Assessment:** implemented and tested collector; no evidence of whole-system forecast calibration.

## What a real Company OS scale forecast must model

A credible model needs three layers. Company OS has much of layer 3, part of layer 2, and little calibrated evidence for layer 1.

### Layer 1 — Demand and workload generation

Inputs must be measured per customer segment and workflow version:

- active tenants and growth;
- active operators per tenant;
- workflows per tenant per day;
- tasks per workflow;
- admitted runs, retries, reopens, and recoveries per task;
- model turns, input/output tokens, and tool calls per run;
- approval/review probability and active review seconds;
- artifact and trace bytes per run;
- retention period and deletion/legal-hold behavior;
- peak-to-average ratio and correlated bursts from schedules or external events.

The existing economics evidence already provides several of these denominators, but no production demand model predicts them.

### Layer 2 — Resource and queue conversion

The model should convert demand into independent resource vectors:

```text
run arrival rate       = workflow arrival rate * runs per workflow
worker concurrency     ~= run arrival rate * mean run service time
review concurrency     ~= review arrival rate * mean active review time
provider demand        = runs * turns/run * tokens/turn and tool calls/run
database transactions  = endpoint/run events * measured transactions/event
database occupancy     ~= transaction arrival rate * mean transaction duration
WAL/storage growth     = rows/event * bytes/row + index/WAL amplification
object storage growth  = runs * object bytes/run * retention multiplier
```

These are starting identities, not fitted constants. Distributions and tail behavior matter: p95/p99 service time, burst arrival patterns, retries, provider throttling, and lock waits produce queues that averages hide.

### Layer 3 — Economics and decision thresholds

Feed the measured outputs of layers 1 and 2 into Workflow Economics:

- `workflow_volume` from observed and forecast arrivals;
- `variable_cost_per_workflow` from provider, compute, storage, database, and tool costs;
- `fixed_cost_per_window` from reserved infrastructure and operations;
- `active_human_review_seconds_per_workflow` from review receipts;
- loaded labor rate from operator-supplied finance evidence;
- price/customer value and procurement delay from qualifying commercial evidence.

The sensitivity engine can then show where margin, payback, human-review capacity, or other explicit policies fail. This reuses the repository's strongest forecasting asset without pretending it predicts demand.

## Likely scaling bottlenecks

These are hypotheses grounded in current architecture. Their order must be verified under representative load.

### 1. Provider latency, quota, and spend

Agent runs are long-lived compared with ordinary CRUD. Model/provider service time and quota will likely govern concurrent worker demand before simple API CPU does. Company OS observes provider readiness and quota, but the system-dynamics review says fleet-wide sampling and complete quota ceilings remain incomplete.[^capacity-review][^thresholds]

**Measure:** admitted/started/finished runs, queue age, provider latency and error class, tokens, tool calls, retry/recovery amplification, quota utilization, and cost per successful workflow.

### 2. Human-review queue

Human review can become the real carrying-capacity limit even when compute scales. The current vector observes backlog but has no authoritative throughput limit.[^capacity-vector]

**Measure:** review arrival rate, active seconds, elapsed approval latency, reviewer availability by skill, abandonment/timeout, and correction/reopen rate. Do not substitute approval waiting time for labor; the economics contract deliberately keeps them separate.[^economics-contract]

### 3. PostgreSQL lock and write amplification

Correctness uses tenant transactions, append-only evidence, triggers, RLS, advisory locks, and explicit `FOR UPDATE` ordering. The company capacity path intentionally serializes canonical slot creation on one company policy row.[^capacity-guard] This is safe and may become a hot lock for a single very active tenant. Durable queues use `SKIP LOCKED` in several workers, which supports horizontal consumers, but each path still needs measured service rate and queue age.[^queue-workers]

**Measure:** pool checkout p50/p95/p99, transaction duration, `pg_stat_statements`, CPU, cache hit rate, IOPS, WAL bytes, checkpoints, autovacuum lag, dead tuples, row/index growth, lock wait time, deadlocks, and the top statements/triggers by total time.

### 4. Connection multiplication across roles and replicas

Every service process opens separate runtime/executor/reconciler/read-only pools, so replica count multiplies the configured connections.[^database-pools] The repository's static gate addresses this arithmetic but not checkout contention or unnecessary idle pools.

**Measure:** sessions by role and process, active/idle ratio, checkout latency, timeouts, and DB CPU at each replica count. Scale pools only from measured concurrent transactions, not HTTP concurrency.

### 5. Analytical scans and snapshot memory

The economics contract states that first materialization memory grows linearly with window events.[^economics-capacity-record] Large retention windows and large outcome lineage arrays can therefore pressure API memory and database I/O even if cached replay is fast.

**Measure:** rows scanned, bytes returned, peak process RSS, snapshot duration, cache/replay hit rate, and per-tenant window size. Promote incremental aggregates or partitioned summaries only after identifying a real threshold.

### 6. Memory/vector indexes and retention

Company OS uses PostgreSQL full-text and pgvector. The migration history itself records a 224 MB vector-index case and removes a write-amplifying index.[^vector-index-bloat] Vector recall/latency, index build time, and retention will become distinct capacity dimensions.

**Measure:** embedding rows and bytes per tenant, recall quality, p95 query latency, index size, maintenance/build duration, update rate, and dead tuples. Keep quality in the gate; a faster retrieval result with degraded recall is not a scale success.

### 7. Artifact payloads

The schema already establishes the correct split: PostgreSQL stores pointers and metadata while bulky payloads live in S3-compatible storage.[^blob-schema] The implementation supports S3-compatible endpoints and bounds individual API uploads/readbacks.[^object-storage][^blob-api]

**Measure:** bytes and object count per run, request latency, orphaned object/index rate, lifecycle/retention deletion, egress, and cost. Avoid moving large payloads back into PostgreSQL.

## AWS target architecture

### Recommended first production shape

| Concern | Initial AWS choice | Reason grounded in Company OS |
|---|---|---|
| Operational ledger | **RDS for PostgreSQL, Multi-AZ** | Preserves SQLx, migrations, RLS, roles, triggers, advisory locks, transactional outboxes, and pgvector instead of redesigning authority. |
| Staging | **Separate RDS PostgreSQL deployment** | Staging must exercise the same managed PostgreSQL behavior, roles, extensions, backup, and failover as production. |
| Review apps | **Isolated databases on a non-production PostgreSQL deployment, or retained Neon branches** | Database-per-review is simpler than schema-per-review because migrations create roles/functions and assume database-level objects. Review data must be synthetic/sanitized. |
| API and workers | **Separately scalable stateless services** (for example ECS/Fargate) | API, executor, reconciler, and read-only roles already have separate pools and responsibilities. Scale each from its own queue/latency metric. |
| Bulky artifacts | **S3** | The S3-compatible object-store path and PostgreSQL pointer index already exist.[^object-storage][^blob-schema] |
| Secrets | **AWS Secrets Manager + KMS** | Five database login lanes and external-provider credentials require independent rotation and blast-radius control. |
| Metrics/logs/traces | **CloudWatch and/or the existing OTLP feature** | Forecast calibration requires durable workload, latency, spend, and error observations. The repository already has an optional OTLP feature.[^cargo-features] |
| Backups/recovery | **RDS automated backups/PITR plus restore drills** | Managed backup availability is not proof that Company OS roles, extensions, and invariants restore correctly. The repository already defines backup/restore proof contracts.[^production-proof-contract] |

### RDS first; Aurora on evidence

Start on ordinary RDS PostgreSQL unless a representative load test shows that the required envelope needs Aurora's read scaling, failover characteristics, storage behavior, or serverless elasticity. Aurora does not remove the need to test SQL semantics, role provisioning, pgvector, connection pinning, transaction latency, and failover behavior.

The promotion rule should be measurable: choose Aurora only if the RDS candidate fails an approved SLO or recovery objective at a materially higher total cost/risk than Aurora in the same replayed workload.

### Why DynamoDB should not replace PostgreSQL

The canonical build is explicitly PostgreSQL-only and SQLx is compiled with PostgreSQL/migrations support.[^cargo-features] Startup accepts only PostgreSQL URLs.[^database-pools] The role bootstrap and migrations depend on:

- multiple LOGIN and NOLOGIN roles with exact membership;
- RLS and a `BYPASSRLS` administrative role;
- `SET ROLE` on connection creation;
- `SECURITY DEFINER` functions and triggers;
- multi-row transactions and foreign keys;
- advisory locks and row locks;
- append-only event ledgers plus mutable projections;
- full-text search and pgvector.

The role bootstrap also installs pgvector before migrations because the migration owner cannot install it itself.[^role-bootstrap]

DynamoDB uses a different data and transaction model. Replacing PostgreSQL would mean reimplementing the ledger, authorization, invariants, queues, migrations, queries, analytics, and most integration tests. That work adds risk without solving an observed bottleneck.

DynamoDB may later be useful for a narrow, derived, non-authoritative workload—such as a very high-volume idempotency/cache table whose loss can be rebuilt—only after a measured PostgreSQL hot path justifies it. It must not become a second operational truth.

### RDS Proxy / PgBouncer caution

Do not assume that a proxy automatically multiplies database capacity. Company OS performs session-level `SET ROLE` and `SET statement_timeout`/`idle_in_transaction_session_timeout` in SQLx's `after_connect` hook.[^role-session-state] It also uses advisory locks. A transaction-pooling proxy may pin or reject these semantics, eliminating multiplexing benefits or changing behavior.

Run the full role/RLS/advisory-lock/failover suite through the exact proxy mode before adoption. Direct TLS connections with correctly budgeted pools are the safer starting point if proxy behavior is ambiguous.

## AWS compatibility gate before commitment

Provision a disposable RDS PostgreSQL candidate and require all of the following:

1. **Role bootstrap:** create all exact LOGIN/NOLOGIN roles and memberships, including the administrative `BYPASSRLS` role, then pass startup identity validation.[^role-bootstrap][^role-session-state]
2. **Extensions:** install the exact `vector` and `pgcrypto` versions required by migrations.[^role-bootstrap][^pgcrypto]
3. **Schema:** apply every SQLx migration with the dedicated migration principal; no application runtime role may own public objects.[^database-pools]
4. **Security:** pass tenant RLS, forged-tenant, role-escalation, `SECURITY DEFINER`, and runtime-grant suites.
5. **Concurrency:** pass task/capacity/advisory-lock races and all `SKIP LOCKED` worker tests through the production connection path.
6. **Load:** run the mixed workload described below, not only task creation. Capture DB, process, queue, and provider evidence.
7. **Failover:** force a database failover during reads, writes, worker claims, and terminal settlement; verify retry idempotency, no duplicate effects, bounded recovery, and honest refusal receipts.
8. **Backup/PITR:** restore into a new deployment and verify roles, memberships, extensions, representative receipts, object pointers, and RLS boundaries.
9. **Vector retrieval:** load representative memory volume and verify recall and p95/p99 latency before and after failover/maintenance.
10. **Cost:** capture database, compute, provider, S3, logging, and active human-review cost per successful workflow.

First-party AWS references for this gate:

- [Amazon RDS for PostgreSQL extensions](https://docs.aws.amazon.com/AmazonRDS/latest/UserGuide/Appendix.PostgreSQL.CommonDBATasks.Extensions.html)
- [Amazon RDS Multi-AZ deployments](https://docs.aws.amazon.com/AmazonRDS/latest/UserGuide/Concepts.MultiAZ.html)
- [Amazon RDS Proxy](https://docs.aws.amazon.com/AmazonRDS/latest/UserGuide/rds-proxy.html)
- [Aurora PostgreSQL and pgvector](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/AuroraPostgreSQL.VectorDB.html)
- [DynamoDB transactions](https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/transaction-apis.html)

These links are inputs to the proof, not substitutes for it.

## Bounded scale tiers

The following tiers are evidence gates, not marketing capacity claims.

| Tier | Bound | What the repository supports saying | Promotion evidence required |
|---|---|---|---|
| **T0 — Local correctness** | Docker PostgreSQL, one local stack | The product is designed around PostgreSQL and extensive database integration tests. | Full focused suites, migrations, role bootstrap, backup/restore smoke. |
| **T1 — Economics component envelope** | 4,003 window events / 2,001 attempts; separate 400-outcome test | Snapshot exactness is tested at these component volumes; historical local first-build/replay measurements exist. | Repeat on candidate AWS DB with process memory, query, and p95/p99 evidence. |
| **T2 — Default multi-tenant stress target** | 20 tenants × 25 task writes; client concurrency 8 | A bounded harness exists for 500 governed writes and one cross-tenant denial. No checked-in result was found. | Execute on staging; add latency/error histograms and realistic mixed workload. |
| **T3 — Harness maximum, still not a capacity claim** | Up to 200 tenants, concurrency 64, 500 rows/tenant (100,000 task writes) | The script refuses values above this bound. The number is a safety cap, not a proven ceiling. | Sustained/soak run, no row loss/isolation breach, approved SLOs, DB/queue/resource evidence. |
| **T4 — Initial database connection envelope** | `max_connections=300`, 2 API replicas, 4 worker replicas; documented starting pools 32/12 | The static formula admits the configuration. It does not establish throughput. | Representative mixed load under peak and failover; at least 20% DB connection headroom and approved tail latency/error/queue SLOs. |
| **T5 — Beyond initial production** | No honest numeric bound yet | No repository evidence supports a tenant, RPS, or workflow ceiling. | Calibrated forecast and repeated load/soak/failover results with prediction error inside an approved band. |

The current harness exercises task creation only. The production workload must mix:

- task/goal/project reads and writes;
- admission and canonical run creation;
- worker claim, heartbeat, tool receipts, terminal settlement, reopen, retry, and recovery;
- event/trace derivation queues;
- memory full-text/vector reads and writes;
- Scenario Lab/economics snapshot construction;
- list/dashboard read models;
- object-store put/get/index operations;
- tenant hot-spot and noisy-neighbor cases;
- migration, backup, and failover background load.

## Forecast calibration program

### Phase 1 — Instrument the coefficients

For every workflow version and tenant segment, persist daily/weekly coefficients:

- workflows, tasks, runs, retries, reopens, recoveries;
- run and transaction service-time distributions;
- database statements/transactions/WAL bytes per successful workflow;
- model turns, tokens, tool calls, provider errors, and spend;
- human-review probability, active seconds, and queue latency;
- artifact/trace bytes and retention;
- success, correction, error, rollback, and quality metrics.

Use exact lineage where it exists; mark estimates and unknowns explicitly.

### Phase 2 — Produce versioned forecasts

Each forecast should bind:

- a demand-model version;
- coefficient observation windows and cohort;
- low/base/high assumptions;
- infrastructure configuration and prices;
- predicted p50/p95/p99 latency, queue age, resource utilization, spend, human load, and quality;
- explicit saturation and discontinuity thresholds;
- a digest and immutable receipt.

Workflow Economics can already calculate the economic outputs once these inputs are supplied.

### Phase 3 — Backtest instead of trusting “confidence”

At each forecast horizon, record actual outcomes and calculate:

- absolute and percentage error by metric;
- bias (systematic over/under prediction);
- interval coverage for low/high bands;
- error by tenant segment and workflow version;
- threshold false positives/false negatives;
- model drift after infrastructure, provider, prompt, or workflow changes.

Do not use LLM-authored confidence as statistical confidence. Promote a forecasting model only after enough non-overlapping horizons meet pre-registered error and coverage criteria. The current task trail explicitly lacks this prediction-review step.[^calibration-gap]

### Phase 4 — Close the control loop carefully

Initially, forecast outputs should remain advisory. They may propose pool, replica, budget, review-staffing, or provider changes, but they should not mutate execution policy automatically. This matches the existing resilience architecture, where measurements and detector evidence do not silently grant operational authority.[^capacity-review]

## Decision

1. **Keep PostgreSQL and SQLx.** They are fundamental to Company OS correctness, not incidental implementation choices.
2. **Use RDS PostgreSQL Multi-AZ first on AWS**, after the exact role/extension/migration compatibility gate.
3. **Use S3 for bulky artifacts**, preserving PostgreSQL pointers and metadata.
4. **Do not adopt DynamoDB as the ledger.** Consider it only for a proven, rebuildable side workload after measurement.
5. **Treat Aurora as a measured upgrade**, not a default requirement.
6. **Use existing Workflow Economics as the economic sensitivity layer.** Do not call it a whole-system scale forecaster.
7. **Build and backtest the missing workload/resource model** before making tenant, RPS, or savings claims.

## Immediate 30-day proof sequence

1. Provision a disposable RDS PostgreSQL candidate and run role/extension/migration compatibility.
2. Run the existing economics capacity tests on that candidate and capture actual timings and memory.
3. Execute the default 20-tenant stress harness, then extend it to a mixed workload with latency histograms.
4. Re-run at increasing bounded levels until an approved SLO fails; preserve the first failing and last passing artifacts.
5. Run Multi-AZ failover during active claims and terminal settlement.
6. Restore a backup into a new candidate and verify roles, RLS, receipts, extensions, and object pointers.
7. Populate the existing pilot/economics evidence with post-baseline observations.
8. Publish the first forecast receipt, wait for the horizon, and record prediction versus observation before any scale claim is promoted.

## Primary repository sources

[^economics-contract]: [`docs/company-os/workflow-economics-contract.md`](../company-os/workflow-economics-contract.md), especially “Purpose and authority,” “Formula version 1,” and “Measured capacity and failure behavior.”
[^economics-calculator]: [`src/company_os/workflow_economics/calculator.rs`](../../src/company_os/workflow_economics/calculator.rs), lines 59–484.
[^sensitivity]: [`src/company_os/workflow_economics/sensitivity.rs`](../../src/company_os/workflow_economics/sensitivity.rs), lines 20–340; the report states its bands are not statistical intervals.
[^economics-capacity-test]: [`src/company_os/workflow_economics/evidence.rs`](../../src/company_os/workflow_economics/evidence.rs), lines 1224–1397.
[^economics-capacity-record]: [`docs/company-os/workflow-economics-contract.md`](../company-os/workflow-economics-contract.md), lines 188–205.
[^capacity-review]: [`docs/company-os/SYSTEM_DYNAMICS_ARCHITECTURE_REVIEW_2026-08-23.md`](../company-os/SYSTEM_DYNAMICS_ARCHITECTURE_REVIEW_2026-08-23.md), lines 55–69 and 95–105.
[^capacity-vector]: [`src/company_os/company_resilience.rs`](../../src/company_os/company_resilience.rs), lines 644–724.
[^capacity-guard]: [`src/company_os/company_capacity.rs`](../../src/company_os/company_capacity.rs), lines 8–99.
[^thresholds]: [`src/company_os/company_resilience/thresholds.rs`](../../src/company_os/company_resilience/thresholds.rs), lines 127–450.
[^pool-model]: [`docs/company-os/POSTGRES_POOL_CAPACITY_MODEL.md`](../company-os/POSTGRES_POOL_CAPACITY_MODEL.md), lines 5–36.
[^pool-gate]: [`scripts/company-os-pool-capacity-check.sh`](../../scripts/company-os-pool-capacity-check.sh), lines 1–17.
[^database-pools]: [`crates/company-os-core/src/database.rs`](../../crates/company-os-core/src/database.rs), lines 9–27, 123–274, and 326–337.
[^role-session-state]: [`crates/company-os-core/src/database.rs`](../../crates/company-os-core/src/database.rs), lines 277–323 and 340–537.
[^scenario-lab]: [`src/company_os/scenario_lab.rs`](../../src/company_os/scenario_lab.rs), generic run and normalization/recommendation/confidence logic around lines 529–671 and 1271–1622.
[^legacy-simulator]: [`src/scenario_simulator.rs`](../../src/scenario_simulator.rs), lines 1–143 and 373–434.
[^placeholder-forecast]: [`src/company_os/business_data.rs`](../../src/company_os/business_data.rs), lines 679–701.
[^pilot-metrics]: [`src/company_os/workflow_economics/pilot_metrics.rs`](../../src/company_os/workflow_economics/pilot_metrics.rs), lines 1–118 and 236–360.
[^calibration-gap]: [`tasks/todo.md`](../../tasks/todo.md), lines 8892–8918 and 12928–12940.
[^stress-harness]: [`scripts/company-os-multitenant-stress.sh`](../../scripts/company-os-multitenant-stress.sh), lines 1–114.
[^production-proof-contract]: [`scripts/company-os-production-proofs.test.mjs`](../../scripts/company-os-production-proofs.test.mjs), lines 8–130.
[^queue-workers]: [`src/company_os/trace_derivation_reconciler.rs`](../../src/company_os/trace_derivation_reconciler.rs), lines 65–100; [`src/company_os/replanner.rs`](../../src/company_os/replanner.rs), around lines 520–540; [`src/company_os/wait_poller.rs`](../../src/company_os/wait_poller.rs), around lines 812–875.
[^vector-index-bloat]: [`migrations/20260801080000__memory_company_scope_updated_at_index.sql`](../../migrations/20260801080000__memory_company_scope_updated_at_index.sql), lines 1–31; [`migrations/20260801100000__memory_is_latest_index_removal.sql`](../../migrations/20260801100000__memory_is_latest_index_removal.sql), lines 1–20.
[^blob-schema]: [`migrations/20260525150000__company_blob_artifacts.sql`](../../migrations/20260525150000__company_blob_artifacts.sql), lines 1–29.
[^object-storage]: [`src/object_storage.rs`](../../src/object_storage.rs), lines 1–61, 144–181, and 309–340.
[^blob-api]: [`src/company_os/blob_artifacts.rs`](../../src/company_os/blob_artifacts.rs), lines 63–213.
[^cargo-features]: [`Cargo.toml`](../../Cargo.toml), lines 79–112 and 180–191.
[^role-bootstrap]: [`infrastructure/docker/postgres-init/10-company-os-roles.sh`](../../infrastructure/docker/postgres-init/10-company-os-roles.sh), lines 1–183.
[^pgcrypto]: [`migrations/20260829030000__pgcrypto_for_extension_effect_digests.sql`](../../migrations/20260829030000__pgcrypto_for_extension_effect_digests.sql), lines 1–25.
