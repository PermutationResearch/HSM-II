# Persistent Python sessions

Company OS owns persistent Python interpreters through the Executor service. A
session retains Python globals between cells, serializes concurrent cell
requests, bounds every result, expires after inactivity, and is terminated by
an explicit close request or Executor shutdown.

The interpreter is not an ambient host shell. The host pins the Python binary,
runs it in isolated mode, and applies the Executor kernel boundary. The
`python` sandbox profile grants read-only access to the selected workspace and
the exact interpreter runtime roots; it grants no network or process-spawn
authority. Unsupported platforms fail session creation closed.

All routes require `HSM_EXECUTOR_CONTROL_TOKEN`:

| Method | Route | Contract |
| --- | --- | --- |
| `POST` | `/python/session` | `{ "workspaceRoot": "/absolute/path" }` creates a session and returns its sandbox attestation and output limit. |
| `POST` | `/python/session/:id/execute` | `{ "code": "..." }` executes one serialized cell and returns `{ cellId, ok, output, truncated, error? }`. |
| `GET` | `/python/session/:id` | Returns timestamps, execution count, output limit, and sandbox attestation. |
| `DELETE` | `/python/session/:id` | Kills the interpreter, waits for closure, and removes its temporary runtime. |

This is deliberately out of process. It does not change the default policy for
the optional PyO3 optimizer bridge in `src/company_os/python_ffi.rs`.

## Bounded judge receipts

The Executor host, not either sandboxed interpreter, may classify an
unconfirmed Python or JavaScript kernel stop through a provider-neutral
`judge()` seam. Configure the optional local Open JEV adapter with:

```bash
export OPENJEV_BASE_URL='http://127.0.0.1:8766'
export HSM_EXECUTOR_JUDGE_PROVIDER_ORDER='openjev,pinned'
```

`pinned` is always appended as a host-owned deterministic fallback. It does not
ask an LLM for JSON or decode generated text. Every receipt contains the chosen
label, conditional probability map, provider/model identity, latency, and
digests of the bounded input; it is retained with the execution evidence where
an active cell exists.

An unexpected host stop always returns the fixed recovery route
`reconciliation_required`. Even if a judge selects `completed`, that advisory
classification cannot turn missing terminal evidence into success, authorize a
tool, or bypass the existing allow/prompt/deny policy.
