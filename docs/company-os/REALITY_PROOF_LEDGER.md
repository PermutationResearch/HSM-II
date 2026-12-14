# Reality Proof Ledger

Authority for work that is **built but has never been run against the real thing it targets**.
`docs/company-os/REALITY_PROOF_INVENTORY.json` is the machine-readable source;
`scripts/reality-proof-ledger-contract.mjs` mechanically enforces that every row is accounted
for here, that every row names its cheapest proof, and that the slice cap is respected or
explicitly waived.

## Why this ledger exists

Company OS is strong at unit and live-PostgreSQL integration proof and thin at proof against
external reality. That gap is not random — it is **systematically aligned with what an agent
can verify alone**. Levels an agent can reach unaided (compiles, unit-tested,
live-Postgres-tested) get reached; levels needing operator-held inputs (a configured endpoint,
a deployed state machine, an owner token) accumulate. Without a name and a count, that backlog
lives only in scattered bead comments and never drains.

**A fixture is not contact.** A local test double encodes what we _believe_ the dependency
does. A fully green suite against it proves internal consistency, not external correctness —
which is exactly why `web-run-endpoint`'s citation-marker risk is invisible to 31 passing tests.

## The slice cap

> **No third slice may land on an arc before one real call.**

Encoded as `slice_cap_without_contact: 2` in the inventory. An arc exceeding it must carry a
non-empty `waiver` explaining why, and the contract fails otherwise. The cap is not a
productivity rule — it bounds how much work can be built on an unvalidated assumption before
that assumption is checked. `web-run-endpoint` reached eight slices; had the cap existed, its
citation-marker risk would have surfaced at slice two rather than slice eight.

## Aging

Visibility alone decays. A ledger nobody re-reads is the same silent backlog as scattered bead
comments, just in one file — so rows age and escalate.

- Every row carries `first_recorded`. Age is measured from **when the row entered this ledger**,
  not when the gap began: the ledger cannot honestly claim to have been watching before it
  existed. Where the true origin is known from commit or bead history it is recorded separately
  as `gap_since` (`web-run-endpoint` began 2026-07-19, six days before tracking started).
- Past `stale_after_days` (30) a row must carry a `reviewed_on` inside that same window. The
  choice is deliberate: **prove it, or consciously re-affirm that it is still blocked.** Silence
  is the one thing the contract refuses.
- A `reviewed_on` that itself falls outside the window stops counting. Re-affirmation expires,
  so a row cannot be parked once and forgotten.
- Every run prints `open_rows_by_age`, oldest first. The report is the nag; a row climbing that
  list is the thing to fix next.

The clock is injectable via `REALITY_PROOF_TODAY=YYYY-MM-DD`. Aging that can only be observed by
waiting is aging that never gets tested — all four transitions (inside window, escalation,
re-affirmation, expired re-affirmation) are exercised deliberately rather than in 30 days' time.

## Status vocabulary

| status                | meaning                                                                                  |
| --------------------- | ---------------------------------------------------------------------------------------- |
| `blocked-on-operator` | Needs an input only the operator holds. Not startable by an agent.                       |
| `ready-to-prove`      | Nothing external is missing; the proof simply has not been run.                          |
| `proven`              | One real call has happened. Row must cite the evidence and is then retired from the cap. |

## Open rows

| Id                            | Arc   | Never run against                                      | Slices     | Blocker                                                                       | Cheapest proof                                                                                          |
| ----------------------------- | ----- | ------------------------------------------------------ | ---------- | ----------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `web-run-endpoint`            | `aua` | the operator's reimplemented web.run endpoint          | 8 ⚠ waived | requires an approved `HSM_WEB_RUN_ENDPOINT` and `HSM_WEB_RUN_API_KEY`         | one `search_query` call; diff returned citation markers against `reference_count()`                     |
| `admission-override-mutation` | `bat` | an authenticated owner/admin hold → rollback           | 2          | needs an owner/admin principal token; mutates live state                      | on a scratch company: hold → confirm `held` → rollback → confirm cleared                                |
| `stepfunctions-broker`        | `e4q` | an installed AWS Step Functions state machine          | 1          | only a test adapter exists in the repository                                  | connect a production adapter to an authorized versioned state machine; run a single recovery transcript |
| `governed-code-mode-worker`   | `ls8` | a live executor + DB running `GovernedCodeModeSession` | 1          | needs a company in `HSM_CODE_MODE_COMPANIES` and an admitted task and gateway | name one company on macOS; run one governed code-mode turn                                              |

### Source review on 2026-12-14

All four rows remain blocked. The inventory records the relevant code at `aa5e848ab`.
This review made no live calls and did not inspect credentials. In particular, the only
implementation of `StepFunctionsExecutionApi` in the repository is `ScriptedSfn` in
the test module of `src/company_os/provider_recovery.rs`. An ARN alone cannot prove recovery.

## Highest-risk row

`web-run-endpoint`. Not because it is the most blocked, but because its failure mode is
**silent and compounding**: `reference_count()` is a byte-exact port of the upstream citation
renderer, so a different marker syntax makes `missing_specialized_results()` report false
omissions on every specialized call — and since 2026-07-25 that also suppresses belief
formation in `web_ingest`. Eight slices rest on one unconfirmed assumption that fails quietly.

## Scope

This ledger tracks **external reality contact**, not every unmet gate. `hsm-3c8` (asupersync)
is deliberately absent: it is blocked on held-out evidence and independent review, but it _has_
been run against the real crate under nightly. Unmet promotion gates belong to their own beads.

## Retiring a row

Move `status` to `proven`, cite the evidence (what was called, what came back, what it
confirmed or corrected), and record any contract correction the real call forced. Rows stay in
the inventory once proven so the contract can keep the claim honest.
