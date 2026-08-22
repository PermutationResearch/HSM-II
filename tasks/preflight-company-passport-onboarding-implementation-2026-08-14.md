# Preflight — Company Passport guided onboarding implementation

Status: superseded for production hardening by `preflight-company-passport-production-completion-2026-08-14.md`; the durable server session is no longer a follow-on.

Goal: Ship a working `/workspace/companies/new` guided Company Passport surface that uses the existing onboarding draft/apply APIs, replaces technical intake with business-language decisions, and produces a reviewable activation receipt.

Risk 1: The shared dirty tree contains active Console work. If this happens: add isolated Company Passport files, inspect every touched-file diff before editing, and do not rewrite the existing first-run or legacy onboarding surfaces.

Risk 2: The existing onboarding API has unsafe inferred defaults. If this happens: normalize external messaging to human approval in the Passport change set, deduplicate policy rules, keep activation explicit, and disclose server limitations rather than implying unattended safety.

Risk 3: The current API has no durable onboarding-session/evidence model. If this happens: make the browser session resumable, use the live draft/apply primitives, label local evidence staging honestly, and keep the durable server-side session as a documented follow-on rather than inventing a parallel runtime.

Abort if: implementation requires overwriting active uncommitted onboarding files, applying migrations, modifying canonical company data during verification, or weakening tenant/approval boundaries.

Verification: run focused Company Passport model/contract tests, TypeScript noEmit, production build when feasible, browser inspection of `/workspace/companies/new`, `git diff --check`, and the shared-tree doctor.
