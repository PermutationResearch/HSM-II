# Agents Under Governance: Threading An Authenticated Principal Through Tool Dispatch

Status: attribution transport and policy-gated scope enforcement are implemented
for AgentChat, execute-worker (including prepared branches), native-worker, and
RLM/coding-worker tool re-entry. The database authority boundary is hardened:
`20260810240000__authority_caller_binding.sql` requires runtime
token/delegation lifecycle mutators to present a verified principal-token
proof, and immutable authority events derive their actor from a signed
transaction-local binding. The `PrincipalRef` carried by the harness envelope
contains no bearer value; it is copied into a task-local Company OS tool scope
so model-supplied actor text cannot override the verified identity. Native
`company_tools_batch` dispatch now preflights every child against the same
narrow scope map, while retaining `company_os:tools` as an explicit umbrella
grant; a batch can no longer smuggle a task or memory mutation through a
different child scope.

## Problem (resolved in this slice)

Governance primitives exist at the HTTP boundary but stop before tool dispatch:

- `x-hsm-principal-token` is verified at the HTTP admission boundary and its
  non-secret identity is reused by downstream turns.
- Delegation scope checks (`delegation_enforced_tx`; scope catalog
  `known_scopes()`) are snapshotted once per admitted turn and enforced again
  at the registry choke point.
- HTTP-authenticated principal metadata is attached to AgentChat and every
  execute-worker backend. The native worker and RLM/coding-worker bridges carry
  an attested principal through `PrincipalRef` and a task-local Company OS
  scope; legacy assignment/env fallbacks remain only for unbound internal calls.
- Scope denial is enabled at the registry preflight behind the turn's immutable
  policy snapshot. Mutating Company OS tools are denied before execution when
  no verified principal is present or its exact delegated scope is missing;
  denials append the existing `tool_denied` trail event.

## What already exists (build on, do not duplicate)

| Primitive | Location |
|---|---|
| Token mint/hash/verify | `work_package_governance.rs:354,367,379` |
| Principal resolution + active check | `resolve_principal_tx:428`, `principal_is_active_tx:561` |
| Policy switches (fail-open vs fail-closed) | `policy_setting_tx:489`, `principal_token_required_tx:546`, `delegation_enforced_tx:539` |
| Scope catalog | `known_scopes():38` |
| Governance stamp helper | `governance_context_tx:327`, `with_governance:585` |
| Per-call envelope + principal reference | `ToolCall.harness_run: Option<HarnessRunEnvelope>` (`src/tools/mod.rs:281`), `HarnessRunEnvelope.principal`, registry default `harness_context` (`src/tools/registry.rs:24`) |
| Central dispatch preflight (effect classification, policy gate, SEB, audit trail) | `ToolRegistry::execute` (`src/tools/registry.rs:770`), `RuntimeToolEffect` (`registry.rs:48`) |
| Worker-turn entry points (where the guard is entered today) | `http_api.rs:797`, `http_worker.rs:1502` (`execute_worker_inner:816`), `rlm_tools_bridge.rs:265` |
| DB tables | `migrations/20260709140000__company_principal_tokens.sql`, `20260709130000__company_delegations.sql`, `20260710120000__governance_event_origin.sql` |

## Design

### 1. `PrincipalContext` (transport reference)

```rust
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrincipalContext {
    pub principal: String,          // e.g. "operator:arnaud", "agent:native-worker"
    pub company_id: Uuid,
    pub token_id: Option<Uuid>,     // company_principal_tokens.id used to authenticate
    pub scopes: Vec<String>,        // effective scopes AFTER delegation intersection
    pub on_behalf_of: Option<String>, // grantor principal when acting via delegation
    pub verified_at: DateTime<Utc>,
}
```

Built only by boundary verification (below); never constructed from caller input.

### 2. Verify once at the turn boundary

At each worker-turn entry (`execute_worker_inner`, the `http_api.rs:797` lane,
and `rlm_tools_bridge::call_rlm_tool:265`):

1. Read `x-hsm-principal-token` (reuse `PRINCIPAL_TOKEN_HEADER`).
2. `verify_principal_token_tx` → principal; load active delegations where
   `grantee = principal`; effective scopes = token scopes ∩ delegation
   `action_scope` (agent principals act via delegation from an operator).
3. Missing/invalid token: consult `principal_token_required_tx`. Policy off →
   `PrincipalContext` absent (today's behavior, actor stays "system"). Policy
   on → 401 at the boundary, before any model call.

One DB round-trip per turn, not per tool call.

### 3. Carry it on the envelope, not env vars

Extend `HarnessRunEnvelope` (`src/harness/lh_contract.rs:67`):

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub principal: Option<PrincipalRef>,   // { principal, token_id, scopes, on_behalf_of }
```

- The registry already threads the envelope per `ToolCall` and falls back to
  `harness_context`; setting the turn envelope once at entry covers every
  dispatch in that turn.
- `subagent_delegate` (`lh_contract.rs:96`) copies the parent envelope — add
  scope **attenuation** there: a subagent inherits at most the parent's scopes
  (later: allow the lead to narrow explicitly).
- `PrincipalRef` is data already verified at the boundary; `src/tools` gains no
  DB dependency. Native/RLM entry points currently convert their existing
  attested assignment into this non-secret reference. HTTP entry points still
  need to construct it from `resolve_principal_tx` and effective delegation
  scopes.

### 4. Enforce at dispatch preflight

In `ToolRegistry::execute` (`registry.rs:770`), where `RuntimeToolEffect` is
already classified:

- Map tool → required scope. Start narrow: `company_*` tools whose effect
  `is_mutating()` (`registry.rs:94`) require the matching entry from
  `known_scopes()`; read-only tools require none.
- If the envelope carries a principal lacking the scope → deny, and append a
  `tool_denied` row via the existing `audit_trail` (`registry.rs:26`) with
  `{principal, missing_scope, tool}`.
- If no principal on the envelope → allow (compat) unless a new registry flag
  `require_principal_for_mutations` is set; the worker sets that flag from
  `delegation_enforced_tx` at turn start. Fail-closed is a policy decision that
  lives in Postgres, not a compile-time default.

### 5. Attribution inside company tools

Replace the env-var half of `CompanyToolScopeGuard` with a `tokio::task_local!`
scope `{ company_id, task_id, principal: Option<PrincipalContext> }`
(env vars race across concurrent turns in one process; the existing static
scope half already exists — extend it and keep env vars only as a fallback
for spawned subprocesses). Tools that persist governance events keep
`origin='system'` (internal write path per
`20260710120000__governance_event_origin.sql`) but stamp
`actor = principal.principal` and `payload.on_behalf_of` when present,
via the existing `with_governance` helper.

### 6. Agent identity model

- Agents get stable principals (`agent:<worker-slug>`); humans grant them
  scoped, expiring rows in `company_delegations` (grantor=operator,
  grantee=agent principal, `action_scope` ⊆ operator scopes).
- An agent turn authenticated by an agent token therefore acts as
  `agent:x on_behalf_of operator:y`, and every governance receipt records both.
- Token rotation/revocation already exists in the console Governance panel
  (`GovernanceAdminPanel`, routes `work_package_api.rs:1993-2016`) — no new UI
  needed for v1; the panel's delegation list becomes the agent-authority view.

## Implementation order (each step ships green independently)

1. **Attribution only**: transport envelope + task-local scope is landed for
   HTTP, native, RLM, and coding-worker turns. **Implemented.**
2. **Enforcement behind policy**: registry preflight scope check +
   `tool_denied` audit rows, gated on `delegation_enforced` /
   `principal_token_required` policy settings (default off). **Implemented.**
3. **Subagent attenuation** in `subagent_delegate`, plus RLM bridge parity.
   **Implemented.**
4. **Tests**: focused unit coverage now asserts scope mapping, denied
   dispatch, owner/delegated context derivation, and envelope attribution;
   `cargo check --lib` is green. Full lib-test linking is currently blocked by
   the shared checkout's `No space left on device` condition.

## Open questions

- Scope granularity: `known_scopes()` remains a coarse catalog; per-tool scopes
  may be needed as the product surface expands.
- Token freshness: v1 verifies once per turn. Long turns could re-verify on
  `DatabaseMutation` effects via an injected `Arc<dyn PrincipalVerifier>` on
  the registry — deferred until turn durations justify it.
- `bash`/`write` and other non-company mutating tools: SEB certificates already
  gate them; unifying SEB certificates with principal scopes is a later
  convergence, not v1.
