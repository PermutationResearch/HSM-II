# Preflight: host-model/runtime parity (2026-08-21)

Goal: implement and verify immutable host-model binding, typed runtime controls/events, receipts, context/permission provenance, lifecycle surfaces, and operator utilities without overwriting unrelated shared-tree work.

Risk 1: the shared worktree contains unrelated edits -> preserve all unrelated files and make only scoped additive/focused changes.

Risk 2: Rust dependencies or runtime services are unavailable -> run offline/static/focused checks, report the exact blocker, and do not claim compilation or live verification.

Risk 3: host model authority is absent or contradictory -> fail closed and add regression coverage rather than selecting an implicit model.

Abort if: a required change would need destructive cleanup, broad reset, migration/grant modification outside the requested contract, or an unresolved shared-tree conflict.
