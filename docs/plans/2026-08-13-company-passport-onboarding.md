# Company Passport — seamless Company OS integration

Status: Approved product direction; execution-ready specification  
Date: 2026-08-13  
Design standard: [`.interface-design/system.md`](../../.interface-design/system.md)  
Primary route: `/workspace/companies/new`  
Resume route: `/workspace/companies/{companyId}/setup`

## 1. Decision

Company OS will replace its disconnected first-run demo and legacy onboarding wizard with one durable **Company Passport** integration system.

The same system supports:

- a company owner setting up their own company;
- an integration specialist assisting a customer;
- importing an existing Company OS workspace;
- pausing, resuming, reassigning, reviewing, activating, and auditing an integration.

Onboarding is complete only when the company has been provisioned, tenant authority has been handed off, required controls have been verified, and a commissioning receipt has been issued.

## 2. Problem

The repository already contains useful onboarding primitives, but the current customer journey is fragmented:

- `FirstRunOnboarding` demonstrates a proof task before the company operating model is established.
- `OnboardingWizard` is isolated in `/classic`, stores the interview in browser state, exposes internal template identifiers, and ends in one `Approve all` action.
- `POST /api/company/onboarding/apply` creates the company, policies, workflow-shaped tasks, and an owner credential, but it does not expose a durable onboarding session or reviewable change set.
- Skill bootstrap occurs after the main transaction and currently converts failure to an imported count of zero.
- Existing go-live checklist endpoints are not part of the onboarding journey.
- Platform authority, transport authentication, tenant authority, and the one-time owner credential are technically correct concerns but are not yet presented as a safe handoff.

The result is functional infrastructure without one dependable product path.

## 3. Existing assets to preserve

Do not create a parallel onboarding stack. Extend these assets:

- Onboarding contract catalog in `templates/company_os/onboarding_contracts/`.
- Contract parsing and gate evaluation in `src/company_os/onboarding_contracts.rs`.
- Draft and apply concepts in `src/company_os/http_onboarding.rs`.
- Company creation and owner-principal bootstrap.
- Tenant-bound mutation admission and governance receipts.
- Company go-live checklist endpoints.
- Company health endpoint and worker supervision proof.
- Workspace document ingestion, credential storage, connectors, projects, tasks, policies, agents, skills, and memory.
- Existing Company Console tokens, components, and workspace shell.

Existing endpoints remain available until the Company Passport path reaches behavioral parity and migration tests prove safe deprecation.

## 4. Goals

1. Begin or resume an integration in under two minutes.
2. Use one data model for self-serve and assisted setup.
3. Ask only questions that accepted evidence has not already answered.
4. Connect every material fact to evidence, an explicit assumption, or a human decision.
5. Preview the exact Company OS changes before activation.
6. Make activation idempotent and safe to retry.
7. Keep platform credentials and infrastructure details out of the customer interface.
8. Transfer authority to the tenant owner explicitly and auditably.
9. Verify the configured workspace with real policy and workflow checks.
10. Produce a durable commissioning receipt.

## 5. Non-goals for M1

- A generic CRM or implementation-project product.
- Automatic authority based only on model confidence.
- Autonomous outbound messages, payments, contractual commitments, or legal decisions.
- Replacing the connector, policy, task, project, or document systems.
- Building a separate onboarding runtime or execution mode.
- Supporting every industry contract before the generic and property-management paths are excellent.

## 6. Humans and permissions

| Participant | Can do | Cannot do |
|---|---|---|
| Company owner | Provide evidence, answer questions, make authorized decisions, approve the change set, accept tenant authority | Access platform authority or other companies |
| Company contributor | Provide assigned evidence and answers | Approve authority, critical policies, or activation unless separately authorized |
| Integration specialist | Coordinate the session, request evidence, propose facts, prepare mappings, run technical checks | Make customer business decisions without recorded authority |
| Platform operator | Create the provisional tenant, administer the integration service, recover failed provisioning | Act as the tenant owner after handoff |
| Reviewer / specialist | Review assigned legal, finance, security, or operational questions | View unrelated private evidence or approve outside assigned scope |

Internal notes and customer-visible notes are separate fields with separate access checks. Visibility is never inferred from UI placement.

## 7. Core model

### 7.1 Provisional tenant first

An authorized platform operation creates a provisional company row and binds the onboarding session to that company immediately. All subsequent facts, evidence, decisions, drafts, and receipts are tenant-scoped.

Add a company lifecycle state:

- `onboarding`
- `active`
- `suspended`
- `archived`

The provisional company cannot execute normal company work until activation. Its onboarding capability permits only the explicitly named onboarding routes.

This avoids a global pool of unscoped customer evidence and lets existing tenant isolation protect the integration from its first durable write.

### 7.2 Durable records

#### `company_onboarding_sessions`

- `id UUID primary key`
- `company_id UUID not null`
- `mode TEXT` — `self_serve`, `assisted`, `import`
- `status TEXT` — lifecycle below
- `current_stage TEXT`
- `contract_id TEXT`
- `preferred_locale TEXT`
- `secondary_locale TEXT null`
- `assigned_specialist TEXT null`
- `readiness JSONB`
- `version BIGINT` for compare-and-swap updates
- `created_by`, `created_at`, `updated_at`, `last_activity_at`
- `completed_at`, `cancelled_at` nullable
- unique open-session constraint per company (`status` not in `active`, `cancelled`), so a completed Passport remains auditable while a deliberate later integration cycle can begin

#### `company_onboarding_participants`

- session, participant identity, role, visibility class
- invitation digest, expiration, accepted/revoked timestamps
- no plaintext invitation secret stored

#### `company_onboarding_evidence`

- source kind, title, original locale, content digest, blob/artifact reference
- uploader, received time, retention class, sensitivity label
- processing status and malware/content-validation result
- never duplicate the source document in JSON event payloads

#### `company_onboarding_facts`

- stable fact key and typed JSON value
- plain-language rendering
- confidence and confidence basis
- verdict: `proposed`, `accepted`, `rejected`, `superseded`, `needs_review`
- evidence references and precise source locators
- affected workflow, rule, integration, or change-set references
- reviewer and verdict receipt

#### `company_onboarding_decisions`

- stable decision key, question, consequence, authorized role
- available options and selected option
- status, decision maker, decision timestamp
- evidence/fact dependencies and immutable decision receipt

#### `company_onboarding_draft_versions`

- immutable normalized snapshot of identity, operating model, policies, integrations, projects, tasks, agents, and skills
- parent version, source fact heads, content digest, author, timestamp
- no draft is mutated in place

#### `company_onboarding_change_sets`

- base draft version and target company revision
- deterministic operations grouped as `create`, `reuse`, `update`, `skip`, `blocked`
- human-readable summary plus machine-applicable payload
- digest, review state, reviewer, authorization receipt

#### `company_onboarding_apply_receipts`

- change-set ID, idempotency key, attempt number, status
- per-operation result, stable resource ID, dedupe key, error category
- counts for created, reused, updated, skipped, failed, and pending
- started/completed times and verified actor

#### `company_onboarding_verification_runs`

- change-set/apply receipt reference
- check catalog version
- per-check status, evidence reference, duration, and remediation
- final verdict: `passed`, `passed_with_exceptions`, `blocked`

#### `company_onboarding_handoffs`

- owner principal ID and token fingerprint only
- delivery method, issued/accepted/expired/revoked times
- platform-to-tenant authority receipt
- plaintext credential is never stored in the handoff row or event log

All mutable onboarding records require tenant RLS, immutable event history, and replay/idempotency tests consistent with other Company OS ledgers.

## 8. Session lifecycle

```mermaid
stateDiagram-v2
    [*] --> Draft: provisional company + session
    Draft --> Collecting: first answer or evidence
    Collecting --> Reviewing: required facts proposed
    Reviewing --> Collecting: evidence or decision changes
    Reviewing --> ReadyToApply: required reviews accepted
    ReadyToApply --> Applying: explicit authorization
    Applying --> ReadyToApply: retry-safe failure
    Applying --> Verifying: change set applied
    Verifying --> Reviewing: material exception
    Verifying --> Handoff: verification passed
    Handoff --> Active: owner accepts authority + proof succeeds
    Active --> [*]
    Draft --> Cancelled
    Collecting --> Cancelled
    Reviewing --> Cancelled
```

Valid status values:

- `draft`
- `collecting`
- `reviewing`
- `ready_to_apply`
- `applying`
- `verifying`
- `handoff`
- `active`
- `cancelled`

State changes are server-owned. The browser requests an action; it does not write arbitrary status values.

`active` is terminal for that Passport cycle, not a mutable working session. A later `Start a new integration cycle` action creates a new session linked to the prior commissioning receipt; it never reopens or rewrites the completed Passport.

## 9. Entry paths

### 9.1 Set up my company

1. Provide company name, primary location, preferred language, and owner contact.
2. Company OS creates the provisional tenant and Passport.
3. Upload existing documents or start a guided interview.
4. Review extracted facts and answer only missing questions.
5. Review operating model and controls.
6. Authorize the change set.
7. Verify and accept tenant authority.

### 9.2 Set up with an integration specialist

1. Specialist creates the provisional tenant and assigns the customer owner.
2. Customer receives a scoped, expiring intake link.
3. Passport shows assignments, due dates, visibility, and waiting party.
4. Specialist proposes mappings; the customer makes business decisions.
5. Specialist runs technical preflight and resolves integration exceptions.
6. Customer authorizes activation and accepts authority.

### 9.3 Import an existing workspace

1. Upload or select an export manifest.
2. Validate schema, version, tenant identity, digests, and unsupported resources.
3. Produce the same reviewable change set used by other modes.
4. Apply idempotently and run the same verification/handoff flow.

Import is not a privileged shortcut around evidence, policy, or authority gates.

## 10. Information architecture

### Routes

- `/workspace/companies/new` — entry choice and new Passport creation
- `/workspace/companies/{companyId}/setup` — resumable Passport
- `/workspace/companies/{companyId}/setup/evidence/{evidenceId}` — source review
- `/workspace/companies/{companyId}/setup/change-set/{changeSetId}` — activation preview
- `/workspace/companies/{companyId}/setup/receipt/{receiptId}` — commissioning receipt

After activation, the completed Passport remains reachable from company settings and becomes read-only except for a deliberate `Start a new integration cycle` action.

### Desktop layout

- Left: persistent five-checkpoint Passport rail.
- Center: the current working sheet.
- Right: evidence, missing decisions, accountable person, and activity.
- Header: company name, mode, autosave receipt, participants, help, and exit/resume affordance.
- Footer/action bar: one primary next action, one save state, and contextual secondary actions.

The interface must not display a generic dashboard of cards before the user understands the next required action.

## 11. Five Passport checkpoints

### 11.1 Identity

Collect legal/operating name, industry, locations, languages, owner, integration mode, and workspace boundaries. Workspace filesystem paths are an operator detail unless the local owner explicitly chooses one.

### 11.2 Evidence

Accept files and structured answers. Show processing, sensitivity, source location, extracted facts, reviewer verdict, and retention. Required evidence depends on the selected onboarding contract.

Supported M1 evidence:

- PDF, DOCX, XLSX, CSV, TXT, and Markdown
- pasted policy or interview notes
- existing Company OS export manifest

Email, calendar, CRM, and document-vault connectors may provide evidence after the corresponding connector permission is granted.

M1 includes safe local upload, validation, durable source storage, processing status, fact/source review, and retry. Phase 4 adds assisted assignments, richer source-location tooling, comments/reminders, and connector-sourced evidence; it does not defer the M1 evidence path.

### 11.3 Operating model

Review business outcomes, responsibilities, workflows, SLAs, recurring reports, escalation paths, initial projects/tasks, and boundaries. Render customer language; keep internal enums in an operator disclosure.

### 11.4 Controls & integrations

Review approval thresholds, prohibited autonomous actions, required reviewers, connector permissions, data scope, credential owner, and revocation. Each integration states read/write capability and the business purpose that justifies it.

### 11.5 Verified go-live

Review the change set, authorize activation, apply, verify, accept tenant authority, and issue the receipt.

## 12. Evidence and question policy

Question selection is deterministic over the accepted fact set and onboarding contract:

1. Read required fact/gate definitions.
2. Resolve accepted facts with valid evidence.
3. Identify conflicts, expired evidence, and missing authorized decisions.
4. Ask the highest-impact unresolved question.
5. Explain why it is required and what it affects.

Model-generated extraction may propose facts and questions, but it cannot mark a required gate satisfied without the contract evaluator and required verdict.

Confidence is displayed as supporting information. The operative statuses are evidence and human verdict.

When new evidence changes an accepted fact, mark dependent draft sections and decisions stale. Do not silently rewrite an approved change set.

## 13. Change-set contract

The activation preview groups operations by business domain and result class.

Example summary:

```text
Company identity       1 update
People and authority   1 owner, 3 roles
Operating model        6 workflows, 2 projects, 14 initial tasks
Controls               8 policy rules
Integrations           2 ready, 1 pending
Skills                 4 install, 2 reuse
Verification           9 required checks
Exceptions             2 requiring follow-up
```

Every operation contains:

- stable operation key;
- action (`create`, `reuse`, `update`, `skip`, `blocked`);
- target type and proposed values;
- evidence and decision references;
- dedupe strategy;
- permission/approval requirement;
- rollback or remediation note when applicable.

The customer can exclude optional operations. Required operations can only be resolved, not hidden.

## 14. Idempotent apply

Activation must be safe under duplicate clicks, network retry, console restart, and operator handover.

Requirements:

- Client supplies an idempotency key bound to session ID and change-set digest.
- Reusing a key with the identical canonical request returns the original operation or receipt; reusing it with a different request digest returns `409 Conflict`.
- Server takes a company-scoped advisory lock.
- Server rejects an approved change set whose draft, facts, decisions, or target company revision changed.
- Each resource uses a deterministic onboarding dedupe key.
- Existing matching resources are reported as `reused`, never recreated.
- Conflicting existing resources stop only the affected operation group and produce a remediation item.
- Apply receipts are written durably throughout the attempt.
- Post-transaction bootstraps such as skills are first-class steps with explicit results; failures are never converted silently to zero.
- Retry continues from verified results and cannot mint a second owner principal or surprise authority.

M1 may use staged transactions by domain, but the receipt must make partial completion explicit and retry-safe.

Long-running apply and verification actions return `202 Accepted` with a stable operation/receipt URL. The client polls or subscribes to that resource; it does not resubmit the mutation to discover progress. Compensation is explicit per operation. Company OS must not attempt a broad automatic rollback of externally visible connector actions when a safe reversal is unknown.

## 15. Authority and credential handoff

### Boundary

- Platform authority creates the provisional company and integration session.
- A scoped onboarding capability permits only session-specific evidence, answer, review, and decision actions.
- Tenant owner authority is minted exactly once during the handoff stage.
- Platform authority does not become tenant authority and must not be copied into the owner session.

Verification is deliberately split at the authority boundary. Before handoff, Company OS verifies that the owner principal record is unique, correctly company-bound, and can be issued without exposing plaintext. After the owner accepts the handoff, the owner performs one tenant-scoped authenticated proof request. The company becomes `active` and the final commissioning receipt is issued only after that proof succeeds.

### Customer experience

The UI says `Accept company ownership`, not `Copy principal token`.

For M1 local deployments, the one-time owner credential may be delivered as a protected one-time download/copy surface with:

- one reveal;
- expiration;
- explicit acknowledgment;
- fingerprint and token ID in the receipt;
- no plaintext in logs, analytics, database rows, URLs, or browser persistence.

When account/WebAuthn ownership is available, bind authority directly and retire manual secret transfer from the primary path.

Lost credentials require a governed recovery action. Replaying onboarding must never mint another owner silently.

## 16. API surface

All mutation routes require transport auth, the appropriate platform/tenant/session authority, an idempotency key, and an expected session version where applicable.

Common response rules:

- `409 Conflict` for stale session versions, stale authorizations, or idempotency-key reuse with a different digest;
- `422 Unprocessable Entity` for a well-formed action blocked by missing evidence, decision, permission, or contract gate;
- `202 Accepted` plus a stable status URL for asynchronous processing, apply, and verification;
- structured errors with a stable code, customer-safe message, responsible party, retryability, and remediation link;
- every response is tenant-bound and returns no secret material except the deliberate one-time handoff surface.

### Session

- `POST /api/company/onboarding/sessions`
- `GET /api/company/companies/{companyId}/onboarding/session`
- `PATCH /api/company/companies/{companyId}/onboarding/session`
- `POST /api/company/companies/{companyId}/onboarding/session/cancel`

### Participants and assisted work

- `GET|POST /api/company/companies/{companyId}/onboarding/participants`
- `POST /api/company/companies/{companyId}/onboarding/participants/{id}/invite`
- `POST /api/company/companies/{companyId}/onboarding/participants/{id}/revoke`
- `GET|POST /api/company/companies/{companyId}/onboarding/assignments`

### Evidence and facts

- `POST /api/company/companies/{companyId}/onboarding/evidence/initiate`
- `POST /api/company/companies/{companyId}/onboarding/evidence/{id}/complete`
- `GET /api/company/companies/{companyId}/onboarding/evidence`
- `GET /api/company/companies/{companyId}/onboarding/facts`
- `POST /api/company/companies/{companyId}/onboarding/facts/{id}/verdict`
- `GET /api/company/companies/{companyId}/onboarding/questions/next`
- `POST /api/company/companies/{companyId}/onboarding/answers`

### Draft, decisions, and change set

- `GET /api/company/companies/{companyId}/onboarding/drafts`
- `POST /api/company/companies/{companyId}/onboarding/drafts/generate`
- `POST /api/company/companies/{companyId}/onboarding/decisions/{key}`
- `POST /api/company/companies/{companyId}/onboarding/change-sets`
- `GET /api/company/companies/{companyId}/onboarding/change-sets/{id}`
- `POST /api/company/companies/{companyId}/onboarding/change-sets/{id}/authorize`

### Apply, verify, and handoff

- `POST /api/company/companies/{companyId}/onboarding/change-sets/{id}/apply`
- `GET /api/company/companies/{companyId}/onboarding/apply-receipts/{id}`
- `POST /api/company/companies/{companyId}/onboarding/verification-runs`
- `GET /api/company/companies/{companyId}/onboarding/verification-runs/{id}`
- `POST /api/company/companies/{companyId}/onboarding/handoff/issue`
- `POST /api/company/companies/{companyId}/onboarding/handoff/accept`
- `GET /api/company/companies/{companyId}/onboarding/commissioning-receipt`

Current `contracts`, `draft`, and `apply` endpoints become compatibility adapters over the session service during migration.

## 17. Verification catalog

Required M1 checks:

1. Company database and tenant context are healthy.
2. Company context can be read under tenant scope.
3. Before issue, owner authority is unique and company-bound; after acceptance, the owner completes a tenant-scoped authentication proof.
4. Platform authority cannot masquerade as tenant authority.
5. Required policies exist and a prohibited sample action is refused.
6. Projects/tasks/workflows match the authorized change set.
7. Required skills and tools are available or explicitly excepted.
8. Configured connectors pass read/write probes appropriate to their approved scope.
9. One proof task completes with evidence and a receipt, or is deliberately skipped with approval when execution is not configured.
10. Go-live checklist has no unresolved required item.
11. Backup/recovery expectation is recorded for the deployment type.
12. Commissioning receipt digest matches the applied and verification receipts.

Verification is read-only or uses clearly labeled synthetic records that are cleaned up or retained as proof according to the check contract.

## 18. Failure and recovery

| Failure | Required behavior |
|---|---|
| Browser refresh or device change | Resume from durable session and last accepted version |
| Duplicate submit | Return the existing receipt for the idempotency key |
| Concurrent edit | Return conflict with before/after comparison; never last-write-wins silently |
| Evidence processing fails | Preserve source and show retry/remediation without accepting derived facts |
| New evidence conflicts with an approval | Mark dependent decision/change set stale |
| Integration credential fails | Keep unrelated domains applied; create explicit pending remediation |
| Apply process crashes | Receipt shows last terminal step; retry continues safely |
| Owner handoff expires | Reissue through governed recovery; do not expose prior secret |
| Required verification fails | Keep company lifecycle `onboarding`; show responsible party and next action |
| Operator leaves | Reassign session with complete history and no private note leakage |
| Customer cancels | Revoke invites/capabilities and apply retention policy to provisional data |

## 19. Privacy and security

- Encrypt sensitive evidence and credentials using existing Company OS credential/blob boundaries.
- Store digests and references in event payloads, not full private documents.
- Validate file type by content, bound upload size, scan where available, and reject executable content from document paths.
- Define retention classes and deletion behavior before accepting evidence.
- External-model extraction is opt-in and clearly indicates the data scope leaving the machine.
- Redact secrets and unnecessary personal information from excerpts and telemetry.
- Participant invites are scoped, expiring, revocable, single-purpose, and stored as digests.
- Customer and internal notes use explicit authorization and separate queries.
- Audit every evidence verdict, decision, authorization, apply attempt, verification, and authority handoff.

## 20. Language and localization

- Ask for preferred and secondary language during Identity.
- Ship complete `fr-CA` and `en-CA` customer catalogs with explicit fallback rules; do not use concatenated bilingual labels.
- Preserve every source document in its original language.
- Facts record source language and display translation separately when needed.
- French and English customer copy must be first-class catalogs, not concatenated labels.
- Decisions and receipts preserve the exact language accepted by the decision maker.
- Render dates, times, currency, numbers, pluralization, and addresses with the selected locale while preserving canonical stored values and the company time zone.
- Changing display language never changes the accepted wording or digest of an existing decision or receipt.
- Do not imply a translation is certified unless a qualified human certifies it.

The property-management acceptance fixture must exercise both French and English.

## 21. Delivery plan

### Phase 0 — contracts and safety

- Freeze the session/change-set/receipt schemas and authorization matrix.
- Add contract tests for route classification, tenant binding, idempotency, and secret redaction.
- Select a new migration version only after checking the live shared tree for collisions.

Exit: reviewed schema, route matrix, migration preflight, and negative authorization tests.

### Phase 1 — durable foundation

- Add lifecycle state, onboarding tables, RLS, immutable events, and replay tests.
- Implement provisional company/session creation, resume, CAS updates, and cancellation.
- Wrap current contract/draft behavior in the session service.

Exit: a session survives restart, concurrent updates conflict safely, and cross-tenant reads fail.

### Phase 2 — usable Company Passport M1

- Add `/workspace/companies/new` and resume route.
- Implement Identity, safe local evidence upload/validation, processing status, targeted interview, accepted-fact/source review, operating model, change-set preview, and autosave.
- Support self-serve and assisted modes over the same APIs.
- Add responsive and accessibility coverage.

Exit: generic and property-management fixtures—including one French document and an interrupted upload retry—reach `ready_to_apply` without `/classic`.

### Phase 3 — idempotent activation and verification

- Decompose current apply logic into deterministic operations.
- Add receipts, explicit skill/bootstrap steps, verification catalog, go-live integration, and authority handoff.
- Preserve compatibility endpoint behavior.

Exit: duplicate apply returns the same resources/receipt; forced mid-apply failure resumes without duplicates; commissioning receipt passes digest checks.

### Phase 4 — evidence and assisted operations

- Extend evidence with richer source locators and assisted review; add assignments, visibility, invites, comments, and reminders.
- Add email/document/calendar evidence connectors only after permission UI and redaction tests.

Exit: an integration specialist and customer can complete one shared Passport without external tracking spreadsheets.

### Phase 5 — migration and retirement

- Migrate eligible legacy onboarding data.
- Redirect the legacy wizard to Company Passport.
- Keep the first-run proof task as the final commissioning demonstration, not the opening step.
- Remove compatibility code only after telemetry and rollback windows pass.

## 22. Implementation shape

Prefer cohesive additions rather than growing the existing large modules:

- Rust domain/service: `src/company_os/onboarding/`
- HTTP adapter: `src/company_os/http_onboarding_sessions.rs`
- Existing `http_onboarding.rs`: compatibility adapter only
- UI model/client: `web/company-console/app/lib/company-passport/`
- UI components: `web/company-console/app/components/onboarding/`
- Routes: `web/company-console/app/workspace/companies/new/` and company-scoped setup routes
- Focused tests: onboarding domain tests, PostgreSQL live scenarios, route/auth contract tests, model tests, rendered/browser tests

Do not add a new runtime, protocol server, or alternate task engine.

## 23. Acceptance tests

### Product

- A first-time owner creates and resumes a Passport without seeing infrastructure terminology.
- An assisted session shows customer-visible assignments and separate internal notes.
- Uploading evidence suppresses already-answered questions.
- Conflicting evidence makes dependent decisions visibly stale.
- The change set distinguishes created, reused, updated, skipped, blocked, and pending operations.
- A completed Passport remains auditable and read-only.

### Correctness and reliability

- Applying the same authorized change set twice creates no duplicate company, owner, project, task, policy, skill, or connector record.
- A crash between operation groups resumes from the receipt.
- A changed fact/draft/company revision invalidates prior change-set authorization.
- Skill/bootstrap failure is visible and retryable.
- Migration downgrade is not implied; rollback uses the documented database recovery process.

### Security

- Cross-tenant session/evidence/fact reads are refused.
- Contributor cannot authorize critical decisions or activation.
- Platform principal cannot act as tenant owner.
- Owner credential plaintext never appears in logs, events, URLs, browser storage, analytics, or commissioning receipt.
- Expired/revoked invitation cannot read or mutate the session.

### Accessibility and interface

- The complete path meets WCAG 2.2 AA in automated checks plus manual keyboard and screen-reader review.
- Full keyboard completion at desktop and mobile widths.
- Status is never color-only.
- Upload works without drag-and-drop, and missing-item/error summaries link to the affected controls.
- Focus and live-region behavior are tested for autosave, validation, apply, failure, and receipt.
- Reduced-motion mode preserves every state transition.
- `fr-CA` and `en-CA` copy, locale-formatted values, and language switching fit without clipping, mixed-language concatenation, or mutation of accepted decision/receipt text.

### Browser anchors

Keep stable test IDs for:

- `company-passport`
- `passport-stage-identity`
- `passport-stage-evidence`
- `passport-stage-operating-model`
- `passport-stage-controls`
- `passport-stage-go-live`
- `passport-needs-decision`
- `passport-change-set`
- `passport-activate`
- `passport-verification`
- `passport-commissioning-receipt`

## 24. Success metrics

- Median time to start/resume: under 2 minutes.
- Required-fact source coverage at activation: 100% evidence, explicit assumption, or authorized decision.
- Duplicate resources caused by onboarding retries: zero.
- Sessions requiring an external tracking spreadsheet: zero for supported contracts.
- Apply failures with a usable recovery receipt: 100%.
- Required verification pass or explicit approved exception before lifecycle `active`: 100%.
- Owner authority accepted or governed recovery opened before specialist closure: 100%.
- Median customer questions reduced as evidence coverage increases.

## 25. Definition of done

Company Passport is done when one self-serve company and one assisted property-management company can complete the full flow—from provisional tenant through evidence, decisions, idempotent apply, verification, and owner handoff—using the modern Company Console only, with passing authorization, replay, browser, accessibility, and failure-recovery tests and a commissioning receipt that independently reconciles to the created Company OS records.
