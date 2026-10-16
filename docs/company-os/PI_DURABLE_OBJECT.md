# Pi Durable in a Durable Object (OptChat memory, governed self-modification)

Package: [`services/companyos-pi-durable`](../../services/companyos-pi-durable/README.md).
Status: MVP, tested in local `workerd` only, never deployed to Cloudflare.

## What it answers

This is the October 2026 request for a "Pi Durable with OptChat memory that
runs in a durable object and can hack itself", and the question "how do we
have something like optchat and pi durable". Before this package, only
`services/companyos-durable` existed: a local SQLite terminal host. It now has
its own OptChat summary tree and is the reference port that
[optchat.v1.json](optchat.v1.json) is checked against.

## Shape

- **One Durable Object per company bot** (`bot:<company UUID>:<agent UUID>`,
  reached through `POST /wake`); the older name-addressed operator lane is off
  unless `ALLOW_LEGACY_OPERATOR_AGENTS=true`. Each object hosts an
  `@earendil-works/pi-durable` harness whose transcript, tasks and checkpoints
  live in the object's SQLite.
- **Fresh turns over OptChat memory.** Every turn starts fresh from an OptChat
  view: an append-only log, a binary summary tree and a byte-budgeted view,
  with `zoom` and `date` tools. Summaries are built by an alarm-driven
  compactor, and a turn waits for them rather than reading cut text.
- **Company OS governs every effect.** Company OS tools run through the run-grant capability-action contract:
  `authorize`, then the bound route call, then `settle` with a receipt. A
  `require_approval` or `deny` answer runs nothing.
- **Self-modification is approval-gated.** The agent may propose a new prompt
  section and extension code. A version activates only when Company OS returns
  an allow that consumed a separate human's one-shot approval for that exact
  artifact digest. Extension code runs in a Worker Loader isolate with no
  bindings and no network. Rollback is limited to previously approved
  versions, and versions that drift from what was approved roll back
  automatically.

## Relation to the rest of Company OS

- **Rust companion transcript.** The tree mirrors
  `chat_thread_summary_nodes` in spirit, with the same power-of-two spans and
  sha256 source digests. It differs in algorithm (`optchat-binary-v1`,
  model-written) and unit (message rather than turn). The package README has
  the column mapping. It does not depend on the Rust tables.
- **rea is unrelated.** [morluto/rea](https://github.com/morluto/rea) is a
  reverse-engineering MCP server (MIT), not a memory or Durable Object
  system. Only its evidence-digest and stale-plan ideas informed the
  self-update artifacts.
- **Deployment.** Worker Loader (Dynamic Workers) is in open beta and
  available only on the Workers Paid plan. See the package README's deploy
  runbook and its list of what is not implemented (WebSocket streaming, prompt
  cache breakpoints, subagents).
