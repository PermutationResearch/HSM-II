# Belief Audit

This is a standalone Rust library: a durable SQLite log plus deterministic projections.
Keep the default library synchronous and embeddable, with no agent/async runtime,
background threads, network access, or process-global configuration requirements.
The CLI and optional HTTP adapter are thin callers of the same library.
Company OS is an optional client; do not introduce imports from its runtime,
Postgres migrations, agent admission, execution sandboxes, or build machinery.

The user clarified on 2026-11-16: implement in Rust, with fx-style small native
packaging and an embeddable library core. Measure release size and performance;
do not equate a separate process or a Python rewrite with runtime independence.

Store user history outside disposable checkouts by default. Export/restore must
preserve receipt IDs, recording times, correction lineage, and replay digests.
Keep the crate's Cargo workspace independent from the Company OS monolith.
Run Cargo checks on this manifest through the machine build queue. Preserve the
Python v2 SQLite schema, record format, IDs, timestamps, and archive replay digests.
