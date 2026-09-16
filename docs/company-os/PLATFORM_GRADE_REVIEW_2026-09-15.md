# Company OS platform-grade review — coordinator synthesis

**Review date:** 2026-09-15  
**Review style:** Cloudflare RFC/spec review × production-readiness gates  
**Claimed stage:** release candidate / Company OS v1  
**Earned stage:** constrained local or dedicated Alpha  
**Verdict:** **NO-GO for shared-hosted Beta or GA**  
**Release authority:** none; this document records findings and closure evidence

## Executive verdict

Company OS has a real narrow product path, meaningful authority and receipt
contracts, a working Console/API shape, bounded adapters, and several strong
component tests. It does not yet have one immutable candidate that proves
tenant isolation, concurrent effect safety, crash recovery, rollback, service
objectives, representative load, operations, and independent security evidence
together.

The project MAY continue as a deliberately constrained local or dedicated
Alpha with its limitations visible. It MUST NOT use shared-hosted Beta or GA
language until the phase blockers in this review are closed by dated evidence
from the exact candidate.

## Input completeness

| Required review input | Evidence state |
|---|---|
| Problem statement with measured baseline | Partial; product claims exist, but a single numeric customer problem baseline is not authoritative |
| Proposed solution | Present across the canonical product-path and release documents |
| Target users and non-goals | Partial; local, desktop, developer, and hosted profiles exist but have conflicted in onboarding material |
| Architecture topology | Present as written topology; hosted deployment remains planned |
| Data ownership and consistency model | Present for PostgreSQL authority, events, projections, and receipts |
| API / CLI / UI surface | Present, broad, and partly quarantined by the product-spine contract |
| Security and threat model | System model added on 2026-09-15; phase-closing adversarial evidence remains absent |
| SLOs, SLIs, error budget | Missing numerical service targets and burn policy |
| Observability plan | Partial; surfaces exist, but critical-path emission, dashboards, alerts, and paging proof are incomplete |
| Failure modes and blast radius | Partial across recovery and boundary documents; exact-candidate drills absent |
| Rollout and revert plan | Planned; database rollback/restore and mixed-version behavior unproven |
| 1× / 10× / 100× cost model | Deterministic model added; inputs remain estimated and uncalibrated |
| Ownership | Owner types appear; named primary/backup release, security, SRE, docs, and support owners are absent |
| Success metrics and review date | Missing authoritative customer outcome baseline and post-launch review date |
| Alternatives considered | Present for selected architecture decisions; not consolidated for the full product claim |

Missing evidence is `UNPROVEN`, not a pass.

## Specialist gate summary

| Review | Alpha | Beta | GA | Coordinator conclusion |
|---|---:|---:|---:|---|
| Product / DX | Conditional pass | Fail | Fail | Narrow path exists; documentation and ownership still conflict outside the corrected quickstart |
| Architecture | Conditional pass | Fail | Fail | PostgreSQL authority is credible; deployable topology, crash qualification, and compatibility evidence are not |
| Reliability / SRE | Conditional pass | Fail | Fail | Health and bounded recovery contracts exist; SLO, paging, load, failover, and rollback evidence do not |
| Security / abuse | Conditional pass | Fail | Fail | Strong local controls exist; hosted isolation, abuse bounds, lifecycle, and independent evidence remain open |
| Performance / cost | Conditional pass | Fail | Fail | Component measurements and deterministic costing exist; whole-product peak and tails are unmeasured |
| Launch / ops / docs | Conditional pass | Fail | Fail | Release gate and docs exist; one clean candidate, named operators, support path, and lifecycle proof do not |

## Deduplicated findings

### PGR-001 — Exact-candidate execution safety is incomplete

- **Severity:** CRITICAL
- **Evidence:** the canonical execution-contract evidence is incomplete and not
  release authority; concurrent claims/budgets, duplicate-free settlement,
  crash reconciliation, and full-schema recovery are not proven together.
- **Why it matters:** a race or crash around dispatch and settlement can
  duplicate an irreversible effect, lose authority, or leave a run permanently
  ambiguous.
- **Required change:** one immutable candidate MUST pass all behavioral cases
  against a disposable five-role database, including kill/restart at each effect
  boundary and reconciliation to a terminal receipt.
- **Owner type:** engineering
- **Phase blocked:** Beta

### PGR-002 — Shared-hosted tenant isolation is unproven

- **Severity:** CRITICAL
- **Evidence:** [the historical RLS plan](../security/multi-tenancy-rls.md) and
  newer tenant-bound migrations/evidence do not form a reconciled full-schema,
  full-path proof. Logs, prompts, caches, object keys, and derived stores are
  outside the old RLS guarantee.
- **Why it matters:** a missing predicate, wrong role/GUC, cache key, log field,
  or prompt assembly path can disclose another tenant's existence or data.
- **Required change:** security MUST enumerate every tenant table and every
  read/write/cache/prompt/object/log path, then attach exact-candidate adversarial
  proofs for forged tenant IDs, absent/wrong GUC, and all five database roles.
- **Owner type:** security + engineering
- **Phase blocked:** Beta

### PGR-003 — Restore, rollback, and mixed-version compatibility are not demonstrated

- **Severity:** CRITICAL
- **Evidence:** forward-only migrations and PITR procedures are documented, but
  no dated release-candidate restore, rollback-or-roll-forward, active-claim
  failover, or old/new binary compatibility matrix is authoritative.
- **Why it matters:** a faulty schema change can turn rollback into a slow
  restore/cutover with unknown data loss or outage duration.
- **Required change:** every candidate migration MUST declare expand/contract
  sequencing, reader/writer compatibility, one-way doors, mixed-version window,
  and data handling. The exact candidate MUST pass the full restore/cutover
  drill with measured RPO/RTO.
- **Owner type:** engineering + SRE
- **Phase blocked:** Beta

### PGR-004 — No immutable all-green release lane exists

- **Severity:** CRITICAL
- **Evidence:** the latest canonical readiness and maturity evidence does not
  bind an all-green source/image/schema/provider/policy set. The maturity report
  legitimately remains 0/9 when signed exact-candidate evidence is absent.
- **Why it matters:** component passes from different revisions can be combined
  into a release claim that no actual artifact earned.
- **Required change:** one clean candidate MUST bind commits, tree digest,
  images, migration head, policies, provider identity, tests, browser evidence,
  rollback evidence, and independent producer/verifier signatures.
- **Owner type:** engineering + release + security
- **Phase blocked:** Beta

### PGR-005 — Numerical service SLOs and error budgets are absent

- **Severity:** WARNING
- **Evidence:** recovery objectives exist, but no approved availability, API and
  stream latency p50/p95/p99, error-rate, queue/freshness, durability, or burn
  policy is authoritative.
- **Why it matters:** operators cannot classify degradation, page on burn, judge
  a load test, or decide whether a rollout is safe.
- **Required change:** product/SRE MUST approve numeric targets, measurement
  windows, exclusions, data sources, and multi-window burn actions before the
  load and observability gates can pass.
- **Owner type:** product + SRE
- **Phase blocked:** GA; instrumentation blocks Beta

### PGR-006 — Critical-path observability and incident response are incomplete

- **Severity:** WARNING
- **Evidence:** health and metric structures exist, but request/dependency/queue
  signals, cross-service traces, burn dashboards, tested alerts, paging, named
  primary/backup on-call, status, and support paths are not demonstrated.
- **Why it matters:** the service may look healthy while customer work fails,
  and a 03:00 responder has no proven harm-stopping path.
- **Required change:** live RED/USE signals MUST feed dashboards and burn alerts
  linked to tested runbooks. Primary and backup responders, escalation, support,
  and incident communication MUST be named and exercised.
- **Owner type:** SRE
- **Phase blocked:** Beta

### PGR-007 — Peak, tail latency, backpressure, and noisy-neighbor behavior are unproven

- **Severity:** WARNING
- **Evidence:** pool arithmetic and a bounded stress harness exist, but no
  checked-in representative Company OS load result establishes sustainable
  throughput, p95/p99 latency, queue age, memory, lock wait, or first-failing
  envelope.
- **Why it matters:** a hot tenant, provider slowdown, approval backlog, or 20×
  burst can exhaust shared resources before observed averages look dangerous.
- **Required change:** define the release peak and run mixed 1×/10×/20× workloads
  plus partial dependency failure. Evidence MUST include p50/p95/p99, queue age,
  errors, saturation, memory, retries, tenant fairness, and last-pass/first-fail.
- **Owner type:** engineering + SRE
- **Phase blocked:** Beta

### PGR-008 — Worst-user cost and work bounds are incomplete

- **Severity:** WARNING
- **Evidence:** configured spend and execution slots have authoritative limits;
  provider quota, review throughput, queue, memory, retention, and several
  per-run ceilings may be absent or observational.
- **Why it matters:** one authenticated tenant can remain inside run-count limits
  while consuming extreme tokens, time, tools, storage, review, or provider
  spend.
- **Required change:** supported profiles MUST set finite defaults for tokens,
  turns, tools, retries, wall time, artifacts/traces, spend, queues, provider
  concurrency, and retention. Missing prices or spend identity MUST fail closed.
- **Owner type:** product + engineering
- **Phase blocked:** Beta

### PGR-009 — Whole-product costing exists but is uncalibrated

- **Severity:** WARNING
- **Evidence:** the [cost model](COST_MODEL.md) now covers 1×/10×/100× baseline
  and degraded-provider scenarios across provider, compute, database, APIs,
  storage, egress, observability, review, and support. Inputs are planning
  estimates, not invoices or measurements.
- **Why it matters:** deterministic arithmetic can still give a confidently
  wrong margin or capacity decision when workload and labor assumptions drift.
- **Required change:** replace estimates with dated prices, invoices, workload,
  retention, and labor evidence, then compare against a later observed window
  using the digest-bound backtest.
- **Owner type:** product + engineering + finance
- **Phase blocked:** Beta unless explicitly waived with an owner

### PGR-010 — Onboarding sources contradict the supported profiles

- **Severity:** WARNING
- **Evidence:** the [quickstart](../QUICKSTART.md) now separates companion,
  secured-native, and source-development jobs and is contract-tested against
  installer help. The concurrently edited README and other launch material still
  require a final attribution-safe reconciliation.
- **Why it matters:** users can choose the wrong prerequisites, runtime, model
  policy, or success condition and make predictable failure the happy path.
- **Required change:** the README MUST keep only the Docker companion path above
  the fold, move legacy runtime instructions out of product onboarding, and link
  to the three profile jobs. All public quickstarts MUST remain contract-tested.
- **Owner type:** product + docs + engineering
- **Phase blocked:** Beta

### PGR-011 — Threat analysis exists but the security gate remains open

- **Severity:** WARNING
- **Evidence:** the [system threat and abuse model](../security/company-os-threat-model.md)
  now covers assets, boundaries, attackers, twenty threats, untrusted inputs,
  incident containment, and verification seams. Its own residual-risk register
  leaves hosted isolation, exact effect safety, lifecycle, break-glass, and
  candidate evidence open.
- **Why it matters:** a document can organize risk but cannot demonstrate that
  deployed controls stop an attack chain.
- **Required change:** security MUST run and sign the exact-candidate adversarial
  pack, resolve its phase-blocking threats, and record time-bounded waivers for
  any permitted residual risk.
- **Owner type:** security
- **Phase blocked:** Beta

### PGR-012 — Supply-chain safety is weaker than provenance

- **Severity:** WARNING
- **Evidence:** image SBOM/provenance and digest promotion exist. All current
  third-party GitHub Actions references are now pinned by full commit SHA, and
  a dedicated workflow rejects new mutable references. No mandatory
  Cargo/npm/image vulnerability plus secret-scanning promotion gate with
  expiring exceptions is proven.
- **Why it matters:** provenance can faithfully attest an artifact built from a
  vulnerable dependency or compromised moving action.
- **Required change:** the immutable action-ref contract MUST remain green.
  Vulnerability, image, and secret scans with expiring exceptions MUST block
  promotion.
- **Owner type:** security + release engineering
- **Phase blocked:** Beta

### PGR-013 — Privacy, retention, and deletion are incomplete

- **Severity:** WARNING
- **Evidence:** the versioned [data lifecycle inventory](../security/company-os-data-lifecycle.md)
  now covers eleven primary and derived store classes and makes every unknown
  residency, retention, access, legal-hold, export, and deletion decision
  explicit. It is deliberately unapproved and carries no release authority.
  Named approvals, production configuration, deletion SLAs, and end-to-end
  erasure proof remain absent.
- **Why it matters:** customer data may outlive policy or legal authority in a
  derived store after the primary company row is deleted.
- **Required change:** privacy, security, and product MUST resolve and approve
  every open lifecycle field. The exact candidate MUST then prove deletion
  propagation across online, derived, backup, export, and provider-controlled
  copies within the approved SLA.
- **Owner type:** privacy + security + product
- **Phase blocked:** GA

### PGR-014 — Console performance has no user-facing budget

- **Severity:** WARNING
- **Evidence:** browser smoke proves critical routes render; no repeatable LCP,
  INP, CLS, route TTFB, JavaScript/payload, hydration, or large-dataset evidence
  is authoritative.
- **Why it matters:** run stories, traces, graphs, and polling can remain correct
  while becoming unusable on ordinary hardware or large tenants.
- **Required change:** establish route budgets and a repeatable browser
  performance gate using representative large datasets and slow-device/network
  profiles.
- **Owner type:** engineering + design
- **Phase blocked:** Beta

## Remediation completed during this review

1. First-run execution now defaults to UI-only and blocks both Run actions until
   the selected provider is verified by `/api/agent-chat-runtime`.
2. A deterministic, versioned, digest-bound 1×/10×/100× cost model and
   later-actuals backtest seam now exist; they explicitly carry no release
   authority while uncalibrated.
3. A system-wide threat and abuse model now connects HTTP, OAuth, MCP,
   model/tool, executor, document, desktop, data, and supply-chain boundaries.
4. The stale RLS document is labeled as a historical plan and can no longer be
   cited as current hosted-release proof.
5. The quickstart now routes users by supported profile. Its contract test
   executes `install.sh --help` to detect option drift, and a dedicated
   SHA-pinned workflow runs that contract whenever the installer or quickstart
   changes.
6. Every current third-party GitHub Actions reference is pinned by full commit
   SHA. A repository-wide contract test and dedicated workflow reject mutable
   action references on future workflow changes.
7. A versioned, contract-tested data lifecycle inventory now covers eleven
   primary and derived store classes without inventing retention periods or
   deletion SLAs. All unresolved approvals remain explicit GA blockers.

These changes narrow risk and improve truthfulness. They do not convert missing
deployment-shaped evidence into a pass.

## Top five risks

1. **Duplicate or lost external effects after race/crash** — PGR-001.
2. **Cross-tenant disclosure through SQL or derived context** — PGR-002.
3. **Unrecoverable migration or failed restore during rollback** — PGR-003.
4. **Shipping an artifact different from the one whose components passed** — PGR-004.
5. **Operating blind under overload or partial dependency failure** — PGR-005 through PGR-008.

## MUST fix before the next stage

Before **Beta**, Company OS MUST:

1. pass the complete exact-candidate execution/concurrency/crash suite;
2. pass the full tenant-isolation inventory and adversarial pack;
3. complete restore, migration compatibility, and rollback/failover drills;
4. produce one clean digest-bound all-green release lane;
5. define the supported peak and pass representative mixed load;
6. emit live critical-path signals into dashboards and tested alerts;
7. name primary/backup release, SRE, security, docs, and support owners;
8. enforce finite worst-user resource/cost defaults;
9. reconcile all public onboarding sources; and
10. gate known dependency, image, and secret findings with expiring exceptions.

Before **GA**, Company OS MUST additionally:

1. approve numerical SLOs and error budgets with burn policy;
2. complete signed security analysis with no open CRITICAL findings;
3. prove regional/AZ failure behavior against the stated peak;
4. prove privacy/export/retention/deletion across derived stores;
5. establish customer support, status, incident communication, and lifecycle
   ownership; and
6. publish success metrics with baseline, target, and review date.

## SHOULD fix after the gate opens

- Expose the measured lower-token compaction strategy through governed per-lane
  policy and compare real provider quality/cost/latency before changing defaults.
- Promote incremental aggregates or alternate database/storage components only
  after measured thresholds identify a real bottleneck.
- Add polish and richer previews only when they do not widen the supported
  execution or authority claim.

## Open decisions and owners required

1. **Product:** Is the next release dedicated/local Alpha, design-partner Beta,
   or shared-hosted Beta? No gate may infer this from “release candidate.”
2. **Product + SRE:** What numeric availability, latency, error, freshness,
   durability, and peak workload define success?
3. **Engineering:** Which operations are externally irreversible, and which
   providers support lookup by stable idempotency key?
4. **Architecture:** What work, if any, must continue while PostgreSQL or the
   control plane is unavailable?
5. **Database owner:** What mixed-version interval is supported, and can the
   prior binary read/write every candidate schema?
6. **Security/privacy:** Which stores and external artifacts survive tenant
   deletion, under what retention or legal-hold authority?
7. **Release:** Who are the named primary and backup approvers, incident
   responders, and independent evidence verifier?

## Kill criteria

The rollout MUST stop, and no wider cohort may receive the candidate, if any of
the following occurs:

- any cross-tenant read, write, log, prompt, cache, object, or existence leak;
- any duplicate irreversible effect or unknown outcome that is retried without
  authoritative lookup;
- ledger/projection drift, missing terminal receipt, or actor/company mismatch;
- restore or rollback exceeds the approved RPO/RTO or violates tenant/authority
  invariants;
- error-budget burn, queue age, pool/lock saturation, provider failure, memory,
  or spend crosses its approved stop threshold;
- a secret appears in a response, prompt, receipt, log, trace, screenshot,
  fixture, or artifact;
- the deployed image, schema, provider/model, or policy digest differs from the
  signed candidate; or
- the named on-call, status, support, or rollback owner is unavailable.

## Evidence discipline

Source inspection, focused tests, historical reports, planning estimates, and
design documents remain useful but distinct evidence classes. No row in this
review is closed merely because a control is plausible or a test with narrower
scope passes. Closure requires the evidence named by the finding, bound to the
stage and release candidate it claims to authorize.
