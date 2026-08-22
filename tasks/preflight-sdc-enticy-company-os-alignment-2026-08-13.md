# Preflight — SDC Enticy Company OS alignment

Goal: Align the local Company OS binary, migration set and Postgres ledger, then import and verify the SDC Enticy AGM project and 13 tasks.

Risk 1: Uncommitted migrations belong to another active session. If this happens, preserve them, identify ownership and state, and do not publish or rewrite them.

Risk 2: The database contains applied versions that differ from the source migration checksums. If this happens, stop before any migration and report the exact divergence.

Risk 3: Applying the pending migrations fails mid-sequence. If this happens, preserve the database transaction and error evidence and do not retry with weakened safeguards.

Abort if: alignment would require force-pushing, destructive database reset, bypassing migration checks, or overwriting another session's work.

Rollback: create and verify a logical database backup before applying anything.

Confirmation gate: request human approval immediately before the actual database migration after the audit and backup pass.
