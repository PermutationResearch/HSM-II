# Admission Ratchet 66 → 0: The Five Decisions

**Bead:** `hsm-self-resolving-principal-admission-zwzy` · **Written:** 2026-08-05 (claude-fable)
**State when written:** `guard_held_across_handler = 66`, 0 classification errors, six families
migrated across five commits (`7a85b45`, `2d547ff`, `14ba5bc`, `a71eb91`, `5d1b68b`, `dc4e619`).

Every remaining guard-held route is blocked on one of the five decisions below — none is
mechanical. Each decision has a recommendation; approving it converts its routes into
normal batches using the proven recipe. Approve, amend, or reject per item.

**Sequencing constraint for all of them:** the tbh.1 fail-closed default flip
(`enforce_delegation` / `require_principal_token` → default true) is uncommitted in the
shared tree as this is written. Every batch below should land AFTER that flip and its
fixture sweep commit, so tests are written against the final posture once instead of twice.

---

## D1 — Authority-model equivalence classes for the inventory (~20 routes)

**Problem.** The gate's `REVALIDATION_EQUIVALENTS` verifier accepts exactly one authority
shape: `resolve/verify_principal_token_tx` + `governance_context_tx` +
`delegation_enforced_tx`. The codebase deliberately has five more, each stronger or
differently-shaped, and none can register handler-owned without gate changes:

| Class | Helper (verified against body today by nobody) | Routes held |
|---|---|---|
| agent-principal | `require_company_agent_principal_tx` (token-mode required + active-agent row lock) | `runtime_policy_deltas` ×3, `eval_packs` ×1 |
| admin-only | `require_company_admin`, `require_admin_tx` (owner/admin role) | `admission_control` ×3, flywheel canary ×1 |
| executor-credential | `authenticate_executor_tx` (registered daemon credential) | `bead_outbox` heartbeat, flywheel bead-evidence + projection-events |
| claim-authority | `precheck_company_agent_principal_tx` + `authenticated_claim_actor` | flywheel claim-offers ×2 |
| selection-author | `authenticated_selection_author_tx` | flywheel `record_selection` (also needs D1b below) |

**Recommendation.** Extend the verifier with named classes, each with its own
body-verified predicate (same verified-not-trusted principle — e.g. the executor class
must reach the credential lookup + company binding; the admin class must reach the
role check). Routes declare their class in the classification document. Do NOT bolt the
generic triple onto these routes: double-authenticating daemons/admins changes semantics
and would 403 the self-improvement and supervision loops under the flipped defaults.

**D1b (sub-item).** `record_selection` additionally calls `build_selector_context(pool)`
mid-transaction (connection amplification). Fix before migrating: convert
`flywheel_context` to take the caller's transaction — single external caller, ~12
executor swaps. Mechanical once approved.

**Also in D1's scope — the genuine gap:** the resolve-only handlers
(`dialogue_api` ×3, `trace_skill_promotion` ×3, `bead_correlation` ×2,
`bead_outbox` post_prepare, `http_governance` ×2, `canonical_promotion` ×1) authenticate a
principal but never consult governance/delegation. These are real posture holes the
fail-closed flip does not close by itself. Recommendation: per-file guards adding the
full triple (semantic addition, so: after the flip lands, with fixtures granting
delegations, one file per commit).

## D2 — The execution-route class (~9 routes)

`call_tool`, `runtime_mesh` dispatch, `http_worker` execute + telemetry,
`external_adapter` wake, `trigger_delivery`, `web_run_api` run, `openapi_connector`
execute, `self_improvement` apply — these launch or resume WORK; they don't just mutate
rows. Holding the company-wide authority lock across a launch is wrong in both worlds
(guard-held today = the deadlock shape; handler-owned lock across a spawn = worse).

**Recommendation.** Classify them `guard_release` with pinned per-route serialization
arguments (the `rlm-tools/tools/call` precedent): admission verified BEFORE launch on a
short transaction, no lock held across the launch itself, argument strings pinned by the
inventory. Each route gets its argument written individually — none inherited.

## D3 — Wall 1: work-package authority family (6 routes)

Delegations / principal-token revoke + rotate / policy. Root-bootstrap +
delegation-EXEMPT authority model; forcing the generic template broke ~10 bootstrap
tests when attempted (recorded on the bead, fully reverted).

**Recommendation.** A dedicated `authority_admin_guard_tx` that recognizes root-bootstrap
explicitly, written together with tbh.1's owner since the flip changes what bootstrap
means. This is the one decision that should NOT be made from this bead alone.

## D4 — Wall 3: workspace_files (6 routes)

Two-phase intent/complete receipts with the FILESYSTEM effect between transactions.
A transaction-scoped lock in phase 1 stops serializing the fs effect; one big
transaction destroys durable-intent-before-effect crash evidence.

**Recommendation.** Keep the two-phase protocol. Take the canonical lock in BOTH phase
transactions plus a path-keyed `pg_advisory_xact_lock` in each; accept that fs effects on
DIFFERENT paths interleave (they are independent files) and state that same-path
interleaving between phases is recorded — not prevented — by the receipt pair, which is
already the protocol's crash story. Alternative if that's unacceptable: per-path session
locks held across both phases, at the cost of pinning a connection (the thing this whole
program removes) — not recommended.

## D5 — Wall 2: method-aware registry patterns (2 routes now, more later)

`context_policy` update/delete can't register because `/context-policies/*` would
capture the read-only `evaluate` POST sibling. **Recommendation:** add
`MutationRoutePattern::method_template(method, path)` and match on `(method, path)` in
`handler_owns_admission`. Small, contained, fully testable; I can implement on approval.

---

**Not covered here:** `connectors` ×5 + `review_artifacts` ×3 belong to the third
session's uncommitted lane. If it stays quiet, reassignment is an operator call, then
those eight follow the normal recipe.

**Arithmetic to zero:** 66 = D1(~20 incl. gap-closers) + D2(9) + D3(6) + D4(6) + D5(2)
+ third-session(8) + flywheel D1b(1) + the residual singles the D1 classes absorb
(dead_star, blob_artifacts, external singles are each in D1/D2 buckets by model).
