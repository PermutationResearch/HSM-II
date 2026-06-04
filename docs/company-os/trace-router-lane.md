# Trace router lane

Small-model routing from **production traces** — not an LLM router.

## Loop

1. **Export** — `trace_router_export_runs` + JSONL under `~/.hsm/trace-router/exports/` (nightly `automation_tick` when `HSM_TRACE_ROUTER=1`)
2. **Train** — `python3 scripts/trace-router/train_router.py export.jsonl`
3. **Activate** — `POST .../trace-router/activate` (versioned like `runtime_policy_versions`)
4. **Serve** — `route_worker_path` → `{decision, confidence}` on execute-worker
5. **Gate** — `confidence < τ` OR `risk_level >= high` OR `novel_cluster` → frontier (`escalate_to_frontier`)

## API

- `GET .../trace-router/active`
- `POST .../trace-router/export`
- `POST .../trace-router/activate`
- `POST .../trace-router/route` (preview)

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

Promote: `python3 scripts/meta-harness/company_os_promote_trace_router.py --company-id … --policy … --post --activate`

Nightly: `bash scripts/trace-router/nightly-train-activate.sh` (also in `company-os-harness.sh nightly` when `HSM_TRACE_ROUTER=1`).

A/B: `bash scripts/trace-router/ab-smoke.sh`
