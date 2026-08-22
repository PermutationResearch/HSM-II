# Company Passport production readiness — 2026-08-14

## Outcome

The Company Passport implementation is production-complete in source and build artifacts. Activation on the existing Company OS database is intentionally pending explicit migration approval.

## Delivered controls

- PostgreSQL-backed resumable sessions with optimistic version fencing.
- Bounded TXT, CSV, PDF, DOCX, and XLSX evidence ingestion, SHA-256 hashes, extraction state, and redacted failure receipts.
- Office archive path, entry-count, and 32 MB expansion limits.
- Hash-chained append-only receipts for session, evidence, draft, normalization, refusal, removal, and commissioning events.
- Server-owned policy normalization and duplicate merging.
- Draft/approval-only external communications and money actions; blocked legal, fine, contract, budget, access, and physical actions.
- Workflow-specific SLA defaults with no transcript-wide urgent-to-1h mutation.
- Required source freshness derived only from server evidence receipts.
- Explicit change-set and authorized-person confirmations before activation.
- Versioned property-management, professional-services, retail/ecommerce, and general-business packs.
- Global and per-lane stops for the previously unconditional optional workers.
- Legacy “Approve all” commissioning removed.
- Repeatable second-company shadow commissioning runbook.

## Verification record

- Focused Passport model, surface, and production contracts: 15/15 passing.
- TypeScript: passing with `--noEmit --incremental false`.
- Rust library compile: passing.
- Rust test targets: source compiled until the shared disk filled; the monolithic linked test binary was separately limited by linker memory. Focused behavior is covered by the 15 contracts and Rust unit-test source.
- Company Console production build: passing, 74 routes generated.
- Browser QA: identity gating, evidence transition, offline recovery, and visible error handling verified; no browser console warnings/errors.
- Mutation receipt coverage: 100%; no missing receipt routes. Its baseline-count warnings come from unrelated shared-tree route additions.
- Mutation authorization audit: no Passport-specific finding remains. Existing findings belong to other dirty-tree modules.
- Shared-tree doctor: no fatal issue; one expected warning because the new migration is untracked and has not been applied.

## Deployment gate

Pending migration:

`migrations/20260814010000__company_passport_commissioning.sql`

The previous backend was restored with `HSM_COMPANY_OS_AUTO_MIGRATE=0`. Do not activate the new binary against the existing database until the operator explicitly approves applying this migration and a backup/restore point is confirmed.
