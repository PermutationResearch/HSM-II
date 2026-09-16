# Override Researcher

The Override Researcher is a **read-only research stage** in the Company OS
decision-learning loop. It turns a stable export of completed Decision Stories
into bounded, reviewable hypotheses about repeated expert overrides.

It answers a narrow question:

> Did operators repeatedly change the same recommendation in the same way,
> for the same recorded reason, and do those cases have mature outcome
> evidence worth independently evaluating?

It does not answer whether the operators were right, whether the proposed
change would improve future decisions, or whether a customer gained value.

## Input and output

The researcher accepts two immutable inputs:

1. a `hsm.company_os.decision_story_export_bundle.v1` produced by
   [`company_os_decision_story_export.py`](../../scripts/company_os_decision_story_export.py);
2. a policy-owner-declared
   [`hsm.company_os.override_research_scope.v1`](../../schemas/company_os_override_research_scope.v1.json).

The export digest is verified before analysis. The scope limits the decision
family by `decision_key_prefix`, names the policy that may eventually be
evaluated, requires at least two supporting overrides, and bounds report size.
The researcher fails closed when the export changed, is not a stable read
window, contains a cross-company story, or contains an inconsistent identity.

An eligible supporting override must be all of the following:

```text
recorded recommendation
  → human intervention with kind = override
  → changed selected option
  → human or hybrid resolution that enacted that option
  → mature outcome after resolution with evidence references
```

The researcher groups evidence only when the policy version, prior
recommendation, human-selected option, reason codes, and missing-context keys
are the same. A single override is deliberately suppressed as an anecdote.

Its output is a `hsm.company_os.override_research_report.v1` containing:

- the digest-bound export provenance and declared scope;
- candidates and their supporting Decision Episodes;
- mature outcome evidence without a causal-success label;
- exclusions and suppression reasons; and
- an `inert_learning_proposal_draft` for an accountable operator to submit.

The draft is not submitted by the command and has no policy or execution
authority. It is simply a convenient, evidence-linked starting point for the
existing `learning_proposed` event. Independent evaluation, promotion,
observed-successor qualification, and later citation remain required before a
future recommendation may consume the learning.

## Run

First export a stable, read-only Decision Story window for one reviewed decision
family. The export command uses authenticated `GET` routes only.

```bash
HSM_CONSOLE_URL=http://127.0.0.1:3847 \
HSM_COMPANY_ID=<company-id> \
HSM_PRINCIPAL_TOKEN=<company-agent-principal-token> \
python3 scripts/company_os_decision_story_export.py \
  --episode-id <episode-id-one> \
  --episode-id <episode-id-two> \
  --output /private/company-os-research/decision-story-export.json
```

Copy the example scope and replace its decision-family, prefix, policy, and
owner with the accountable owner's actual values:

```bash
cp fixtures/company-os-decision-learning/override-researcher.scope.example.json \
  /private/company-os-research/override-research.scope.json
```

Then generate the research report. This command reads and writes files only;
it has no network client and never sends a Company OS command.

```bash
python3 scripts/company_os_override_researcher.py \
  --input /private/company-os-research/decision-story-export.json \
  --scope /private/company-os-research/override-research.scope.json \
  --output /private/company-os-research/override-research-report.json
```

## Claim boundary

The report earns claim level **none**. It may truthfully say:

> Company OS identified repeated, enacted human overrides with mature outcome
> evidence as candidates for independent policy evaluation.

It may not say that Company OS learned, improved decisions, achieved ROI, or
recursively improved itself. Those claims remain governed by the
[Decision Learning Claim Contract](./DECISION_LEARNING_CLAIM_CONTRACT.md).

## What happens next

```text
Override Researcher
  → operator submits an inert proposal
  → independent evaluation and promotion
  → observed-successor qualification
  → later Decision Episode explicitly cites the qualified learning
  → paired fresh-case evaluation determines whether it improved decisions
```

The Override Researcher makes expert experience discoverable. The independent
evaluation and later paired comparison determine whether it deserves to become
institutional policy.
