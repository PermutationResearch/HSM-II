# Preflight — Zeron Company OS desktop surfaces (2026-08-17)

Goal: finish and verify the requested Zeron desktop surfaces in `external/company-os-desktop`, with Company OS remaining authoritative for workspace writes, receipts, tasks/goals, memory health, and sanitized activity.

Risk 1: the nested checkout already has shared uncommitted work -> preserve it, inspect diffs, and make only additive focused edits.
Risk 2: GPUI/Rust APIs or nested dependencies may not compile in the current environment -> run the narrowest package tests/checks and report exact failures.
Risk 3: a UI surface may lack a real Company OS endpoint -> keep it projection-only or wire the existing governed RPC method; do not invent a local ledger/cache authority.

Abort if: completing a requested feature requires destructive changes, a new unaudited authorization boundary, or overwriting another agent's overlapping edits.
