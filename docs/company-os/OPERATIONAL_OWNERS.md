# Company OS operational owners

**Status:** adopted default on 2026-09-15; reversible by the founder  
**Decision record:** [ADR 0003](../adr/0003-service-objectives-and-operational-owners.md)

The 2026-09-15 platform-grade review (F-006) found role labels and task
assignees but no named humans. This file names them. A role with no backup is
a Beta blocker and is listed as such rather than hidden behind a team name.

| Role | Primary | Backup | Reach | Beta blocker |
|---|---|---|---|---|
| Release approver | Arnaud Bellemare | unassigned | phone, email | yes, until a second approver exists |
| Independent evidence verifier | unassigned | unassigned | n/a | yes; the maturity gate refuses a verifier who is also the producer |
| On-call responder | Arnaud Bellemare | unassigned | phone | yes |
| Database owner | Arnaud Bellemare | unassigned | phone | yes |
| Security owner | Arnaud Bellemare | unassigned | phone | yes |
| Support and status communication | Arnaud Bellemare | unassigned | email | yes |
| Documentation owner | Arnaud Bellemare | unassigned | email | yes, backup missing |

## Backups and the independent verifier

Reviewed 2026-09-16 by the founder: no second person exists today, so every
backup and the independent evidence verifier stay `unassigned` by decision,
not by omission. The consequences are accepted as written: the nine maturity
gates cannot pass (the verifier must be a different enrolled principal with
its own signing key), the release approver has no backup, and the Beta
blockers above stay open until a second person is named and enrolled.
Naming them is a one-line edit to the table plus the verifier's key
enrolment; nothing in code substitutes for it.

## First actions

The first harm-stopping action for every incident class is the company global
safe mode, which denies mutations without a deploy; the second is disabling the
affected provider or extension lane. Both are in
[RUNTIME_GUARDRAILS.md](RUNTIME_GUARDRAILS.md) and the
[threat model](../security/company-os-threat-model.md) incident-containment
section. A pager test has never been run; the primary is reached by phone.

## Service objectives

Numeric targets, error budget, and burn actions are in
[`config/company-os-service-objectives.v1.json`](../../config/company-os-service-objectives.v1.json),
contract-tested by `scripts/company-os-service-objectives.test.mjs`. They are
adopted defaults for the attended Alpha, not customer commitments; the
`instrumentation_status` block in that file says which SLIs are measured today
and which are not.
