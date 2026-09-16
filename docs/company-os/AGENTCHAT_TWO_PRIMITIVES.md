# AgentChat input and response primitives

Company OS keeps the durable task, run, governance, and event ledgers as the
authoritative operating record. AgentChat adds a separate conversation-runtime
projection with two independent operations:

1. operation=enqueue appends one typed input (user, tool, webhook, timer, or
   context) to a company-scoped thread. It requires an idempotency key, emits
   agent_chat_input_queued, and does not invoke a model.
2. operation=obtain with a thread_id and no message claims up to 64 pending
   inputs for that thread, invokes the existing governed RuntimeSession, and
   consumes the inputs only after the model run succeeds. `operation=respond`
   remains the compatibility spelling for an immediate legacy message.

The original request shape, { "message": "..." }, remains an immediate
response for compatibility. A queued batch is projected into the legacy
two-role transcript only after successful response settlement. Live claims are
serialized per thread and expire after five minutes so a crashed obtain
operation can be retried.

The queue is not task authority and does not grant execution permission.
External events should continue to enter through their typed, authenticated
Company OS adapters; those adapters may enqueue context or create work
according to their existing policy.

## Company OS Desktop boundary

The Company OS desktop engine exposes the same contract as authenticated RPC:

- `EnqueueCompanyChat` maps to `operation=enqueue` and never starts a model
  turn. The first call may omit `threadId`; the returned Company OS UUID is
  then the continuity key for later calls.
- `ObtainCompanyChat` maps to `operation=obtain` and runs one governed response
  over the pending inputs.

The legacy local cache chat id is a viewport/session identifier, not an implicit
Company OS `thread_id`. The desktop must retain or receive the server-returned
thread UUID before obtaining. Bearer/principal credentials stay in the engine;
the renderer receives only the sanitized enqueue/obtain projection. Existing
ACP `session/prompt` remains the streaming provider seam until a streaming
Company OS AgentChat projection is available.
