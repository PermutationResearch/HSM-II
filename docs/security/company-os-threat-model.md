# Company OS system threat and abuse model

**Version:** 1.0  
**Date:** 2026-09-15  
**Status:** adopted design artifact; security gate remains open  
**Applies to:** Company OS API, Console, native workers, MCP services,
connectors, document ingestion, desktop control, PostgreSQL, artifact storage,
and release supply chain

The cross-discipline verdict and phase gates are tracked in the
[2026-09-15 platform-grade review](../company-os/PLATFORM_GRADE_REVIEW_2026-09-15.md).

This document is the system-level threat model for Company OS. It connects the
existing boundary-specific contracts without treating their existence as
deployment proof. The currently earned posture is a constrained local or
dedicated Alpha. Shared hosted multi-tenancy, production data lifecycle,
break-glass operations, and exact-candidate adversarial evidence remain
unproven.

RFC 2119 terms are requirements. `Implemented` means a source or schema control
exists, `tested` means a focused repository test exists, and `demonstrated`
requires dated evidence from the exact release candidate and deployment shape.

## Scope and security objective

Company OS accepts human and machine requests, gives models access to governed
tools, executes work, and records durable task, spend, approval, and outcome
evidence. The security objective is to prevent an unauthenticated, unauthorized,
cross-tenant, untrusted-content, or compromised-component input from gaining
authority over another company, secret, machine, external effect, or release.

The model covers these supported and preview profiles separately:

| Profile | Intended trust posture | Current security claim |
|---|---|---|
| Local companion | One operator; UI may be host-managed | No model execution unless a verified host/provider lane exists |
| Secured local | One operator; loopback API; isolated provider gateway | Source and focused-test controls exist; exact-image operational proof remains required |
| Hosted / Remote MCP | Internet-facing clients and multiple companies | Design target only; shared multi-tenant release MUST remain closed |
| Desktop control | Explicit local operator, allowed apps, macOS permissions | Preview capability; no ambient or inherited authority |

Out of scope are provider-internal security, operating-system compromise by a
machine administrator, and physical attacks. These are dependencies, not
assurances: compromise of an administrator, provider, signing identity, or
master key remains in the residual-risk register.

## Assets and impact

| Asset | Harm if disclosed, modified, or unavailable |
|---|---|
| Company data, memory, prompts, documents, embeddings | Confidentiality breach, incorrect decisions, regulatory harm |
| API bearers, principals, delegations, OAuth tokens, provider keys | Impersonation, cross-system access, unbounded spend |
| Approvals, policies, grants, receipts, ledgers | Unauthorized effects or false evidence of authorization/completion |
| Tasks, run state, idempotency keys, recovery checkpoints | Duplicate effects, lost work, irreconcilable outcomes |
| Spend and billing evidence | Cost abuse, bad admission decisions, billing disputes |
| Source, worktrees, patches, build inputs, images | Supply-chain compromise or malicious release |
| Local desktop and allowed application contents | Destructive input, privacy breach, operator impersonation |
| Logs, traces, eval fixtures, artifacts, backups | Secondary secret/PII disclosure and undeletable data |

The highest-impact credentials are the PostgreSQL administrative role, release
signing identity, and the credential-vault master key. The most privileged
customer-visible effects are credential/permission changes, production data
writes or deletes, external communications/payments, VCS publication, and
desktop input. Company OS MUST define a named break-glass owner and a separately
reviewed procedure before Beta; no repository artifact currently proves that
operating path.

## Topology and trust boundaries

```text
human / SDK / remote model
        |
        v
Console / CLI / Remote MCP ---- OAuth and connector providers
        |             |
        | TB-1        | TB-2
        v             v
Company OS HTTP API and admission / approval control plane
        |                 |                    |
        | TB-3            | TB-4               | TB-5
        v                 v                    v
PostgreSQL roles     model/provider lane   executor / governed tools
and tenant data      + credential gateway  + VCS / network / documents
        |                                      |
        | TB-6                                 | TB-7
        v                                      v
artifact/log stores                    desktop MCP + macOS helper

CI dependencies -> build -> image/desktop signing -> deployment (TB-8)
```

- **TB-1 client boundary:** all `/api/company/*` traffic MUST authenticate at
  transport; mutation authority MUST come from a verified principal and scoped
  delegation, never from request-body identity.
- **TB-2 external connector boundary:** callback destinations, state, PKCE,
  scopes, tokens, refresh, revocation, and webhook authenticity MUST be
  provider-pinned and company-bound.
- **TB-3 database boundary:** application, executor, reconciler, read-only, and
  migration roles MUST remain distinct. Tenant identity MUST fail closed in the
  database and MUST NOT rely only on handler `WHERE` clauses.
- **TB-4 model/provider boundary:** a model is an untrusted planner, not a policy
  engine. Provider responses and model output MUST NOT grant authority, approve
  work, select arbitrary credentials, or rewrite the effective policy.
- **TB-5 effect boundary:** tools MUST be allowlisted and bounded. Irreversible
  effects MUST have explicit admission, required approval, idempotency or
  reconciliation semantics, and a terminal receipt.
- **TB-6 evidence boundary:** logs, traces, artifacts, eval fixtures, and backups
  MUST be treated as sensitive derived stores with redaction, access, retention,
  export, and deletion rules.
- **TB-7 local-machine boundary:** desktop control MUST bind company, principal,
  run, allowed app, fresh frame, and explicit native capability. Child runs MUST
  NOT inherit it.
- **TB-8 release boundary:** source identity, dependencies, generated assets,
  migrations, images, and deployment configuration MUST bind to one immutable
  candidate.

## Attacker classes

1. An unauthenticated remote caller probing HTTP, Remote MCP, OAuth, or preview
   deployments.
2. A malicious or compromised authenticated tenant attempting horizontal or
   vertical privilege escalation, existence inference, denial of service, or
   cost amplification.
3. A stolen bearer, principal token, OAuth refresh token, daemon credential, or
   desktop grant.
4. Prompt injection embedded in a task, memory entry, webpage, email, document,
   tool result, patch, trace, or retrieved corpus item.
5. A malicious or compromised model provider, connector, MCP server, parser,
   extension, tool, worker, browser page, or dependency.
6. A careless or malicious operator, reviewer, database administrator, or
   release maintainer.
7. An opportunistic resource attacker exploiting retries, large payloads, long
   contexts, expensive models, approvals, queues, storage, or telemetry.

## Non-negotiable invariants

1. Company identity MUST be derived from authenticated server-side context and
   MUST match every nested resource and database operation.
2. Missing, expired, revoked, foreign, ambiguous, or mismatched authority MUST
   fail closed.
3. Untrusted text and binary content MUST remain data. It MUST NOT become a
   system instruction, permission, executable command, SQL, destination URL, or
   approval merely because a model emitted or repeated it.
4. The model and external tools MUST receive the least capability and least
   credential necessary for the admitted run. Ambient Company OS credentials
   MUST NOT cross into worker or provider environments.
5. A mutating or externally visible effect MUST bind actor, company, scope,
   policy/approval, input digest, idempotency or recovery identity, and outcome.
6. An unknown external outcome MUST NOT be retried automatically unless the
   provider supports authoritative lookup by the same idempotency key.
7. Every cost-bearing path MUST have finite request, concurrency, token, tool,
   retry, wall-time, artifact, retention, and spend ceilings. Missing price or
   spend identity MUST fail closed before further paid work.
8. Secrets and raw credentials MUST NOT appear in URLs, browser responses,
   prompts, receipts, logs, traces, screenshots, or eval fixtures.
9. Cross-tenant caches, prompts, logs, queues, object keys, and analytical
   projections MUST be isolated as rigorously as primary database rows.
10. A source-level control or historical test MUST NOT be described as release
    proof. Beta/GA claims require exact-candidate, deployment-shaped evidence.

## Threat and abuse register

| ID | Threat and production impact | Current control and evidence | Status | Required closure |
|---|---|---|---|---|
| TM-01 | Transport-auth bypass permits unauthenticated reads or mutations | Central bearer handling and mutation classification in `src/company_os/http_ops.rs`; inventory at `scripts/company-os-mutation-auth-inventory.mjs` | Implemented/tested; exact candidate unproven | The release lane MUST report zero unexplained mutation routes and adversarially test missing/malformed/revoked credentials. |
| TM-02 | Principal, delegation, daemon, or approval confusion grants another actor's authority | Principal/delegation defaults and governance receipts are described in [key management](key-management.md); daemon and approval paths bind actor and company | Implemented/tested in focused suites | Beta MUST exercise stolen, expired, revoked, replayed, wrong-company, and wrong-actor credentials across every credential class. |
| TM-03 | A missing tenant predicate exposes or mutates another company's data | RLS scaffolding and newer tenant-bound migrations/tests exist. [The RLS document](multi-tenancy-rls.md) now carries a generated 2026-10-03 inventory: 206 of 473 scoped tables enforce RLS, 264 are `structural_only` (214 of them writable from a runtime lane), and 3 are scoped through a parent join; the 2026-09-24 database-layer probe found no leaks on enforced tables using synthetic data only | **Critical open risk for shared hosting** | Security MUST close or justify the `structural_only` tables, inventory every tenant read/write path beyond the database catalog, and run exact-candidate forged-company, absent/wrong-GUC, owner/runtime/executor/reconciler/read-only tests. |
| TM-04 | Logs, prompts, retrieval, caches, or objects leak cross-tenant data even when SQL rows are isolated | Redaction and company binding exist in several lanes; the RLS document explicitly excludes logs and LLM context from its guarantee | Partial | Beta MUST test tenant crossing through logs, traces, prompt assembly, memory/vector search, object keys, caches, exports, and error messages. |
| TM-05 | SSRF, redirect, DNS rebinding, or user-selected origins exfiltrate credentials or reach internal services | Secured-local gateway pins paths/destinations and refuses redirects; OAuth pins callback/provider endpoints; Remote MCP supports Host/Origin allowlists | Partial by adapter | Every outbound-capable adapter MUST use one shared deny-private/loopback/link-local policy, revalidate redirects and resolved addresses, and have DNS-rebinding tests. |
| TM-06 | Prompt injection from stored or external content changes policy or triggers tools | Governed tool discovery, dry-run, approval, typed queries, and selected untrusted-content delimiters exist | Partial | Every ingestion and tool-return path MUST label provenance, keep content outside instructions, prevent content-derived authority, and include indirect-injection tests that attempt secret access and mutation. |
| TM-07 | A model or remote MCP caller performs a privileged mutation without independent intent | Remote MCP defaults read-only, strict confirmation is required, and sensitive operations use Company OS approval/receipt surfaces | Implemented/tested for listed tools; coverage incomplete | `confirm=true` MUST NOT count as human approval. Each newly exposed mutation MUST have an explicit scope, bound approval policy, idempotency key, verification readback, and receipt test. |
| TM-08 | Double submit, timeout, crash, or retry duplicates an irreversible effect or loses its outcome | Retry/reconciliation contracts and durable receipts exist; the canonical execution-contract artifact remains incomplete | **Critical open correctness risk** | Before Beta, kill/restart tests MUST cover every effect boundary and prove duplicate-free settlement or explicit unknown/reconciliation state. |
| TM-09 | Credential-vault or provider-key compromise exposes every tenant or funds abuse | AES-GCM vaulting and the secured-local gateway reduce exposure; [key management](key-management.md) records one master key, no native KMS/Vault adapter, no per-tenant data keys, and optional Postgres TLS | Open for hosted GA | Hosted production MUST enforce TLS, managed key custody, scoped/envelope keys or approved equivalent, rotation/revocation evidence, and exact-image credential-boundary proof. |
| TM-10 | OAuth callback manipulation, token theft, over-broad scope, or failed revocation retains connector access | PKCE/state/provider pinning and encrypted server-side token handling exist in `src/company_os/connector_oauth.rs`; [production policy](../company-os/PRODUCTION_READINESS_POLICIES.md) defines required lifecycle evidence | Partial | Each provider MUST prove scope review, refresh, disconnect, revocation, stolen-token response, and browser non-disclosure. Webhook signatures and replay windows MUST be tested where webhooks exist. |
| TM-11 | Malicious uploads cause path traversal, parser RCE, decompression bombs, oversized work, or persistent prompt injection | Workspace file APIs bound paths and payload sizes; [document parsing](../company-os/document-parsing.md) invokes external parsers | Partial; parser isolation unproven | Parsers MUST run without ambient credentials/network/write authority, with MIME/signature validation, page/time/memory/output limits, archive-bomb/path tests, patched-version admission, and untrusted-output labeling. |
| TM-12 | Remote MCP session theft, cross-company arguments, oversized bodies, or request floods expose data or exhaust service | [MCP contract](../company-os/COMPANY_OS_MCP_SERVER.md) requires bearer auth, exact tenant binding, bounded bodies, rate/session limits, read-only default, and strict mutation opt-in | Implemented/tested at source level | Internet deployment MUST terminate TLS, rotate/revoke connector tokens, bind trusted Host/Origin, and preserve exact-candidate rate-limit and cross-tenant evidence. |
| TM-13 | Expensive models, retries, long runs, review backlog, storage, or telemetry create unbounded spend/DoS | Admission and configured budget/concurrency controls exist; several finite defaults and global/per-tenant queue/provider/memory ceilings remain absent | Open Beta risk | Product and engineering MUST set finite worst-user defaults and prove noisy-neighbor shedding under mixed 1×/10×/20× load and degraded providers. |
| TM-14 | A compromised worker or tool alters source, production data, or receipts outside its grant | Typed tool registry, scoped grants, executor sandbox, VCS broker, dry-run, and receipt contracts reduce authority | Partial | All worker backends MUST prove cleared credential environments, filesystem/network/syscall bounds, grant expiry/non-inheritance, protected receipt writes, and malicious-tool refusal. |
| TM-15 | Desktop control observes or changes the wrong app/window, replays a stale frame, or survives revocation | [desktop control](../company-os/DESKTOP_COMPUTER_CONTROL.md) binds company/principal/run/app/frame, restricts children, and checks a local stop file | Tested source/local; governed effect proof pending | Release evidence MUST cover permission revocation, stale/mismatched frames, wrong principal/company/app, stop-before-effect, unknown postcondition, and no automatic retry. |
| TM-16 | Logs/receipts omit or misattribute privileged activity, or an alternate store becomes authority | Append-only governance/run receipts and actor-bound events exist, but exact-candidate completeness is not established | Partial | Security MUST enumerate every privileged action and prove actor/company/deploy IDs, immutable receipt coverage, readback, retention, and tamper detection. |
| TM-17 | Vulnerable dependencies, mutable CI actions, generated-file drift, or compromised signing publish malicious artifacts | Release workflow produces SBOM/provenance and digest-pinned promotion; other workflows and vulnerability/secret admission are incomplete | Open Beta risk | All third-party actions MUST be SHA-pinned; Cargo/npm/image/secret scans with expiring exceptions MUST gate the immutable candidate. |
| TM-18 | Customer data persists in traces, embeddings, backups, external anchors, or fixtures after deletion | Some company deletion receipts and cascades exist; corpus/data-lifecycle documents record incomplete rights and retention work | Open GA risk | Security/product MUST publish data classes, purpose, residency, retention, legal hold, export, deletion propagation, and tested erasure for every primary and derived store. |
| TM-19 | Admin/break-glass or partial fleet configuration bypasses ordinary policy without detection | Separate database roles and attributable policy sources exist; no named, exercised break-glass path or fleet propagation proof exists | Open Beta risk | A two-person, time-bounded, audited break-glass procedure and bad-config/partial-rollout drill MUST be demonstrated. |
| TM-20 | A deploy is attested but does not match tested source, schema, policy, or runtime configuration | Release digests and evidence contracts exist; latest canonical readiness/execution evidence is incomplete | **Critical release risk** | One clean immutable candidate MUST bind source, images, migrations, policies, provider identity, tests, rollback, and signed producer/verifier evidence. |

## Untrusted-input handling matrix

| Edge | Treat as untrusted | Required handling |
|---|---|---|
| HTTP / SDK / CLI | headers, path IDs, JSON, pagination, idempotency keys | Authenticate first; schema and size bound; server-derived company/actor; reject duplicate or mismatched identities |
| OAuth / webhooks | redirect parameters, state, code, scopes, provider payloads, signatures | Provider-pinned endpoints; PKCE/state; no client secrets in browser; signature/timestamp/replay checks; bounded parsing |
| Remote and local MCP | tool name, nested arguments, confirmation, session IDs, content blocks | Allowlist; exact company binding at every nesting level; bounded sessions/body; mutation opt-in; confirmation is not approval |
| Documents and uploads | filename, path, MIME, archive structure, parser output, extracted text | Canonical workspace path; size/page/time/output caps; sandboxed parser; no ambient network/secrets; mark extracted text untrusted |
| Browser/web research | URLs, redirects, DNS, page text, downloads, forms | Destination policy before and after redirect/resolve; no private targets; page content cannot authorize tools or reveal secrets |
| Model/provider | completions, tool calls, claimed model identity, usage and error text | Pin provider/model/version where required; validate tool schema; policy external to model; redact; verify usage and outcome independently |
| Tool / extension / worker | stdout/stderr, structured result, files, patches, callbacks | Typed bounded result; provenance; sandbox; least credentials; receipts; patch bytes remain untrusted until review |
| Desktop | accessibility tree, screenshots, node IDs, coordinates, keystrokes | Allowed app + fresh frame + exact principal/run; semantic targeting; explicit postcondition; stop and reconcile unknown effects |
| Database / object store | row IDs, GUCs, object keys, imported data, restored backups | Role separation; tenant-bound transactions; RLS/constraints; namespaced object keys; restore-time integrity and isolation proof |

## Data, privacy, and deletion contract still required

Before GA, the owner MUST publish and test a matrix for tasks, memory, prompts,
documents, credentials, OAuth tokens, tool results, traces, eval fixtures,
embeddings, caches, object storage, logs, exports, external anchors, and backups.
For each store the matrix MUST state classification, purpose, legal basis,
region, encryption, readers/writers, retention, deletion SLA, legal hold,
tenant-export behavior, and how derived copies are found and erased. Database
cascade deletion alone MUST NOT be represented as full erasure.

## Incident containment requirements

| Event | First harm-stopping action | Evidence still required |
|---|---|---|
| Stolen API/principal/MCP/OAuth token | Revoke the exact credential and disable its delegated scopes without disabling audit | Revocation SLA and live exercise per credential class |
| Suspected tenant crossing | Disable shared serving or affected route, preserve logs/receipts, rotate exposed credentials | Tenant canary alert, forensics query, notification owner |
| Provider or cost anomaly | Stop new paid admissions for the provider/company while preserving reconciliation | Global and tenant kill switch plus bounded provider-degraded load proof |
| Unknown external effect | Stop retries and enter reconciliation-only state | Provider lookup or human reconciliation runbook and terminal receipt |
| Malicious document/tool content | Quarantine the artifact/tool and revoke the run grant | Provenance search, affected-run inventory, reprocessing plan |
| Desktop misuse | Create the configured stop condition and revoke the run/principal grant | Demonstrated stop-before-effect and permission-revocation drill |
| Bad release or migration | Halt rollout; choose roll-forward or restore based on schema compatibility | Exact-candidate rollback/restore drill with measured RPO/RTO |
| Signing/dependency compromise | Stop promotion, revoke signing material, identify all derived artifacts | SBOM/provenance query and rebuild/revocation exercise |

## Verification map

These commands identify the existing focused seams; they are not all claimed as
passing in this document or this session.

| Boundary | Focused verification seam |
|---|---|
| HTTP and mutation authority | `node scripts/company-os-mutation-auth-inventory.test.mjs`; `node scripts/company-os-local-auth.test.mjs` |
| Console security regressions | `node --test web/company-console/scripts/security-regressions.test.mjs` |
| Remote MCP auth, scope, rate, and tenant refusal | `npm --prefix services/company-os-mcp-server test` |
| Credential gateway | `node --test services/company-os-credential-gateway/*.test.mjs`; `bash scripts/company-os-credential-boundary-proof.sh` |
| OAuth contracts | `python3 scripts/company-os-oauth-contract-tests.py` plus focused Rust connector tests |
| Document ingestion | `bash scripts/document-parse-smoke.sh` plus malicious-format sandbox fixtures still to be added |
| Executor sandbox and MCP result handling | `npm --prefix services/executor test` |
| Desktop MCP/native helper | `npm --prefix services/company-os-desktop-mcp-server test`; `bash services/company-os-desktop-control/test.sh` |
| Tenant isolation and recovery | `bash scripts/company-os-sacred-loops.sh` against a disposable five-role database |
| Release identity | `node scripts/company-os-release-digest.mjs`; `bash scripts/company-os-market-readiness.sh` |

The exact release candidate MUST additionally run an adversarial pack covering
TM-01 through TM-20. A test that cannot bind the source revision, image digest,
migration head, deployment profile, provider/model identity, and policy digest
MUST NOT promote a Beta or GA claim.

## Ownership and review cadence

- The **security owner** MUST own this model, tenant/isolation review, key
  lifecycle, supply-chain admission, adversarial pack, and residual-risk signoff.
- The **engineering owner** MUST own auth, database roles/RLS, executor/tool
  boundaries, idempotency/reconciliation, rate limits, and fixes.
- The **SRE owner** MUST own alerts, kill switches, incident drills, evidence
  retention, restore, and candidate identity.
- The **product/privacy owner** MUST own supported profiles, high-risk action
  policy, data purpose/retention/deletion, and abuse economics.
- Named primary and backup humans are absent from this repository. Beta MUST NOT
  launch until each role has both and the incident path is exercised.

Review this model for every new public endpoint, credential class, external
provider, mutating tool, parser, desktop capability, tenant store, release
profile, or material topology change, and at least quarterly. Every accepted
residual risk MUST name an owner, expiry date, affected phase, compensating
control, and evidence needed to close it.

## Current verdict

The threat-model artifact now exists, but the security review is **not
complete**. Company OS MAY continue as constrained local/dedicated Alpha. It
MUST NOT claim shared-hosted Beta or GA until TM-03, TM-08, and TM-20 are closed
and the other phase-blocking risks have dated owners, evidence, or explicit
time-bounded waivers permitted by the release policy.
