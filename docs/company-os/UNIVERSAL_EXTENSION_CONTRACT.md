# Universal extension contract

Status: P0 foundation and durable external-effect settlement implemented on
2026-08-11; transport and ecosystem layers remain in progress.

This is the shared wire contract for future Company OS extensions. It does not
replace the existing adapter manifest, MCP protocol, or extension trust
lifecycle. Those are transport- and runtime-specific projections over this
contract.

## Boundary

For prompt-defined application behavior and the inspect/change/execute/recover
loop, apply [Embedded application kernel](./EMBEDDED_APPLICATION_KERNEL.md).
Application-specific behavior belongs behind this contract; the kernel supplies
the shared machinery and authority boundaries.

An extension can provide capabilities, context, events, artifacts, or
proposals. It cannot receive direct Postgres access or bypass Company OS
identity, tenant policy, admission, receipts, or primary-ledger settlement.

Extension-owned state and artifacts are host-mediated namespaces. State is
bounded JSON addressed by `(company, extension, namespace, key)` and every
write/delete uses a compare-and-swap version plus a digest-only governance
receipt. Artifact registration points only at a blob already indexed for the
same tenant; the host verifies size/media type, stores a canonical SHA-256
digest, and soft-deletes the extension pointer with a receipt. The underlying
object remains available to retention/garbage-collection policy, so an
extension cannot erase shared evidence by deleting its pointer.

The intended boundary is:

    extension
      -> capability-scoped invocation
      -> Company OS extension host
      -> identity + policy + schema + quota checks
      -> governed Company OS command
      -> Postgres transaction
      -> event + receipt + verification

The shared Rust types live in
crates/hsm-api-contract/src/extension.rs; the machine-readable contracts are:

- schemas/hsm_extension_manifest.v1.json
- schemas/hsm_extension_resource_scope.v1.json
- schemas/hsm_extension_capability_token.v1.json
- schemas/hsm_extension_invocation.v1.json
- schemas/hsm_extension_event.v1.json
- schemas/hsm_extension_error.v1.json
- schemas/hsm_extension_effect.v1.json
- schemas/hsm_extension_negotiation.v1.json
- schemas/hsm_extension_lifecycle.v1.json
- schemas/hsm_extension_provider_resolution.v1.json
- schemas/hsm_extension_telemetry.v1.json

## What is unified

Every extension kind uses the same top-level shape:

- identity: extension ID, version, publisher, and digest. The trust signature
  covers the canonical manifest, not the package bytes, so signed package
  admission (`POST .../extensions/admissions`) requires `metadata.digest` and
  refuses a package whose `artifactDigest` differs from it;
- capabilities: stable semantic names and effect classes;
- permissions: network, secrets, company scopes, filesystem, and processes;
- schemas: input, output, events, and errors;
- lifecycle: health, timeout, streaming, cancellation, and resumability;
- governance: dry-run, human approval, idempotency, verification, and receipts.

The type field remains open-ended so a new kind can be staged and inspected
before a host knows its specialized behavior. The protocol field is also
open-ended; the current intended transports are in-process, WASI, stdio, HTTP,
WebSocket, and MCP.

## Effect taxonomy

Capabilities declare one effect class:

| Effect | Host expectation |
| --- | --- |
| pure | No external or durable effect; no receipt required by this contract |
| read_only | Bounded read with audit evidence |
| local_artifact | Artifact receipt and workspace scope |
| database_mutation | Primary transaction and mutation receipt |
| workspace_mutation | Lease, digest, and artifact evidence |
| external_mutation | Idempotency, prepare/commit/verify, and settlement receipt |
| financial_effect | Budget, policy, human approval, and verification |
| communication_effect | Identity, audience policy, idempotency, and delivery proof |
| identity_or_permission_change | Strong approval and independent verification |
| destructive_effect | Explicit confirmation, recovery plan, and verification |

Token authority is a set of explicit capability/effect/resource grants, not a
numeric blast-radius ceiling. Each grant names exactly one capability and one
effect domain, so financial, communication, identity, destructive, and other
incomparable risks never imply one another. An invocation that needs more than
one effect domain carries a separate grant for each capability/domain pair.

The type-level validator rejects mutation capabilities that disable required
receipts or declare verification as unsupported.

The canonical tenant registry is the existing `company_extensions` table. Its
versioned read projection is exposed at:

- `GET /api/company/companies/{companyId}/extensions`
- `GET /api/company/companies/{companyId}/extensions/{extensionId}?version=...`
- `POST /api/company/companies/{companyId}/extensions/{extensionId}/negotiate?version=...`

The negotiation route is an authenticated, read-only projection over the
stored manifest. It returns the selected manifest hash alongside the response;
it never activates an extension or mints a capability token.

Installation remains `staged`; the registry does not treat presence as
activation. The stored universal manifest and requested capability set are
immutable after staging, while grants and trust status remain separate
projections.

## Invocation and event envelopes

Every invocation carries a server-minted capability token. The token binds the
extension to:

- company;
- principal;
- task and run when available;
- extension ID and version;
- explicit capability/effect/resource grants;
- audience;
- generation epoch;
- issuance and expiry time.

The invocation's `inputDigest` is checked against canonical JSON bytes with
recursively sorted object keys. A valid-looking SHA-256 string for a different
payload is rejected, so idempotency and replay evidence cannot be detached from
the request that was actually admitted.

The token is not a replacement for the existing database-backed trust and kill
switch checks. It is the portable wire representation of the server's
per-invocation grant. Server-minted tokens are database-bound by a random
`tokenId` in `company_extension_capability_tokens`; verification compares the
wire token to that row, then re-checks trust, generation, grants, tenant/task/run
scope, expiry, and kill switches. This prevents a caller from manufacturing a
plausible JSON token and treating it as authority.

Every capability grant contains one declared effect and one or more explicit
resource scopes:

```json
{
  "capability": "crm.customer.read",
  "effect": "read_only",
  "resources": [
    {
      "scope": "exact",
      "resourceType": "crm.customer",
      "resourceId": "customer-1"
    }
  ]
}
```

The v1 scopes are deliberately small and transport-neutral:

- `invocation` authorizes only the invocation payload itself;
- `tenant` authorizes resources of one semantic type in the authenticated
  company;
- `exact` authorizes one resource type and ID.

Tenant grants can cover exact resources of the same type. Exact grants match
only identical type/ID pairs. Resource IDs cannot contain wildcard, glob, or
prefix syntax, are bounded to 1,024 Unicode scalar values, and cannot carry an
edge U+0020 space. No scope crosses the token's company boundary. State,
artifact, effect, tool, exec, session, event/UI, and HTTP-origin host boundaries
all resolve a resource scope and require an authorizing grant before dispatch.
The database validates the same canonical grant shape when token rows and
effect-operation resource scopes are stored.

## Semantic provider resolution

Workflows depend on semantic capabilities such as `crm.customer.read`, not a
provider ID. `hsm.extension.provider_resolution.v1` is the host-owned request
and decision contract that maps one capability/effect/resource request to one
eligible extension version. An extension never supplies its own trust,
enablement, quarantine, tenant-policy, health, residency, cost, or quality
admission facts; Company OS must project those from its current ledgers and
observations.

Resolution has two phases. The first phase is fail-closed eligibility. It
rejects candidates that are not trusted and tenant-enabled, have policy
denials, mismatch the capability/effect/resource, have future or stale health,
are outside accepted health/residency policy, lack required negotiated
features, exceed the cost ceiling, or miss the quality floor. A superior price
or quality value can never override one of those gates.

The second phase ranks only eligible candidates with one replay-stable,
lexicographic order:

1. tenant preference rank, lower first;
2. fixed-point quality in thousandths, higher first;
3. estimated cost in microunits, lower first;
4. extension ID and version as stable tie-breakers.

Cost values are capped at JavaScript's exact JSON integer ceiling and quality
uses `0..=1000`, avoiding cross-language float or integer replay drift. The
decision includes the policy digest, selected identity/rank, and every
considered candidate with ordered rejection evidence. Rust and JavaScript
validators reject duplicate identities, unsorted consideration sets,
eligibility/rejection disagreement, multiple selections, a selected provider
that is not the deterministic best eligible rank, and selected/considered rank
drift.

The pure resolver remains inert, but the Company OS integration now projects
tenant-enabled candidates by joining the rollout ledger to the current
registry authority. It admits only active versions and cohort-selected
canaries with matching manifest hash/trust generation, non-expired conformance
evidence, and a live canary window. Resolution callers now submit only company,
capability, effect, resource, and cohort intent. The host derives the policy
digest and constraints from `company_extension_provider_policies`, and derives
health, observation time, residency, negotiated features, denials, tenant
preference, fixed-point quality, and cost from
`company_extension_provider_authority`. Both projections are receipt-bound,
CAS-versioned, tenant-RLS protected, and paired with immutable events. Missing,
stale, or inconsistent authority fails closed; caller-provided candidate facts
are no longer an input to the integrated resolver.

Each integrated resolution writes a complete governance receipt before token
mint. Tenant-routed tokens persist that receipt ID, rollout ID, and rollout CAS
version. Minting requires the receipt to select the exact provider version and
the exact single capability/effect/resource tuple being granted. Every later
token verification re-locks the registry and rollout authority, so promotion,
quarantine, disablement, conformance expiry, manifest/generation drift, or a
different resolved resource invalidates authority immediately rather than
waiting for the short token TTL. A historical receipt remains explanatory
evidence; it cannot silently trigger failover or authorize a different grant.

## Signed package binding

The detached Ed25519 signature covers the canonical manifest, including
`metadata.digest`. Package admission
(`POST /api/company/companies/:company_id/extensions/admissions`) binds that
signed claim to the bytes being admitted:

- the manifest must declare `metadata.digest`; otherwise admission is refused
  with `extension_package_digest_missing`;
- `metadata.digest` must equal the request's `artifactDigest` (SHA-256 hex,
  compared case-insensitively); otherwise admission is refused with
  `extension_package_digest_mismatch`;
- the blob-index check then ties `artifactDigest` to a tenant-owned blob, so the
  signature transitively identifies the package that will run.

Both refusals return HTTP 422 with a `reason_code` field and run before any
database work. The codes are catalogued in `REASON_CODE_CATALOG.v1.json`.

Exemptions, decided 2026-10-07:

- **Unsigned registration** is not exempt from anything at this endpoint,
  because the endpoint admits only signed manifests. The internal
  `register_extension(..., require_signature = false, ...)` path takes no
  package artifact, so there is no package digest to bind. A manifest staged
  that way carries no signature-backed package claim.
- **Dev links** are exempt. A dev link points an already-registered version at
  a mutable local source path with its own `sourceDigest`, and hot reload
  changes those bytes by design. Dev links therefore make no signed-package
  claim. They require `HSM_COMPANY_EXTENSION_DEV_MODE=1`, reject disabled,
  quarantined, and revoked extensions, and appear in the extension doctor's
  `devLinks` count. Production deployments must leave dev mode off.

## Tenant admission and rollout

Global registry trust and tenant rollout are separate authorities. A globally
trusted extension version receives no tenant traffic until it has a current
tenant conformance admission. `company_extension_tenant_rollouts` stores the
CAS-fenced current projection for each admitted version, while
`company_extension_tenant_rollout_events` preserves every transition and its
matching governance receipt.

Version states are `admitted`, `canary`, `active`, `superseded`, `quarantined`,
and `disabled`. Database guards bind each rollout to the exact immutable
registry row, manifest hash, and trust generation. Entering admitted, canary,
or active state rechecks current global `trusted` status and non-expired
conformance evidence. Global revocation or generation drift therefore makes a
stale rollout ineligible even before a later tenant transition records its
quarantine/disablement.

Only one version of an extension can be active and only one canary can exist in
a company. Canary traffic is explicitly `1..=9999` basis points with a cohort
policy digest and future-bounded observation window; 100% traffic requires an
explicit promotion to active. Promotion supersedes the previous exact version,
and rollback is a new transition that reactivates that recorded predecessor
only after current trust/conformance checks. Events are append-only, state
versions advance exactly once, receipt IDs cannot be reused, and a deferred
constraint refuses a projection change without the matching event snapshot.

Host APIs implement admission, fresh-evidence re-admission, canary,
quarantine, disablement, atomic promotion, and exact-predecessor rollback.
Promotion locks all rows for one tenant/extension in deterministic order and
CAS-checks both target and current active projections; rollback restores only
the predecessor recorded by the current active row after fresh trust and
conformance checks. Each two-row change, both governance receipts, and both
append-only event snapshots commit in one transaction.

The authoritative provider projection, decision receipt, and rollout-bound
token mint/verify path are implemented. This establishes a live internal
routing authority but does not add a transport or execution mode: HTTP,
WebSocket, stdio, WASI, and additional provider protocols remain behind the
runtime-consolidation authorization boundary.

Every event carries extension/version identity, tenant identity, invocation
identity, a nonzero sequence, a typed event name, a payload schema, and the
payload. Unknown payload fields remain available for forward-compatible
consumers; unsupported major schemas must fail closed.

Reconciliation-required errors are explicitly non-blind-retryable. An unknown
external outcome is a state requiring lookup or operator reconciliation, not an
automatic second side effect.

Extension outcome telemetry uses `hsm.extension.telemetry.v1`. It is a closed,
host-recorded envelope rather than an arbitrary extension payload. Every event
binds company, task/run, invocation, extension version, capability, effect,
routing mode, attempt and sequence. It records latency, cost, retries, human
interventions, terminal status, optional fixed-point quality, and verifier
status. Proprietary context, trajectories, corrections, and verifier evidence
are stored only as SHA-256 digests; the contract has no raw payload, header,
credential, prompt, or secret field. The append-only tenant-RLS ledger is
`company_extension_telemetry`. Appends are transaction-bound to the durable
run token, exact extension row, trust generation, kill switches, and any
rollout/provider-resolution receipt. A concurrency-serialized attempt head
enforces contiguous sequences, legal suspend/resume transitions, one terminal
outcome, and retry lineage. Direct table inserts are unavailable to runtime and
admin roles. Until automatic host instrumentation binds cost, quality, and
verifier values to settlement/verifier receipts, rows are explicitly
`observed`, have no source receipt, and are ineligible for promotion or Pareto
evaluation. No guest or transport operation can record telemetry.

Governed external effects use `hsm.extension.effect.v1` and move through an
explicit settlement state: `prepared`, `committed`, `verified`,
`reconciliation_required`, or `failed`. A committed or verified state must
carry the provider's external reference; a verified state must carry read-back
evidence, while a failed state must carry structured failure evidence.
`preparedEffect`, `verification`, and `failure` are JSON objects so the wire,
Rust, and database shapes cannot disagree. Only the five externally settled
effect domains use this protocol; local artifacts, database mutations, and
workspace mutations retain their own transactional receipt paths.

`company_extension_effect_operations` is the current-state projection and
`company_extension_effect_events` is its append-only history. Every prepared
intent and transition is one transaction containing:

1. a digest-only `governance_events_stored` receipt;
2. a CAS-fenced operation state/version;
3. the complete versioned effect envelope as an append-only event.

Database triggers enforce the same transition graph as the contract, refuse
terminal rewrites and deletion, require a new matching receipt, and defer a
matching-event check until commit. The host rechecks the database-bound token,
tenant/task/run scope, trust generation, capability/effect/resource grant,
expiry, and kill switches inside the settlement transaction. Exact replay of
the original prepared envelope is idempotent; reuse of the key with different
identity or prepared data is a conflict. `reconciliation_required` can resolve
only through new evidence to `committed`, `verified`, or `failed`; it never
creates a prepared/retry transition.

The envelope is evidence, not authority: transport adapters call the canonical
effect wrappers in `extension_host_dispatch.rs`; they do not write either
ledger table or invent a transport-specific settlement state.

External-effect preparation is a four-step host-owned authorization protocol:

1. the executor issues a short-lived challenge containing the exact effect and
   authoritative core, tenant, manifest, and task policy input;
2. constrained advice is canonicalized and bound to that challenge before any
   human ceremony begins;
3. when approval is required, WebAuthn signs the exact challenge, operation,
   effect principal, policy-input digest, advice digest, and approve/deny
   decision; the verified assertion and approval row commit atomically;
4. the executor composes a database-owned final `allow` authorization, and the
   runtime consumes that immutable row once while revalidating token, task,
   trust, rollout, kill-switch, policy, and signing-key authority.

Runtime never supplies final policy digests to the protected write function.
The operation and receipt copy those digests from the consumed authorization.
Restrictive advice therefore cannot be dropped after approval, and a stale,
replayed, wrong-operation, revoked-key, or compromised-key approval cannot
authorize an effect. An exact idempotent host replay may return the already
prepared projection; it cannot re-consume authorization or duplicate the
external effect.

Transports begin with `hsm.extension.negotiation.v1`, then map their native
messages to `hsm.extension.lifecycle.v1`. The lifecycle verbs are
`initialize`, `negotiate`, `invoke`, `event`, `cancel`, `suspend`, `resume`,
`health`, `finalize`, and `shutdown`; invocation-scoped verbs must carry an
invocation ID. The host advertises the logical contract version and requested
semantic capabilities; the extension returns the accepted subset and feature
flags for streaming, cancellation, resumability, dry-run, artifacts, and
prepare/commit/verify. A transport may degrade only when the negotiated
response says it can; it must not infer support from the URL scheme or process
type.

The dependency-free conformance entrypoint is
`node scripts/hsm-extension-conformance.mjs <manifest.json>`. It checks the
manifest's cross-field governance rules in addition to the JSON Schema shape;
`--event`, `--error`, `--effect`, and `--provider-resolution` validate the
corresponding envelopes. The JavaScript module also exports
`validateEffectTransition` for conformance suites that exercise ordered state
changes. A conforming extension must still pass host-side tenant, trust, quota,
and policy checks.

## Existing contract relationship

| Existing surface | Relationship |
| --- | --- |
| src/company_os/adapter_protocol.rs | Existing worker adapter catalog; retain as a compatibility projection |
| src/company_os/extension_trust.rs | Signed manifest identity, staged/reviewed/trusted lifecycle, epochs, kill switches |
| src/company_os/extension_host.rs | Typed host capabilities, deny-by-default grants, quotas, response caps |
| src/company_os/extension_host_dispatch.rs | Receipt-first tool/HTTP/session/UI/event dispatch |
| src/company_os/extension_state.rs | Tenant-scoped CAS state with tombstones, bounded values, and digest receipts |
| src/company_os/extension_artifacts.rs | Tenant-safe blob pointers with digest/size validation and deletion receipts |
| src/company_os/extension_effects.rs | Token-bound prepare/commit/verify ledger, idempotent prepare replay, CAS transitions, and reconciliation reads |
| src/company_os/extension_provider_authority.rs | Receipt-bound tenant policy, negotiated features, health, residency, preference, quality, and cost projections |
| crates/hsm-api-contract/src/extension_provider_resolution.rs | Host-owned hard-gate provider selector, deterministic ranking, and explainable decision validation |
| crates/hsm-agent-adapters | In-process product-neutral adapter ports and effect fencing |
| crates/hsm-api-contract/src/control_plane | Company control-plane offers, effect states, idempotency, and reconciliation |

The new P0 contract gives those surfaces one shared vocabulary. It does not
grant a third-party extension direct access to any of them.

## Compatibility policy

- Additive fields are allowed when consumers ignore unknown fields.
- Required-field removal requires a new major schema.
- Historical events retain their original schema.
- Upcasters may transform reads but must not rewrite canonical history.
- Capability names are semantic; workflows should require capability names, not
  provider or extension IDs.
- Installation is not activation; trust, tenant enablement, and operator policy
  remain separate lifecycle decisions.

## Remaining work

The P0 wire foundation, conformance runner, canonical registry projection,
database-bound resource-scoped token authority, namespaced state/artifacts,
lifecycle envelope, durable external-effect settlement, authoritative
provider-input ledgers, provider-resolution receipts, and tenant rollout APIs
are now present. Promotion and rollback serialize across the whole
tenant/extension rollout set; focused coverage includes double promotion,
double rollback, rollback racing promotion, concurrent readmission, trust
generation drift, global kill-switch filtering, conformance expiry, and exact
canary window/cohort boundaries. The remaining slices are:

1. route new transports through the token-aware wrappers in
   `src/company_os/extension_host_dispatch.rs` (legacy in-process callers are
   retained only as a compatibility projection);
2. expand adversarial rollout coverage for concurrent registry revocation and
   kill-switch activation during resolution/mint, plus full transport
   conformance races;
3. publish SDKs and the full cancellation, negotiation, resource-isolation,
   settlement, and upgrade/rollback conformance suites;
4. after runtime-consolidation authorization, add HTTP/WebSocket and stdio
   adapters over the lifecycle envelope;
5. after the same authorization, add a WASI Component execution mode and
   sandboxed package boundary;
6. execute the complete token/resource/effect/rollout/provider-authority
   migration and adversarial role
   matrix against live PostgreSQL; static checks do not substitute for this
   gate.
