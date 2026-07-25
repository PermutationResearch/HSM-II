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

**A fixture is not contact.** A local test double encodes what we *believe* the dependency
does. A fully green suite against it proves internal consistency, not external correctness —
which is exactly why `web-run-endpoint`'s citation-marker risk is invisible to 31 passing tests.

## The slice cap

> **No third slice may land on an arc before one real call.**

Encoded as `slice_cap_without_contact: 2` in the inventory. An arc exceeding it must carry a
non-empty `waiver` explaining why, and the contract fails otherwise. The cap is not a
productivity rule — it bounds how much work can be built on an unvalidated assumption before
that assumption is checked. `web-run-endpoint` reached eight slices; had the cap existed, its
citation-marker risk would have surfaced at slice two rather than slice eight.

## Status vocabulary

| status | meaning |
| --- | --- |
| `blocked-on-operator` | Needs an input only the operator holds. Not startable by an agent. |
| `ready-to-prove` | Nothing external is missing; the proof simply has not been run. |
| `proven` | One real call has happened. Row must cite the evidence and is then retired from the cap. |

## Open rows

| Id | Arc | Never run against | Slices | Blocker | Cheapest proof |
| --- | --- | --- | --- | --- | --- |
| `web-run-endpoint` | `aua` | the operator's reimplemented web.run endpoint | 8 ⚠ waived | `HSM_WEB_RUN_ENDPOINT` / `HSM_WEB_RUN_API_KEY` unset everywhere | one `search_query` call; diff returned citation markers against `reference_count()` |
| `admission-override-mutation` | `bat` | an authenticated owner/admin hold → rollback | 2 | needs an owner/admin principal token; mutates live state | on a scratch company: hold → confirm `held` → rollback → confirm cleared |
| `stepfunctions-broker` | `e4q` | an installed AWS Step Functions state machine | 1 | **no state-machine ARN configured** — credentials *are* present | point the broker at one deployed state machine; run a single recovery transcript |
| `governed-code-mode-worker` | `ls8` | a live executor + DB running `GovernedCodeModeSession` | 1 | decision taken 2026-07-25; gate exists — now just needs a company named in `HSM_CODE_MODE_COMPANIES` | name one company on macOS; run one governed code-mode turn |

### Correction carried by this ledger

`e4q` is recorded in its bead as gated on "installed AWS evidence", which reads as *credentials
missing*. Measured 2026-07-25: `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, and
`AWS_DEFAULT_REGION` **are** set in `.env`. What is absent is a configured state-machine target.
That is a narrower and more actionable blocker than the bead states.

## Highest-risk row

`web-run-endpoint`. Not because it is the most blocked, but because its failure mode is
**silent and compounding**: `reference_count()` is a byte-exact port of the upstream citation
renderer, so a different marker syntax makes `missing_specialized_results()` report false
omissions on every specialized call — and since 2026-07-25 that also suppresses belief
formation in `web_ingest`. Eight slices rest on one unconfirmed assumption that fails quietly.

## Scope

This ledger tracks **external reality contact**, not every unmet gate. `hsm-3c8` (asupersync)
is deliberately absent: it is blocked on held-out evidence and independent review, but it *has*
been run against the real crate under nightly. Unmet promotion gates belong to their own beads.

## Retiring a row

Move `status` to `proven`, cite the evidence (what was called, what came back, what it
confirmed or corrected), and record any contract correction the real call forced. Rows stay in
the inventory once proven so the contract can keep the claim honest.
