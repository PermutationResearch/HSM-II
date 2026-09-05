# Preflight — Gestion Velora governed agent roster (2026-09-03)

Goal: add a Gestion Velora-specific Company OS roster with governed collaboration surfaces, verify the pack contract and runtime wiring, and materialize it only in the existing Gestion Velora tenant after checking for duplicates.

Risk 1: shared checkout contains unrelated edits -> if this happens, touch only the scoped pack, template, test, and onboarding files and preserve all other changes.

Risk 2: a roster entry or UI template drifts from the server-authored manifest -> if this happens, make the manifest the source of truth and add a contract test that fails on missing, duplicate, or unhireable roles.

Risk 3: live activation could duplicate or over-authorize agents -> if this happens, inspect the tenant first, use the idempotent hire-pack route, create only worker roles, and stop on any tenant or authority mismatch.

Abort if: the work would weaken tenant isolation or approval controls, expose credentials, apply unpublished migrations, or mutate a tenant other than Gestion Velora.

Plan:

1. Add a versioned `gestion_velora` industry pack and its specialized UI role metadata.
2. Add contract tests first, run the expected RED checks, then implement the smallest code/config change.
3. Verify focused Rust and Console contracts, TypeScript, formatting/diff health, and shared-tree health.
4. Inspect the live Gestion Velora workforce, materialize the idempotent roster, and configure its governed collaboration surface only if the live tenant identity is confirmed.

Rollback: revert only the scoped manifest/template/onboarding changes; if live materialization is partially applied, do not delete agents automatically—report the exact receipt-backed state and use the governed agent lifecycle surface for any later correction.

## RE-PLAN — live authority boundary

The first live hire-pack attempt was refused with `configured platform authority required for global mutation` because `/hire-pack` fell through the central mutation-scope catch-all. The handler already locks and revalidates `SCOPE_POLICY`, so the safer correction is a narrow route-classification rule for `/hire-pack`; enabling platform authority was rejected as unnecessarily broad. Rebuild and retry only after the focused admission test passes.

## RE-PLAN — governed Codex subscription lane

Goal: allow the explicitly authorized Gestion Velora baseline run to use the authenticated local Codex subscription through `vendor_cli:codex`, while preserving immutable host authority, executor-MCP re-entry, refusal receipts, tenant isolation, and terminal settlement.

Risk 1: a subscription credential could leak into Company OS state or logs -> if this happens: stage only the minimum auth file in a mode-0600 per-run scratch home, redact diagnostics, and refuse the run when staging cannot be verified.

Risk 2: a host-selected binding could widen unattended execution -> if this happens: permit only an explicitly selected Codex binding for the Codex vendor adapter, keep fallback denied, require a model read from the trusted local Codex configuration, and inherit the exact binding for children.

Risk 3: the live supervisor may run stale code or the Codex CLI may reject the staged auth/config -> if this happens: rebuild/restart the supervisor, run deterministic shim/runtime tests, then perform one bounded live retry and report the exact refusal evidence.

Abort if: the fix requires inventing/adopting a model, copying bearer values into task data/logs, bypassing MCP/tool governance, or mutating a tenant other than Gestion Velora.

Rollback: stop before dispatch and remove only the disposable per-run scratch/auth staging; do not delete tenant agents or tasks automatically.
