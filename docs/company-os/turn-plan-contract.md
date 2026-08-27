# Turn plan contract (v1)

Every agent-chat turn produces a **`TurnPlan`** before any model or worker call. It is stored on `agent_runs.meta.turn_plan` and emitted on the stream as `{ type: "turn_plan", plan: … }`.

## Lanes

| Lane | Use |
|------|-----|
| `chat` | Chit-chat, short capability, clarifications |
| `worker_lite` | Repo/system inspect, architecture, ambiguous (default bias) |
| `worker_full` | Tools, edits, execution, multi-step |

## Operator intents (UX)

| Intent | Maps from |
|--------|-----------|
| `ask` | `chat` |
| `inspect` | `worker_lite` |
| `execute` | `worker_full` |

## Worker path (one engine)

```text
dispatch → execute-worker → RuntimeSession → hsm_native_worker | rlm_repl | coding_worker
```

`harness_mode: direct_execute_fallback` is a compatibility field name for the
canonical direct runtime path. The extracted `/run` wrapper and Ax gate are
isolated protocol/eval tooling and cannot finalize an operator run.

## worker_lite vs worker_full (mechanical)

| Lane | Tools | Budget |
|------|--------|--------|
| `worker_lite` | Read-only / inspect (`company_*` query, grep, read); no bash/write/edit | `HSM_WORKER_LITE_RLM_MAX_STEPS` (default 6), Hermes ≤4 turns |
| `worker_full` | Mutating tools + bash when justified | `HSM_WORKER_FULL_RLM_MAX_STEPS` (default 12), Hermes ≤8 turns |

Enforced in Rust: `worker_lane` on `execute-worker`, prompt policy, REPL lite guard on mutating `tools.call`.

## Failure table

| Condition | Behavior |
|-----------|----------|
| Supported worker | Direct `execute-worker` runtime path |
| Saved legacy harness profile | Falls back to a supported runtime lane |
| Executor down (rlm_repl) | HTTP 503 typed error — no chat apology |
| Chat classified but actionable | **Promotion** → `turn_upgraded` event, worker dispatch (one-way) |

### Enumerated `fallback_reason`

`harness_unhealthy`, `harness_timeout`, `harness_error`, `stream_init_failed`, `executor_unreachable`, `backend_unsupported`, `canonical_run_disabled`, `canonical_run_incomplete`

## Trace storage

`run_execution_events` table + `GET/POST …/agent-runs/:run_id/execution-events` — keyed by `run_id`, monotonic `event_seq`.

## Stream grammar

`operator_stream_v1` — `turn_plan`, `operator_event` (phases: `routed`, `gathering_context`, `running_worker`, `using_tools`, `finalizing`). Dev pill: `HSM_OPERATOR_CHAT_DEBUG_PLAN=1` adds `route_debug` on stream.

## Env

- `HSM_CANONICAL_WORKER_RUN` — retired compatibility flag; Company execution always uses the direct runtime path
- `HSM_WORKER_BACKEND_EXPERIMENTAL=hsm_native_worker` — opt-in ReAct backend
- `HSM_OPERATOR_CHAT_DEBUG_PLAN=1` — route debug (console pill: future)

Code: `web/company-console/app/lib/turn-plan.ts`, `build-turn-plan.ts`, `canonical-worker-dispatch.ts`.
