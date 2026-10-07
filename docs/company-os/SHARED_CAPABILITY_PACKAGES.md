# Shared Capability Packages

This is the Company OS answer to "share one plugin with every agent":

```text
promoted company skill (+ optional promoted workflow version)
  -> immutable package version
  -> company-wide install
  -> every new worker dispatch resolves the same pinned identity
```

The package is **metadata only**. It is not a second plugin runtime, it does
not execute code, and it does not install binaries. `company_skills` and the
workflow definition registry remain the only authorities for what an agent can
actually run. A package pins exact identities from those registries; execution
re-resolves them and fails closed on drift.

Packages may also pin active catalog tools and their vault-reference bindings.
Those references are metadata only: package installation does not create tool
or connector-account grants. See
[`CONNECTOR_BINDINGS_DISCOVERY.md`](./CONNECTOR_BINDINGS_DISCOVERY.md) for the
binding, discovery, cost, and publish-body contracts.

## Runtime path

1. An operator publishes a package from the Console Marketplace. Publishing
   resolves the selector (`skillSlug`, optional workflow definition/version) to
   immutable identities and stores a canonical manifest plus its SHA-256 hash.
2. Installing a package writes the mutable company-wide binding. One enabled
   binding per company is allowed; installing a new one disables the previous.
3. A fresh worker dispatch resolves the active package before adapters, freezes
   it into `NativeWorkerExecutionEnvelope.shared_package`, merges the package
   workflow ref into the execution context, and refuses a conflicting explicit
   skill slug.
4. Worker admission re-resolves the same package inside the admission
   transaction and refuses if the rollout changed in between.
5. Resumed, forked, and delegated child runs replay the parent's exact package
   snapshot instead of picking up a newer rollout mid-tree. An authoritative
   "no package" is preserved the same way.

## Safety gates

Publishing refuses unless the skill is `lifecycle = promoted`, trusted
(`metadata.trust_state = "trusted"`), and enabled, and unless any attached
workflow version is promoted and non-archived.

Execution re-checks every one of those on each dispatch and refuses with a
reason code rather than silently downgrading:

| Condition | Refusal code |
| --- | --- |
| Package row gone or belongs to another tenant | `shared_package_missing` |
| Stored manifest does not match its catalog row | `shared_package_manifest_identity_mismatch` |
| Stored hash does not match the manifest | `shared_package_manifest_hash_mismatch` |
| Skill deleted | `shared_package_skill_missing` |
| Skill slug/version/content hash changed | `shared_package_skill_drift` |
| Skill left `promoted` | `shared_package_skill_not_promoted` |
| Skill lost trust | `shared_package_skill_not_trusted` |
| Skill disabled or quarantined | `shared_package_skill_disabled` |
| Workflow version gone | `shared_package_workflow_missing` |
| Workflow identity or hash changed | `shared_package_workflow_drift` |
| Workflow definition archived | `shared_package_workflow_archived` |
| Workflow version lost promotion | `shared_package_workflow_not_promoted` |
| Tool removed or deactivated | `shared_package_tool_missing` |
| Tool schema or metadata changed | `shared_package_tool_drift` |
| Vault reference removed or no longer authorized for its connector | `shared_package_credential_missing` |
| Rollout changed during admission | `shared_package_changed_during_admission` |
| Worker skill differs from the package skill | `shared_package_skill_conflict` |
| Task already carries a different version of the same workflow definition | `shared_package_workflow_ref_conflict` |
| Child/branch envelope lost the parent snapshot | `shared_package_inheritance_mismatch` |

Refusals surface as ordinary `409` responses so the existing dispatch-refusal
receipt hook ledgers them. A database failure is the one case that maps to
`500` (`shared_package_resolution_failed`) instead of a refusal, so an outage is
never reported as a governance decision.

Publish and install both take the Company OS mutation authority lock, revalidate
admission inside the transaction, and write governed receipts
(`shared_package_published`, `shared_package_installed`,
`shared_package_disabled`).

## Row locking

`company_shared_package_versions` is append-only, so `hsm_company_runtime` holds
only `SELECT, INSERT` on it. PostgreSQL requires `UPDATE` privilege for any
`FOR SHARE` / `FOR UPDATE` target, so the active-package query locks **only**
the mutable binding row (`FOR SHARE OF b`). Locking the package table too made
every fresh dispatch fail with `permission denied` under the runtime role while
passing as the migration owner. See
[grant narrowing and the `FOR SHARE` trap](DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md).

## Current implementation

Schema (`migrations/20260902020000__shared_capability_packages.sql`):

- `company_shared_package_versions` — immutable, append-only guard, RLS, tenant
  composite FK, cascade-safe company deletion.
- `company_shared_package_bindings` — mutable rollout, one enabled per company.

Routes:

- `GET /api/company/companies/{company_id}/shared-packages`
- `GET /api/company/companies/{company_id}/shared-packages/active`
- `POST /api/company/companies/{company_id}/shared-packages/publish`
- `POST /api/company/companies/{company_id}/shared-packages/{package_id}/install`

Code:

- `src/company_os/shared_packages.rs` — manifest types, deterministic hashing,
  resolution, routes.
- `src/company_os/http_worker.rs` — envelope snapshot, pre-dispatch resolution,
  admission recheck, workflow merge, refusal mapping.
- `src/company_os/subagent_delegation.rs`,
  `src/company_os/run_fork_execution.rs` — child and branch inheritance.
- `web/company-console/app/workspace/marketplace/page.tsx` — publish, catalog,
  install/disable, active package and manifest hash.

The Company OS desktop shell serves the same Console UI, so the Marketplace
surface is available there without separate wiring.

## Scope limits

- `agent_id` is threaded through the resolution seam but v1 has only company
  scope. Per-agent overrides can be added without changing execution callers.
- A package pins exactly one skill. Multi-skill packages would need a
  conflict policy for the worker skill slug, which v1 deliberately refuses
  instead of guessing.
- Tool references pin a catalog contract and its credential references; they
  do not grant access. Existing agent tool grants and connector-account grants
  remain the execution authority.
- Enabling a rollout affects **new** top-level dispatches. Runs already in
  flight keep their admitted snapshot by design.
