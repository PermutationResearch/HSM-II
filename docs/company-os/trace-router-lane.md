# Trace router lane

Small-model routing from **production traces** — not an LLM router.

## Loop

1. **Export** — `trace_router_export_runs` + JSONL under `~/.hsm/trace-router/exports/` (nightly `automation_tick` when `HSM_TRACE_ROUTER=1`)
2. **Train** — `python3 scripts/trace-router/train_router.py export.jsonl`
3. **Propose** — training records an inert `trace_router_deltas` candidate
4. **Review and evaluate** — a principal distinct from the proposer approves;
   held-out and bounded-canary runs bind the exact candidate and baseline digests
5. **Activate** — the governed delta endpoint stores the gate verdict and exact rollback target
6. **Serve** — `route_worker_path` → `{decision, confidence}` on execute-worker
7. **Gate** — `confidence < τ` OR `risk_level >= high` OR `novel_cluster` → frontier (`escalate_to_frontier`)

## API

- `GET .../trace-router/active`
- `POST .../trace-router/export`
- `POST .../trace-router/deltas`
- `POST .../trace-router/deltas/{delta_id}/review`
- `POST .../trace-router/deltas/{delta_id}/activate`
- `POST .../trace-router/versions/{version_id}/rollback`
- `POST .../trace-router/route` (preview)

The legacy direct `POST .../trace-router/activate` route is fail-closed and
creates no authority. `auto_approve` is rejected. No environment variable can
skip review or activation evidence.

Activation requires `evaluation_run_id`, a distinct `canary_run_id`, and a
nonempty `rollback_plan`. The persisted evaluation rows use
`promotion_domain=trace_router`; the canary is capped at 10% traffic and binds
the active baseline and rollback digests. Candidate and active-policy digests
are exposed by the delta-list and active-policy projections.

## Smoke

```bash
export HSM_TRACE_ROUTER=1
bash scripts/trace-router/smoke.sh
```

## Code

`src/company_os/trace_router.rs`, migration `20260525160000__trace_router.sql`


## Unified export (schema v2)

Each JSONL row includes: `trace_id`, `run_id`, `steps[]`, `prior_router_decision`, `label` + `label_source`, `outcome`.

## Sacred loop #6

`bash scripts/company-os-sacred-loops.sh` — test `sacred_loop_trace_router_train_activate_route`.

Propose: `python3 scripts/meta-harness/company_os_promote_trace_router.py --company-id … --policy … --post`

Nightly: `bash scripts/trace-router/nightly-train-activate.sh` retains its
compatibility name, but the automation now trains and proposes only. It does
not activate routing authority.

A/B: `bash scripts/trace-router/ab-smoke.sh`
