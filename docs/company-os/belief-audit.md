# Belief Audit is an embeddable Rust library

Belief Audit owns its durable SQLite log in an independent Rust crate. Its
native CLI and optional synchronous HTTP adapter use the same library. No
Company OS process, async executor, Python, or Postgres connection is required.

See the [standalone README](../../services/belief-audit/README.md) for embedding,
build variants, import/replay, archive recovery, and measurements.

The optional `ingest` feature retains raw founder-history exports and derives
quote-grounded statement receipts. `integrations` adds customer-scoped Gmail,
HubSpot and Stripe sync, Google OAuth, local Whisper or API transcription, and
optional model extraction. See the [ingestion guide](../../services/belief-audit/INGESTION.md)
for account setup and CLI examples. These adapters are invoked explicitly;
the default embedded core starts no network or transcription processes.

Company OS is an optional client: `company_belief_audit` remains in the
`scenario-lab` family. Set `BELIEF_AUDIT_URL` and `BELIEF_AUDIT_TOKEN` or
`BELIEF_AUDIT_TOKEN_FILE`; bind the server to the same company ID. Company OS
credentials are never forwarded. Direct Rust embedding needs no HTTP server.

Existing Python v2 SQLite files open in place. Receipt IDs, knowledge times,
correction lineage, archives, and replay digests are preserved. No shared
workflow-economics Postgres data is migrated or deleted.

Architecture clarified by the user on 2026-11-16: Rust, an embeddable library
core, and small native packaging inspired by fx; the durable evidence product
must remain independent of its hosting agent runtime.
