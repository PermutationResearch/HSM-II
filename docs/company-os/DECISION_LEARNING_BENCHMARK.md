# Company OS decision-learning benchmark

This benchmark tests the Company OS claim at the decision level: does consuming
qualified organizational learning improve later decisions, or does performance
remain flat?

It is a deterministic causal-mechanism benchmark. It complements the live
Postgres/HTTP learning-consumer contract proof; it does not replace a field
trial on customer decisions.

## Claim boundary

Use the [learning-claim contract](./DECISION_LEARNING_CLAIM_CONTRACT.md) when
describing any result. The deterministic benchmark can exercise the consumer
mechanism but earns no operational claim level: its hidden utilities, outcomes,
and intervention rules are fixtures. The replay adapter can attest at most to
**structural** reuse when its cited lineage is complete; it cannot self-award a
decision-effective, business-effective, ROI, or recursive-self-improvement
claim. Those higher levels require independent review of the full protocol,
trajectory, and outcome evidence.

## Comparison contract

Every round runs the same hidden-utility scenarios through two paired arms:

1. `without_company_os_learning` uses the unchanged static policy.
2. `with_qualified_company_os_learning` may use a policy delta only after its
   source round and only when all of these are true:
   - the evaluation passed;
   - the evaluator was independent;
   - promotion was verified;
   - the promoter was independent;
   - observed-successor evidence exists;
   - the learning has no policy or execution authority.

The policy sees the scenario segment, not the hidden utility table. The scorer
uses that table only after the recommendation to compute outcomes and evidence
correctness. Human intervention is deterministic and identical in both arms.

Each decision trace records the complete qualified feed available in that
round, the matching learnings, the exact cited learning, recommendation, human
override, executed action, outcome, regret, and cost.

## Metrics

- **Outcome quality:** mean realized utility normalized to each scenario's
  utility range, after human intervention.
- **Regret:** mean optimal utility minus realized utility, after intervention.
- **Recommendation regret:** the same difference before intervention, so human
  rescue cannot hide a weak recommendation.
- **Override rate:** human overrides divided by recommendations.
- **Cost:** explicit synthetic process-cost units for decision evaluation,
  qualified-learning retrieval, and human intervention. These are not USD.
- **Evidence accuracy:** cited claims whose supported action matches the hidden
  optimal action divided by all cited claims.
- **Compounding:** first-to-last trends, OLS slope by round, and
  difference-in-differences: the learning-arm change minus the baseline change.

The report sets `learning_advantage_observed` only when outcome quality and
evidence accuracy improve while realized regret, recommendation regret,
override rate, and total process cost all decline relative to the baseline
trend. This is a directional mechanism finding, not a statistical claim.

## Run

```bash
python3 scripts/company_os_decision_learning_benchmark.py \
  --fixture known-signal \
  --rounds 5 \
  --output runs/company-os-decision-learning/known-signal/report.json \
  --trace-output runs/company-os-decision-learning/known-signal/decisions.jsonl \
  --csv-output runs/company-os-decision-learning/known-signal/rounds.csv

python3 scripts/company_os_decision_learning_benchmark.py \
  --fixture no-signal \
  --rounds 5 \
  --output runs/company-os-decision-learning/no-signal/report.json \
  --trace-output runs/company-os-decision-learning/no-signal/decisions.jsonl \
  --csv-output runs/company-os-decision-learning/no-signal/rounds.csv
```

The known-signal fixture stages three independently qualified policy deltas in
successive rounds and includes one harmful delta without promotion evidence.
The no-signal fixture is a falsification control: both arms must remain exactly
equal and the benchmark must refuse to claim an advantage.

Custom JSON specs can be passed with `--input`. They use the same shape returned
by `known_signal_fixture()` in
`scripts/company_os_decision_learning_benchmark.py`.

## Historical Decision Episode replay

The replay adapter turns an immutable export of mature Decision Episodes into a
time-ordered paired benchmark. It is intentionally stricter than the fixture:
raw episodes show what was chosen and later observed, but they do not establish
the outcome of every option that was not chosen. A replay pack must therefore
declare, before scoring, an evidence-linked utility for every sealed alternative.

The versioned replay input contract is
`hsm.company_os.decision_learning_replay.v1`. It requires:

- source `company_id`, export time, and the SHA-256 digest of the Decision Story
  export;
- a mature observed outcome, its metric and evidence refs, sealed alternatives,
  and observed utility for each included Decision Episode;
- a declared counterfactual utility for every sealed alternative and the method
  used to establish it;
- one reviewed action mapping for each qualified decision learning, bound to its
  source Decision Episode, source-outcome time, qualification time, source
  outcome/learning-document, evaluation, promotion, and successor digests; and
- timestamps which make qualification strictly earlier than the decision it can
  influence. A learning cannot influence decisions opened at the same time.

It rejects incomplete episodes rather than assigning them zero value, and it
preserves the source/pack digests, episode IDs, outcome evidence refs, declared
counterfactual method, and exact learning citation in its outputs.

```bash
python3 scripts/company_os_decision_learning_replay.py \
  --input fixtures/company-os-decision-learning/decision-episode-replay.example.json \
  --output runs/company-os-decision-learning/replay-example/report.json \
  --trace-output runs/company-os-decision-learning/replay-example/decisions.jsonl \
  --csv-output runs/company-os-decision-learning/replay-example/rounds.csv
```

The example pack is illustrative—not customer evidence. To run a real replay,
export the company’s Decision Stories, hash that export, declare and lock the
counterfactual scoring table and action mappings under review, then run the
adapter against that immutable pack.

### Exporting a stable Decision Story bundle

`company_os_decision_story_export.py` is the read-only first step for a real
replay. It calls only these authenticated GET routes:

- the Decision Episode inventory;
- each selected replay-verified Decision Episode and its Decision Story; and
- the qualified-learning feed.

It reads the inventory and qualified-learning feed both before and after the
per-episode reads. It also re-reads every selected Episode and Story after the
first Story projection. If any response changes, the command fails instead of
calling the result a stable snapshot. It never sends a decision command and
never writes to Company OS.

The command needs a company-agent principal in `HSM_PRINCIPAL_TOKEN`; when
transport auth is enabled it additionally uses the optional
`HSM_COMPANY_API_BEARER_TOKEN`. Tokens remain in process environment and are
not written to the exported JSON.

```bash
HSM_CONSOLE_URL=http://127.0.0.1:3847 \
HSM_COMPANY_ID=<company-id> \
HSM_PRINCIPAL_TOKEN=<company-agent-principal-token> \
python3 scripts/company_os_decision_story_export.py \
  --output runs/company-os-decision-learning/<company>/decision-story-export.json
```

Pass `--episode-id <id>` repeatedly to select a reviewed comparable decision
family; every requested ID must appear in the authenticated inventory. The
output is a `hsm.company_os.decision_story_export_bundle.v1` envelope. Its
printed `export_digest` is the digest of the contained immutable export and is
the value to put in `source.decision_story_export_digest` of the reviewed
replay pack. The export gives evidence and provenance—not counterfactuals—so
the replay adapter will still refuse to score it until a domain owner locks the
utility table, counterfactual method, and learning-to-action mappings.

## What this proves and does not prove

A successful known-signal run shows that the **fixture** consumer turns staged,
qualified, temporally valid policy deltas into better fixture-scored later
decisions with exact attribution, while refusing future and unqualified
changes. A flat no-signal run shows that this harness does not award an
automatic fixture-learning bonus.

It does not yet prove customer-level ROI, robustness to noisy causal signals,
or statistical generalization. The replay adapter makes that next measurement
possible, but a real proof requires many historical or prospectively collected
Decision Episodes, predeclared utilities and cost weights, then bootstrapped
paired differences.

## Real-pilot preflight

Before collecting a customer cohort, freeze the decision family and measurement
contract in a versioned pilot protocol. The protocol is intentionally separate
from Decision Episodes and from replay results: it is a commitment about how
future evidence will be assessed, not evidence of a customer outcome.

Start from the deliberately incomplete, non-customer template:

```bash
python3 scripts/company_os_decision_learning_pilot.py \
  --input fixtures/company-os-decision-learning/decision-learning-pilot.template.json \
  --output /private/company-os-pilot/readiness.json \
  --allow-draft
```

The resulting `draft_not_ready` report is the expected result. Copy the
template to an access-controlled pilot location; replace every
`REQUIRED_BEFORE_APPROVAL` field with the domain owner's actual choice, then
predeclare all six metric thresholds, including the minimum per-arm mature
episode count. The protocol requires all of the following before baseline
capture can start:

- one named decision family, owner, sealed alternatives version, and constraints;
- an authoritative outcome measure, maturity condition, outcome horizon, and
  evidence source;
- matched decision fields, stratification, reviewed counterfactual method,
  operating-cost method, and sample-size rationale;
- the exact baseline and qualified-learning arms, in the order baseline
  capture → shadow comparison → controlled rollout;
- identical case information and tool access, matched model/token/latency/cost
  budgets, treatment-only learning access, blinded evaluation, fresh-case and
  leakage methods, uncertainty reporting, and failure thresholds;
- only independently evaluated, promoted, observed-successor-qualified learning,
  strictly earlier than the Decision Episode it can influence, with the exact
  influence recorded; and
- distinct pilot owner, independent evaluator, and independent promoter, plus
  a separate authority requirement for any controlled rollout.

After a business owner has approved the completed protocol, run the same command
without `--allow-draft`. It emits a content digest and only reports
`ready_for_baseline_capture`; it never declares a rollout, an outcome, or ROI.
An approved protocol does not authorize live learning consumption. The rollout
still requires separate authority at the point of effect.

For a customer-pilot replay, bind the protocol to the immutable replay source
and provide the exact reviewed protocol at execution time:

```json
{
  "source": {
    "evidence_class": "customer_pilot_outcome_evidence_pending_independent_review",
    "decision_learning_pilot_protocol_digest": "sha256:<digest printed by preflight>"
  }
}
```

```bash
python3 scripts/company_os_decision_learning_replay.py \
  --input /private/company-os-pilot/replay-pack.json \
  --pilot-protocol /private/company-os-pilot/approved-protocol.json \
  --output /private/company-os-pilot/replay-report.json
```

The adapter rejects a customer-pilot pack that has no approved protocol, no
protocol digest, or a digest that does not match the supplied protocol. Its
evidence class remains **pending independent review**; a replay alone does not
establish prospective causal impact, customer ROI, or production readiness.
