# ADR 0003: Service objectives, error budget, and named operational owners

- **Status:** adopted default, 2026-09-15; reversible by the founder
- **Context:** review finding F-006: no numeric availability, latency,
  error-rate, or freshness target existed, no error budget or burn policy, and
  no named human primary or backup for release, on-call, database, security,
  support, or docs.
- **Decision:** `config/company-os-service-objectives.v1.json` adopts, for the
  attended Alpha only: 99.5% health-probe availability over 30 days (216 minutes
  of budget), read p95 500 ms and p99 2 s, admitted-mutation p95 1.5 s and 5xx
  rate under 0.5%, run-settlement freshness under 15 minutes, zero
  ledger/projection drift, and the PITR plan's RPO 5 / RTO 60 / RTO 90 minutes.
  Burn actions at 14.4x/1h, 6x/6h, and 1x/3d. `docs/company-os/OPERATIONAL_OWNERS.md`
  names Arnaud Bellemare as primary for every role and declares every missing
  backup and the missing independent verifier as Beta blockers.
- **What is not decided:** these numbers are not customer commitments, and the
  `instrumentation_status` block records that most SLIs are not yet measured,
  aggregated, dashboarded, or paged. They exist so that a load test, an alert,
  or a rollback has a threshold to be judged against.
- **Owner:** Arnaud Bellemare.
