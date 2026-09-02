# Replayable session kernel

The reusable session kernel lives in
crates/hsm-agent-runtime/src/session_kernel. It is a provider-neutral,
in-memory reducer over an ordered SessionEvent journal. Company OS remains
authoritative for company/task/run tenancy, admission, approvals, spend,
external effects, and persistence.

## Contract

SessionAggregate accepts contiguous, actor-attributed events and exposes:

- replay to rebuild a session without invoking providers, tools, or
  continuations;
- rewind and fork_at for historical checkouts and explicit branch provenance;
- projection and projection_snapshot for one typed read model;
- append_with_patch for the patch stream consumed by views; and
- journal_digest for replication and staleness checks.

SessionSnapshot is retained only as a compatibility view for older callers.
The aggregate reducer is SessionProjection; the snapshot is regenerated from
that projection after each accepted event. Aggregate serialization stores the
journal and canonical projection and rejects a mismatched projection on load.

## Shared lifecycle seams

- JobRegistry is the bounded job contract. It caps input/output/diagnostics,
  supports cooperative cancellation, distinguishes a hard kill request from
  the adapter's eventual kill settlement, and records terminal outcomes.
- DirectorStack persists serializable frames and replays Pass, Continue,
  stateful continuation, Yield, Push, Done, and Fail decisions. A registered
  Continuation is invoked only when live work resumes; journal replay never
  calls extension code.
- ProviderCapabilityRegistry resolves exact model, provider default, registry
  default, and explicit Unknown compatibility facts. Semantic forced-tool
  requests therefore produce an auditable native-or-prompt-fallback plan.
- ToolLifecycle is a versioned, intent-bearing object with bounded input,
  previews, output, diagnostics, usage, cancellation/kill, and one terminal
  ToolReceipt.
- Transcript implements the active -> finalized -> committed block protocol.
  verify_transcript checks uniqueness, mutability, finalize/commit order,
  exactly-once commits, and append order; history is serialized so a restored
  transcript can be verified rather than silently passing vacuously.

## Company OS seam

src/company_os/session_kernel.rs binds a session id to the existing company_id,
task_id, and run_id identities and provides pure replay and project adapters. A
database/run-event adapter can feed the journal from the existing Company OS
ledger without introducing another database table or authority.
