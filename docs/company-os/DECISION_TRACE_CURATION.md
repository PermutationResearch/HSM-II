# Decision-trace curation

Curation attaches an interpretation to a canonical decision episode. The episode
remains the history of recommendations, interventions, resolution and observed
outcomes. A curation records the source event sequence and hash, the conditions
under which the decision applies, its rationale, and its evidence references.
It does not create a second execution history.

Three dispositions have different effects:

| Disposition            | Result                                                                   | Authority                                                                 |
| ---------------------- | ------------------------------------------------------------------------ | ------------------------------------------------------------------------- |
| Context exception      | Retained, explicitly scoped context that must not be generalized         | No memory injection, eval case, learning proposal or runtime change       |
| Reusable evaluation    | A real company quality-pack case, with source provenance                 | Changes the evaluation dataset; does not establish that a rule is correct |
| System-change proposal | An inert candidate for a policy, ontology, constraint or workflow change | Requires separate human review before handoff to proposed learning        |

Reusable evaluations and system-change candidates require a resolved decision
with mature outcome evidence. A successful observation is evidence for curation,
not proof that every similar future decision should follow the same rule.
Curators remain responsible for the conditions and expected result they submit.

Conditions may be included in an evaluation prompt. Expected outcomes and scoring
assertions remain scoring metadata, separate from the evaluated agent's prompt.
Cases require an effective deterministic assertion; an expected-answer narrative
alone is insufficient. Publishing a case does not run a model or certify a score.

System-change review binds the exact curation digest and source-history version.
The reviewer must be an authenticated, device-authorized human with the required
company authority, distinct from the curator. A client-supplied name, an agent
role, or an old intervention labelled human does not establish that authority.
Rejection is terminal. Changed source history requires a new curation.

Explicit promotion after approval appends a canonical `ProposeLearning` event.
It remains proposed. Curation does not activate a skill, rewrite an ontology,
change runtime policy, or authorize execution. The existing verification,
independent review, evaluation, activation and rollback contracts still apply:
[trace-to-skill promotion](trace-to-skill-promotion-contract.md) and
[evaluation governance](eval-pack-and-scoring-contract.md).

The self-improvement family serves the curation routes. Company-scoped reads use
the existing read-principal boundary. Creation uses validation admission;
review and promotion use the human-approval boundary. Successful mutations and
refusals retain governance receipts. The storage is append-only and follows the
existing authorized company-erasure path.

## HTTP contract

Under `/api/company/companies/{company_id}`:

| Method and path                                  | Effect                                                                      |
| ------------------------------------------------ | --------------------------------------------------------------------------- |
| `GET /decision-episodes/{episode_id}/curations`  | Read the source episode's curation history                                  |
| `POST /decision-episodes/{episode_id}/curations` | Curate the exact source head and publish an evaluation case when applicable |
| `GET /decision-curations`                        | Discover retained context and candidates within the company                 |
| `GET /decision-curations/{curation_id}`          | Read the immutable curation and its review and handoff records              |
| `POST /decision-curations/{curation_id}/review`  | Approve or reject the exact system-change curation as a separate human      |
| `POST /decision-curations/{curation_id}/promote` | Hand an approved system-change curation to canonical proposed learning      |

Creation requires `expected_head_sequence`, `expected_head_hash`, `rationale`
and a tagged `curation`. Its `kind` is `exception_context`, `reusable_decision`
or `system_change`. All three preserve explicit applicability conditions.

An exception carries `summary`, `conditions`, `missing_context` and
`evidence_refs`. Missing context may be empty for a known, deliberate exception.
A reusable decision carries `summary`, `evidence_refs` and `eval_case`; the case
contains `label`, `persona`, `prompt`, `conditions`, `expected_outcome`, explicit
`expected_tools`, `scorer`, `kpis`, `threshold` and `weight`. A system change
carries `target_policy_ref`, `hypothesis`, `change_summary`, `conditions` and
`evidence_refs`.

Review requires `expected_curation_digest`, `decision` (`approve` or `reject`)
and a nonempty `note`. Promotion requires `expected_curation_digest`. Actor
identities come from authentication. Request fields cannot nominate a reviewer
or supply an approved status.

Evaluation labels are company-unique machine identifiers: 1 to 96 ASCII letters,
digits, periods, underscores or hyphens. An existing case is not silently
overwritten. The immutable curation retains the original case inputs and their
curation digest even if a later authorized evaluation-pack edit changes that case.

## Verification

The pure model has focused tests for scoped exceptions, complete cases,
deterministic KPI applicability, scoring separation, digest identity and bounded
requests. The HTTP acceptance suite includes nine curation cases alongside the
42 compiler cases. It exercises real principal admission, tenant isolation,
task-anchored refusal receipts, stale sources, human separation, terminal
rejection, canonical evaluation YAML and proposed-learning handoff.

Run `bash scripts/company-os-governed-analytics-http-test.sh`. The runner builds
one production HTTP test executable and runs the same bytes on owned fresh and
upgrade databases. Set `HSM_GOVERNED_ANALYTICS_HTTP_EVIDENCE_DIR` to retain its
checks, logs and executable identity. Its strict expected count is 51 tests per
database; a skipped or empty run is not acceptance.

Migration `20261129060000__decision_episode_company_erasure.sql` corrects an
existing company-erasure blocker: decision events and outcome requests follow
their root through company erasure. Direct decision-history deletion remains
append-only, and task/goal references retain their existing restrictions. The
curation acceptance suite also exercises the actual company-deletion route with
curation, review and learning-handoff records present.

Migration `20261129070000__decision_curation_eval_erasure.sql` also prevents the
evaluation instrument-change trigger from inserting an orphaned log row during
company erasure. Ordinary evaluation-case insert, update and delete operations
retain their instrument logs and quality-bound invalidation behavior.

Source and local acceptance evidence do not establish deployment to an operating
Company OS installation or that a curated business interpretation is true.
