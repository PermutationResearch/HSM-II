# Agent Substrate sandbox backend

Company OS can optionally use an [Agent Substrate](https://github.com/agent-substrate/substrate)
environment as a task/run-scoped compute backend. Company OS remains the
control plane: task authority, capability grants, approval policy, tool-cycle
receipts, run evidence, and reconciliation stay in Company OS. Agent Substrate
owns only the remote environment lifecycle, filesystem, and process execution.

This is an integration with the public Environment API protocol used by
[`pi-agent-substrate`](https://github.com/wolfiesch/pi-agent-substrate), not a
replacement runtime and not a cluster installer.

## Build and configure

The backend is deliberately opt-in and is not part of the default `full`
composition:

```bash
cargo build --bin hsm_console --features full,agent-substrate
```

An operator supplies the endpoint and any bearer token through the deployment's
secret manager before starting Company OS:

```bash
export HSM_AGENT_SUBSTRATE_ENDPOINT=https://substrate.example.internal
export HSM_AGENT_SUBSTRATE_ATESPACE=ate-env
export HSM_AGENT_SUBSTRATE_TOKEN='…' # optional; never a tool parameter
export HSM_AGENT_SUBSTRATE_TIMEOUT_SECS=30 # optional, 1–120
```

The endpoint must be a root `https://` URL without credentials, a path, query,
or fragment. Plain HTTP is accepted only for loopback development endpoints.

## Tool contract

Feature-enabled registries expose `company_agent_substrate`. Every invocation
must run through an authenticated, task-bound Company OS `ToolRegistry` call.
The model-facing schema deliberately has no `company_id`, `task_id`, `run_id`,
or environment selector. The registry passes the already-admitted private
tool-cycle scope to the tool, which derives a SHA-256-based DNS label from that
company/task/run tuple. Supplying caller-owned authority fields is refused and
ledgered as `task_events.dispatch_refused`.

Supported actions are:

| Action | Effect |
| --- | --- |
| `create`, `status`, `suspend`, `delete` | Environment lifecycle. `delete` requires the exact derived ID as `confirm_environment_id`. |
| `reconcile` | Observes authoritative remote environment, file, or process state and settles one unresolved Company OS operation when the outcome is provable. |
| `read`, `write` | Bounded file I/O using UTF-8 or base64. |
| `shell` | Starts `sh -lc` in the environment; foreground mode collects bounded output, background mode returns a process ID. |
| `process` | `status`, paginated `logs`, or `kill` for a known process ID. |

The descriptor advertises the maximum `external_mutation` effect, while live
admission is action-sensitive. Status, reads, and process status/logs receive
only `network:read`; lifecycle, writes, and kill receive `network:write`; shell
also requires `subprocess:execute`. All calls still enter ToolRegistry scope,
approval, tool-cycle journal, and evidence machinery.

Before each remote mutation, Company OS persists an operation intent. Settlement
is an append-only operation event (`prepared`, `applied`, `failed`,
`reconciliation_required`, `reconciled`, or `refused`). An unknown remote
outcome creates a durable reconciliation fence, and later mutations are refused
until `action=reconcile` proves and records the outcome. This is independent of
the model-visible error metadata and survives worker restarts.

Company OS persists every process ID returned by a successful shell start.
Suspension loads that authoritative inventory, refreshes every process from the
remote service, and refuses—with a task-ledger receipt—while any tracked process
is active or cannot be proven inactive. Callers cannot submit an empty or
partial `process_ids` list. Status observations and kills also update the
Company OS process projection; kill is refused for an untracked process.

Guest filesystem/process traffic activates a suspended environment according to
Agent Substrate semantics. Company OS records its workflow continuation and
tool receipts, but it does not claim to have independently proven a particular
cluster's memory-checkpoint or restore behavior. Operators should run the
upstream cluster proof before relying on that property in production.

## Verification

Run the feature-specific checks after changing the backend:

```bash
bash scripts/cargo-reliable.sh check --lib --features agent-substrate
bash scripts/cargo-reliable.sh test --lib --features agent-substrate
```

The focused database-backed tests cover registry-supplied authority,
scope-derived environment identity, intent/settlement transitions, replay
blocking, reconciliation, Company OS-owned process suspension safety, refusal
receipts, endpoint validation, protocol identity validation, and streaming
write chunking. A live cluster smoke remains operator-owned because this
repository never provisions a Substrate cluster.
