# Roadmap to Market

**Goal:** move Company OS from "design-partner-ready with hand-holding" to
"self-serve market-ready," then to "enterprise-ready."

**Scope:** every gap identified in the readiness analysis. Tasks are ordered
by phase, with effort estimates (XS / S / M / L / XL) and dependencies. The
intent is that a PM can hand this to engineering and start a sprint plan
without rediscovering the design space.

**Effort key**

| Size | Range | Example |
|------|-------|---------|
| XS | ≤ 1 day | one-line config change |
| S  | 2–5 days | new endpoint + tests |
| M  | 1–2 weeks | new feature with UI |
| L  | 2–4 weeks | new subsystem |
| XL | > 1 month | new product surface |

---

## Phase 0 — Pre-launch hardening (already shipped)

These landed in the readiness pass and are listed here as done so the backlog
stays honest.

- [x] Slow-fail polling-loop fix (`agent-chat-server.ts`)
- [x] Health endpoint reconciled with runtime config (`agent_runtime.rs`)
- [x] Shared API contract crate (`crates/hsm-api-contract`)
- [x] Auth gate on OpenAI v1 passthrough
- [x] CI workflow for cache-backed meta-harness
- [x] Replace the contradicted 1.5B doc claim
- [x] `hsm_daemon` in Docker build
- [x] RLS scaffolding migration + design doc
- [x] Key-management runbook

---

## Phase 1 — Design-partner-ready (target: 4–6 weeks)

The bar: a known friendly team can be onboarded in **< 30 min with one
engineer-hour of help**, and Day-2 ops are not a fire.

### 1.1 Onboarding & first-run experience

- [ ] **P1-01 — `./bootstrap.sh` provisioning script** — S
  - Provisions Postgres (Docker), runs migrations, creates first company, prints `company_id` + admin URL
  - Acceptance: a fresh clone → working workspace in < 5 commands
  - Owner: TBD · Depends: none

- [ ] **P1-02 — Single-binary "hsm-up" command** — S
  - Wraps `hsm_console` + Next dev + optional daemon under one process supervisor (foreman / overmind / pure tokio)
  - Replaces the 3-terminal startup
  - Owner: TBD · Depends: P1-01

- [ ] **P1-03 — First-run wizard in the console** — M
  - Web UI: pick a company name → seed agents → connect first LLM provider → create first task
  - Replaces SQL-by-hand for new companies
  - Owner: TBD · Depends: P1-01

- [ ] **P1-04 — Workspace switcher in the UI header** — XS
  - Today: `companyId` is set via URL param. Need a dropdown.
  - Owner: TBD · Depends: none

### 1.2 Models / providers UX

- [ ] **P1-05 — `/workspace/models` page** — M
  - Paste API key, pick model, test connection, see live spend
  - Writes to existing `company_credentials` table; reads via existing endpoints
  - Acceptance: a non-engineer adds a new provider key without editing `.env`
  - Owner: TBD · Depends: none

- [ ] **P1-06 — DB-backed per-workspace OpenAI passthrough tokens** — S
  - Replace `HSM_OPENAI_PASSTHROUGH_TOKENS` env list with `company_credentials` rows
  - One token → one company; revocation is a `DELETE`
  - Owner: TBD · Depends: P1-05

- [ ] **P1-07 — Failover-on-429 in `LlmClient`** — S
  - When a provider returns 429, walk down `HSM_LLM_PROVIDER_ORDER` to the next configured key
  - Acceptance: integration test that simulates 429 from provider A and confirms B is tried
  - Owner: TBD · Depends: none

### 1.3 Multi-tenancy hardening (RLS Phase 2)

- [ ] **P1-08 — Connection-layer GUC setter** — S
  - At every `pool.begin()` for a per-tenant handler, run `SET LOCAL app.current_company_id = $1`
  - Wrapper helper in `src/company_os/mod.rs::tenant_tx(company_id)`
  - Acceptance: every handler that queries a tenant table uses the wrapper
  - Owner: TBD · Depends: none

- [ ] **P1-09 — `FORCE ROW LEVEL SECURITY` migration** — XS
  - Follow-up migration that flips all 15 tables from `NO FORCE` to `FORCE`
  - Cannot ship until P1-08 is in every handler
  - Owner: TBD · Depends: P1-08

- [ ] **P1-10 — Tenant-isolation regression test** — S
  - Integration test that creates 2 companies, populates each, and asserts a query bound to company A returns zero rows for company B
  - Owner: TBD · Depends: P1-09

### 1.4 Daemon-to-console auth

- [ ] **P1-11 — Bearer auth on `/runtime/daemons/*`** — S
  - Same pattern as P1-06: per-workspace daemon tokens in `company_credentials` (`kind = 'daemon_token'`)
  - Daemon presents token in `Authorization: Bearer` header on every call
  - Owner: TBD · Depends: P1-06

### 1.5 Day-2 operations

- [ ] **P1-12 — Startup refuses `sslmode=disable` in production** — XS
  - One-line check: when `APP_ENV=production` and `HSM_COMPANY_OS_DATABASE_URL` contains `sslmode=disable`, refuse to boot
  - Owner: TBD · Depends: none

- [ ] **P1-13 — `hsm_credentials_rekey` binary** — S
  - Re-encrypts every `company_credentials` row using a new master key
  - Required for zero-downtime master-key rotation
  - Owner: TBD · Depends: none

- [ ] **P1-14 — Per-tenant connection pool quotas** — M
  - Today: one shared pool of 20. One noisy company can saturate it for everyone
  - Add per-company semaphore around DB access (start with hardcoded 5 connections per company)
  - Owner: TBD · Depends: none

- [ ] **P1-15 — Honest pricing page in the console** — S
  - Internal page: shows per-company token spend, projected monthly cost, cost-per-task
  - Even pre-billing this gives operators visibility
  - Owner: TBD · Depends: none

### 1.6 Documentation gaps for partners

- [ ] **P1-16 — "Run your first task in 5 minutes" tutorial** — XS
  - Standalone `docs/QUICKSTART.md` with screenshots
  - Acceptance: a person who has never seen Company OS follows it and posts a successful task completion
  - Owner: TBD · Depends: P1-01

- [ ] **P1-17 — Per-feature how-to docs** — M
  - One page per major surface: Board, Daemon, Skills, Memory, Governance, Eval Packs
  - Owner: TBD · Depends: none

**Phase 1 exit criteria:**
- A new design partner is onboarded by a single Loom video + a 30-min call
- RLS Phase 2 is `FORCE` enabled with regression test green
- No env-var editing required to add a new LLM provider
- All public endpoints are auth-gated

---

## Phase 2 — First paid customer (target: 2–3 weeks after Phase 1)

The bar: a real PO can be cut, money is collected, a non-zero invoice is sent.
This phase deliberately skips marketing site polish — that's Phase 3.

### 2.1 Billing & metering

- [ ] **P2-01 — Stripe integration: subscription + customer** — M
  - Create Customer on first paid signup, monthly subscription against a Price ID
  - Webhook handlers: `customer.subscription.updated`, `invoice.payment_failed`, `customer.subscription.deleted`
  - Owner: TBD · Depends: none

- [ ] **P2-02 — Usage metering: agent runs + LLM spend** — S
  - Aggregate `spend_events` rows per company per billing period
  - Post to Stripe via metered usage record API
  - Owner: TBD · Depends: P2-01, P1-15

- [ ] **P2-03 — Plan enforcement: hard cap on monthly spend** — S
  - When a company exceeds plan limit, return 402 on agent-chat / daemon execution
  - Operators see a clear "upgrade or wait" banner
  - Owner: TBD · Depends: P2-02

### 2.2 Minimum legal

- [ ] **P2-04 — Terms of Service** — S (legal counsel time, not eng)
  - Boilerplate SaaS ToS; reference contractor for first draft
  - Owner: TBD · Depends: none

- [ ] **P2-05 — Privacy Policy** — S (legal counsel)
  - GDPR-aware, names every data category Company OS stores
  - Owner: TBD · Depends: none

- [ ] **P2-06 — Data Processing Addendum template** — S (legal counsel)
  - Standard DPA enterprise customers will ask for in week one
  - Owner: TBD · Depends: none

- [ ] **P2-07 — Customer-data-export endpoint** — S
  - `GET /api/company/companies/:id/export-bundle` → ZIP of every per-company row
  - Required for GDPR right-to-portability
  - Owner: TBD · Depends: none

- [ ] **P2-08 — Customer-data-delete flow** — S
  - `DELETE /api/company/companies/:id` with confirmation + 7-day soft-delete window
  - Cascade is already in the schema; need the user-facing flow
  - Owner: TBD · Depends: none

### 2.3 Support

- [ ] **P2-09 — Support inbox: `support@<domain>` → ticket tracker** — XS
  - Linear / Plain / Front; integrate with the in-app help widget
  - Owner: TBD · Depends: none

- [ ] **P2-10 — In-app help widget with screenshot upload** — S
  - "Report a problem" button on every workspace page → emails support@ with current URL + workspace + session ID
  - Owner: TBD · Depends: P2-09

- [ ] **P2-11 — Public status page** — XS
  - statuspage.io or BetterStack; subscribe to hsm_console health
  - Owner: TBD · Depends: none

**Phase 2 exit criteria:**
- First customer pays an invoice and the money lands in the bank
- A ToS / Privacy / DPA exists and is linked from the marketing site
- A support email goes to a tracked inbox

---

## Phase 3 — Self-serve launch (target: 8–12 weeks after Phase 2)

The bar: someone can land on `companion-os.dev`, sign up, pay, and use the
product without talking to a human.

### 3.1 Identity & signup

- [ ] **P3-01 — Email/password signup + email verification** — M
  - `argon2id` for password hashing (already in deps)
  - Magic-link option as an alternative
  - Owner: TBD · Depends: none

- [ ] **P3-02 — OAuth (Google, GitHub)** — S
  - Most common asks; pre-empts "I don't want another password"
  - Owner: TBD · Depends: P3-01

- [ ] **P3-03 — Workspace invite flow** — S
  - Invite by email; role assignment on join (admin / member / read-only)
  - Owner: TBD · Depends: P3-01

- [ ] **P3-04 — Password reset / account recovery** — XS
  - Standard "forgot password" with rate-limited email + token
  - Owner: TBD · Depends: P3-01

- [ ] **P3-05 — Session management UI** — S
  - "Active sessions" page; revoke + sign-out-everywhere
  - Owner: TBD · Depends: P3-01

### 3.2 Hosted environment

- [ ] **P3-06 — Production deployment target** — M
  - Fly.io / Render / Railway for the API (already have fly.toml stub in `deploy/company-os/`); Vercel for the Next.js console
  - Postgres: managed (Neon / Supabase / Crunchy)
  - Owner: TBD · Depends: none

- [ ] **P3-07 — Per-tenant database isolation (logical)** — M
  - Single shared Postgres but with RLS enforced + per-tenant connection pool
  - For enterprise dedicated-tenant, separate Postgres per customer (Phase 4)
  - Owner: TBD · Depends: P1-09, P3-06

- [ ] **P3-08 — CDN + image optimization for the console** — XS
  - Next.js Image + Vercel Edge (or Cloudflare Pages)
  - Owner: TBD · Depends: P3-06

- [ ] **P3-09 — Backup + point-in-time-restore for Postgres** — XS
  - Managed Postgres handles this; pick provider + verify restore drill
  - Owner: TBD · Depends: P3-06

### 3.3 Marketing surface

- [ ] **P3-10 — `companion-os.dev` landing page** — M
  - Hero, problem, solution, three product screenshots, pricing, signup CTA
  - Built in the same Next.js repo or separate Astro project
  - Owner: TBD · Depends: P2-04 (ToS for footer)

- [ ] **P3-11 — Public docs site** — M
  - VitePress is already set up at `docs-site/` — flesh out with Phase 1 docs
  - Owner: TBD · Depends: P1-16, P1-17

- [ ] **P3-12 — Pricing page with calculator** — S
  - Slider for "agent runs per month"; live cost preview
  - Owner: TBD · Depends: P3-10

- [ ] **P3-13 — Blog + changelog** — XS
  - Same Next.js project; markdown source
  - Owner: TBD · Depends: P3-10

### 3.4 Onboarding for self-serve

- [ ] **P3-14 — Interactive product tour on first login** — S
  - "Click here to create your first task" → walks through the loop
  - Owner: TBD · Depends: P1-03

- [ ] **P3-15 — Sample data: a pre-seeded demo workspace per signup** — S
  - On signup: provision a "Demo Company" with 5 tasks, 3 agents, a sample skill
  - Self-serve users see something interesting in 30 seconds, not an empty board
  - Owner: TBD · Depends: P3-14

- [ ] **P3-16 — Free trial: 14 days, no card required** — S
  - Hard cap on agent runs during trial; conversion flow on day 14
  - Owner: TBD · Depends: P2-03

### 3.5 Observability & incident response

- [ ] **P3-17 — Centralized logging (Grafana Loki / Axiom / Datadog)** — S
  - Today: tracing is wired but no aggregation pipeline visible
  - Owner: TBD · Depends: P3-06

- [ ] **P3-18 — Metrics dashboard (RPS, p50/p95 latency, error rate per endpoint)** — S
  - Prometheus crate already in deps; need scrape config + Grafana dashboard
  - Owner: TBD · Depends: P3-17

- [ ] **P3-19 — Alerting + on-call rotation** — XS
  - PagerDuty / Opsgenie; alerts on 5xx rate, DB connection saturation, queue depth
  - Owner: TBD · Depends: P3-18

- [ ] **P3-20 — Incident response runbook** — XS
  - One markdown page: who's on call, how to roll back, where logs are
  - Owner: TBD · Depends: P3-19

**Phase 3 exit criteria:**
- A stranger lands on companion-os.dev, signs up, pays, and runs an agent task
- There is a public status page and a paid on-call rotation
- Logs and metrics are queryable in production

---

## Phase 4 — Enterprise unlock (target: 3–6 months after Phase 3)

The bar: a Fortune-1000 IT department signs an MSA without crossing out half
the security exhibit.

### 4.1 Compliance

- [ ] **P4-01 — SOC 2 Type I audit** — XL
  - 1–2 months evidence collection, ~$15–30K audit cost
  - Vanta or Drata for evidence automation
  - Owner: TBD · Depends: Phase 3 complete

- [ ] **P4-02 — SOC 2 Type II audit** — XL
  - 6-month observation period after Type I
  - Owner: TBD · Depends: P4-01

- [ ] **P4-03 — HIPAA BAA-ready posture** — L
  - Per-tenant data keys (HKDF from master + tenant_id)
  - Audit log retention SLA
  - BAA template from legal
  - Owner: TBD · Depends: P4-01

- [ ] **P4-04 — GDPR Article 30 data inventory** — S
  - Standard "what data, where, why, how long" document
  - Owner: TBD · Depends: P2-05

### 4.2 Identity (enterprise)

- [ ] **P4-05 — SSO via SAML 2.0** — L
  - Okta / Azure AD / Google Workspace integration
  - SCIM for user provisioning
  - Owner: TBD · Depends: P3-01

- [ ] **P4-06 — Just-in-time (JIT) provisioning** — S
  - When SSO user logs in for first time, auto-create workspace membership
  - Owner: TBD · Depends: P4-05

- [ ] **P4-07 — Audit log API for SIEM ingestion** — S
  - `governance_events` exposed via JSONL stream endpoint for Splunk / Datadog / Elastic
  - Owner: TBD · Depends: none

### 4.3 Tenancy options

- [ ] **P4-08 — Dedicated-tenant deployment (separate Postgres per customer)** — L
  - Provisioning automation: one Helm release per customer or one Fly app per customer
  - Owner: TBD · Depends: P3-06

- [ ] **P4-09 — On-prem / customer-VPC deployment story** — XL
  - Terraform module + Helm chart customers run themselves
  - Owner: TBD · Depends: P4-08

- [ ] **P4-10 — Per-tenant data residency (US / EU)** — L
  - Multi-region deployment; signup picks region; data never leaves region
  - Required for several EU customers and any FedRAMP path
  - Owner: TBD · Depends: P4-08

### 4.4 Procurement

- [ ] **P4-11 — Master Service Agreement template** — S (legal)
  - Owner: TBD · Depends: none

- [ ] **P4-12 — Security questionnaire library** — S
  - Pre-filled answers to CAIQ, SIG, Vendor Security Alliance questionnaires
  - Owner: TBD · Depends: P4-01

- [ ] **P4-13 — Subprocessor list (public page)** — XS
  - Required by every enterprise compliance review
  - Owner: TBD · Depends: none

- [ ] **P4-14 — Insurance: E&O + cyber liability** — XS (insurance broker)
  - Often a procurement requirement; $5–15K/year
  - Owner: TBD · Depends: none

**Phase 4 exit criteria:**
- SOC 2 Type II report exists
- First enterprise contract signed at $50K+ ACV
- Security questionnaire answered without bespoke engineering

---

## Cross-phase: technical debt to retire

These don't gate market-readiness but accumulate compounding interest the
longer they sit. Schedule one per sprint.

- [x] **TD-01 — Delete `services/statica/`** — XS
  - Ideas harvested into native Company OS board/runtime/dead-star routes
  - Guarded by `scripts/statica-native-parity-contract.test.mjs`
  - Owner: Codex · Depends: none

- [ ] **TD-02 — Resolve `pool_live` unused-variable warning** — XS
  - Owner: TBD · Depends: none

- [ ] **TD-03 — `imap-proto` future-incompat warning** — XS
  - Upgrade or replace the email-reading dep
  - Owner: TBD · Depends: none

- [ ] **TD-04 — Expand the contract crate to cover all 84+ endpoints** — L
  - Today: covers the 4 daemon endpoints that bit us. Slowly move every endpoint's request/response types in
  - Owner: TBD · Depends: none

- [ ] **TD-05 — Consolidate the 20+ env vars into a versioned config file** — M
  - Today: `HSM_*` env soup. Move to `hsm-config.toml` with env overrides
  - Owner: TBD · Depends: none

- [ ] **TD-06 — Replace ad-hoc rate limiting with a tower middleware** — S
  - Today: each route reinvents
  - Owner: TBD · Depends: none

- [ ] **TD-07 — Load test: 50 concurrent agent runs** — S
  - Identify saturation points; right-size pool defaults
  - Owner: TBD · Depends: P1-14

---

## Recommended sequencing

```text
NOW          ┌─ Phase 1 ─────────────────────────────┐
             │ Onboarding · Models UI · RLS Phase 2  │
             │ Daemon auth · Pricing page · Tutorial │
             └───────────────┬───────────────────────┘
                             ↓
6 weeks      ┌─ Phase 2 ──────────────────────────────┐
             │ Stripe · Legal docs · Support inbox    │
             │ Status page · Data export/delete       │
             └───────────────┬────────────────────────┘
                             ↓
9 weeks      ┌─ Phase 3 ───────────────────────────────┐
             │ Signup · OAuth · Hosted env · Marketing │
             │ Docs site · Free trial · Observability  │
             └───────────────┬─────────────────────────┘
                             ↓
~5 months    ┌─ Phase 4 ────────────────────────────┐
             │ SOC 2 · SSO · Dedicated tenancy      │
             │ HIPAA · On-prem · Enterprise sales   │
             └───────────────────────────────────────┘
```

**Total elapsed to self-serve launch:** ~17–20 weeks of focused work for 2–3
engineers + 1 designer + 1 PM + part-time legal.

**Total elapsed to enterprise-ready:** ~9–12 months including SOC 2
observation window.

---

## What the founder should personally own

Not every task above is delegable. The founder's name should be on:

- **Pricing decision** (Phase 1, P1-15 + Phase 2, P2-03) — only the founder can pick the wrong number
- **First 5 design-partner conversations** — the product feedback that shapes Phase 2 lives here
- **Legal vendor selection** — DPA / ToS / MSA quality varies wildly by attorney
- **First enterprise sales calls** — until there's a sales hire
- **Brand / naming** — `Companion OS` is a placeholder; the founder decides what ships

Everything else can and should be delegated.

---

## Tracking

Suggested workflow:

1. Import this file's tasks into the Company OS board itself (eat your own dog food)
2. Group by phase tag (`phase-1`, `phase-2`, …)
3. Assign owner + ETA
4. Weekly: walk the phase-1 column; surface blockers
5. Monthly: re-read Phase 4 to make sure foundational choices in Phase 1–3 don't paint into a corner

The board itself is the answer to "where do we stand on getting to market."
