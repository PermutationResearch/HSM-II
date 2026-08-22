# Execution controller (google/ax adoption)

HSM-II implements a subset of [google/ax](https://github.com/google/ax) (Agent Executor) as **Company OS execution substrate** — durable seq-based logs, fork, single controller routing, and trace UI. This is separate from [@ax-llm/ax](https://github.com/ax-llm/ax) (typed signatures / GEPA); see [`ax-harness-evolution-stack.md`](./ax-harness-evolution-stack.md).

## API

| Endpoint | Purpose |
|----------|---------|
| `GET /api/company/tasks/:id/events?after_seq=N` | Catch-up execution log (AX `--last-seq`) |
| `GET /api/company/tasks/:id/events/stream` | SSE poll using `seq` |
| `POST /api/company/tasks/:id/execution-events` | Append event (harness mirror) |
| `POST /api/company/tasks/:id/fork` | Branch task from `{ from_seq }` |
| `GET /api/company/execution/registry` | List backends + online daemons |
| `POST /api/company/tasks/:id/execute` | Controller dispatch (`backend` field) |

### Backends

| `backend` | Behavior |
|-----------|----------|
| `hsm_native_worker` | HSM-owned ReAct agent loop (`POST …/execute-worker`, `backend=hsm_native_worker`) — thin chat / meta / Ralph. `native_hermes` is a legacy input alias. |
| `rlm_repl` (default substantive) | Executor TypeScript REPL + `…/rlm-tools` host bridge — tool results in variables, not inlined ReAct |
| `claude_harness` | NDJSON `POST {HSM_CLAUDE_HARNESS_URL}/run` → events appended |
| `ax_harness` | NDJSON `POST …/run-ax` → events appended |
| `remote_daemon` | Returns hint; assign `owner_persona` to daemon `agent_ref` |

## Harness mirror

`claude-harness` appends each `CompletionEvent` when `HSM_COMPANY_OS_URL` is set:

```bash
export HSM_COMPANY_OS_URL=http://127.0.0.1:3847
```

## UI

Company Console → **Trace** (`/workspace/trace`): load events, catch-up after `last_seq`, fork from checkpoint.

## Migration

`migrations/20260521120000__execution_event_log_ax.sql` — `task_events.seq`, `tasks.forked_from_*`, `runtime_daemons.execution_*`.
