# PostgreSQL pool capacity model

Company OS sizes connection pools from a database-wide budget, not independently per process.

## Formula

Let:

- `M = max_connections`
- `R = reserved superuser/maintenance connections` (at least 10)
- `H = operational headroom` (`ceil(0.20 × M)`, at least 20)
- `A = number of API replicas`
- `W = number of worker replicas (all durable workers)`
- `J = other fixed pools` (migrations, schedulers, observability, backup; at least 1)

The allocatable application budget is `B = M - R - H - J`. Configure each API pool as:

`api_pool = min(measured API concurrency, floor(0.60 × B / A))`

and each worker pool as:

`worker_pool = min(measured worker concurrency, floor(0.40 × B / W))`.

The hard invariant is `A × api_pool + W × worker_pool + J + R + H <= M`. Deployment must fail when the replica count and configured pools violate it.

Run `bash scripts/company-os-pool-capacity-check.sh` with the deployment's replica and pool environment variables to enforce that invariant, the 20%/20-connection headroom floor, ten reserved connections, a nonzero fixed allowance, and nonzero API/worker replica pools. The exact-capacity boundary is accepted; one connection over is rejected. Company OS CI runs this default-envelope admission gate on every relevant change.

## Initial production envelope

For `M=300`, `R=10`, `H=60`, `J=20`, two API replicas and four worker replicas: `B=210`; API pools cap at 63 each and worker pools at 21 each. Start below those caps (32 API, 12 worker) until load evidence justifies growth. PgBouncer transaction pooling is recommended for burst absorption, but it does not increase PostgreSQL server capacity and must not hide session-state assumptions.

## Measurement and promotion

Record `numbackends`, active/idle/waiting sessions, pool checkout p50/p95/p99, timeouts, transaction duration, CPU, IOPS, and lock waits during the multi-tenant stress proof. Increase a pool only when p95 checkout exceeds 25 ms while database CPU is below 60%, lock waits are stable, and at least 20% headroom remains. Reduce it when idle sessions consume headroom or database saturation rises.

Recalculate on every replica or worker-count change. Alert at 70% of `M`, page at 85%, and shed non-critical work before 90%. Backup, restore, migrations, and incident access always consume reserved capacity rather than competing with request pools.
