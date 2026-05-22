# Experiment spec checklist

Copy into `experiments/<id>/SPEC.md` or use as a review rubric before approving Phase B.

## Problem and scope

- [ ] One-paragraph problem statement and success criterion
- [ ] Explicit non-goals (what we are not trying to show)
- [ ] Baselines named (random, previous SOTA, internal default)

## Metrics

- [ ] Primary metric(s) and direction (minimize / maximize)
- [ ] Secondary metrics (latency, cost, memory)
- [ ] How metrics are computed (script, query, dashboard) and where stored

## Data and splits

- [ ] Data source, license, and PII handling
- [ ] Train / val / test definition; leakage checks noted
- [ ] Versioning: hash, snapshot path, or generation command

## Compute and environment

- [ ] Hardware expectation (CPU/GPU count, disk)
- [ ] Image or lockfile reference (`Cargo.lock`, `uv.lock`, `requirements.txt`, container digest)
- [ ] Wall-clock and step budgets

## Procedure

- [ ] Exact commands in run order (copy-paste safe)
- [ ] Seeds and deterministic flags documented
- [ ] Failure modes and retry policy (if any)

## Artifacts

- [ ] Root directory for this run (`runs/...`, `experiments/.../artifacts/`, etc.)
- [ ] What must be archived for paper/review (configs, plots, tables)

## Sign-off

- [ ] Spec author and date
- [ ] Approver name (or self-approval with stated risk acceptance)
