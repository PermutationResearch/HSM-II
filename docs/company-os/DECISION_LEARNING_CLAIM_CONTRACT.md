# Company OS learning-claim contract

This contract keeps product language, implementation evidence, and evaluation
claims aligned. It applies whenever Company OS turns a decision outcome or
human intervention into a policy proposal that a later decision may reuse.

It is deliberately stricter than an architectural diagram, schema, benchmark
fixture, or successful demo. A claim is earned only by the evidence listed for
its level. Missing evidence lowers the claim; it does not become an inferred
zero or a favorable story.

## 1. Claim levels

| Level | Permitted claim | Required evidence | Not established by itself |
| --- | --- | --- | --- |
| **Structural** | Company OS retained governed learning and a later Decision Episode cited or reused it. | Complete lineage from motivating Decision Episode through candidate, independent evaluation, promotion/version, and an explicit later influence. | Causal improvement, transfer, customer value, ROI, or recursive self-improvement. |
| **Decision-effective** | A promoted learning improved later decisions in the declared decision family. | Structural evidence plus held-out or temporally fresh comparable episodes, paired treatment/control replay or rollout, matched resources, evaluator isolation, predefined outcome/regret metrics and failure thresholds, leakage checks, and uncertainty reporting. | Generalization beyond the stated family, customer ROI, or a better learner. |
| **Business-effective** | Company OS created value for the named customer workflow. | Decision-effective evidence plus real production outcomes, an appropriate baseline/control, realized value, latency, total operating cost, override outcomes, and constraint/safety/rollback evidence. | Value in another customer, decision family, or operating environment. |

The controlled synthetic fixture is **not customer evidence**. It may show a
fixture-scoped mechanism, but it does not earn a customer ROI or
business-effectiveness claim. A historical replay remains a replay unless its
protocol and evidence meet the decision-effectiveness conditions above.

## 2. Terminology guardrails

Use this description for the currently governed loop:

> **Company OS is a governed experience-to-policy learning system. It converts
> operational outcomes and expert interventions into independently evaluated,
> versioned decision policy that later decisions can cite and reuse.**

Do not describe a current policy-learning loop as **recursive self-improvement**
solely because it retains a policy delta. Reserve that term for the separate
learner-value track in which Company OS changes a mechanism that produces or
accepts future learnings—such as candidate generation, evidence eligibility,
similarity, evaluator selection, or promotion criteria—and the revised
mechanism produces better successor policies under matched conditions.

Forbidden without the corresponding evidence level:

| Phrase | Minimum level |
| --- | --- |
| “Company OS learns from operational experience” | Structural |
| “Company OS improves later decisions” | Decision-effective |
| “Company OS created customer value / ROI / savings” | Business-effective |
| “Company OS recursively improves itself” | Learner-value evidence described in section 5 |

“An external paper describes a closely aligned improvement-loop structure” is
safer than “the paper directly validates our architecture” unless exact cited
passages and the implementation correspondence have both been reviewed.

## 3. Mandatory lineage and completeness

Every structural or higher claim must resolve this chain with stable IDs or
content digests:

```text
motivating Decision Episodes and mature outcomes
  → candidate policy delta
  → independent evaluation
  → promotion decision and immutable version identity
  → later eligible Decision Episode
  → explicit citation / influence record
  → observed outcome or sealed replay outcome
```

The lineage is incomplete if the candidate lacks a named evaluator, an
independent promotion decision, a version identity, a later eligible episode,
or an explicit influence record. A recommendation may cite several learnings;
record each one. A qualified learning that was eligible but not cited is also
evidence and must remain visible.

An effectiveness dataset additionally carries the full candidate trajectory:

- accepted, rejected, expired, and rolled-back candidates;
- regressions and recovery evidence;
- eligible-but-uncited learnings;
- episodes excluded from comparability, with the exclusion reason; and
- unresolved, censored, or late outcomes, without converting them to success.

Selecting only successful promotions or cited decisions invalidates an
effectiveness claim. Current Decision Episode and Improvement Episode contracts
preserve much of the positive lineage; a replay that lacks a complete trajectory
must say so and cannot claim decision effectiveness from the partial view.

## 4. Paired decision-effectiveness protocol

The policy-value benchmark evaluates a fixed promoted policy. It must predeclare
and verify all of the following:

- identical decision-case information and tool access in both arms;
- matched model identity, token, latency, and monetary budgets;
- qualified learning exposed only to the treatment arm;
- held-out or temporally fresh evaluation cases;
- evaluator isolation from treatment identity;
- the counterfactual method, scorecard definitions, and failure thresholds
  before outcome inspection;
- leakage checks across motivating, qualification, and evaluation episodes; and
- repeated observations with an uncertainty interval or another declared
  uncertainty method.

The business scorecard reports separate values rather than prematurely hiding a
safety regression inside a composite:

- realized value and realized regret against the best available decision;
- recommendation regret before human rescue;
- human override rate and override correctness;
- decision latency and model/tool/operating cost;
- evidence accuracy and citation validity;
- policy or safety violations; and
- rollback and regression rate.

A citation proves reuse. It does **not** prove causal improvement. The paired
comparison, evaluator isolation, and outcome evidence are the causal-evidence
requirements.

## 5. Separate benchmark tracks

### Policy-value benchmark

Question: did a governed, promoted policy improve later decisions?

The policy stays fixed during assessment. It is compared against the no-learning
or predecessor-policy arm under the protocol in section 4. Its successful result
can earn a decision-effective claim only for the named decision family and
evaluation conditions.

### Learner-value benchmark

Question: did a revised learning mechanism produce better policies than its
predecessor?

The treatment is the learning mechanism itself—not a learned policy. Compare the
predecessor and successor mechanisms from equivalent initial state and evidence,
under matched total diagnosis, generation, evaluation, review, and operating
budgets. Evaluate the policies they generate on fresh cases with a protected
evaluator. Record both mechanisms, all candidate trajectories, and the change
that made the successor a successor.

Only this second track can support a recursive-self-improvement claim. A better
policy from an unchanged learner is policy learning, not learner improvement.

## 6. Enforceable artifact boundary

The [pilot preflight](../../scripts/company_os_decision_learning_pilot.py) is the
forward-looking gate for a policy-value study. It requires the three phases
`baseline_capture → shadow_comparison → controlled_rollout`, qualification
lineage, predeclared metrics, separate rollout authority, and paired-comparison
integrity controls. Its output is explicitly
`predeclared_protocol_not_customer_outcome_evidence`.

The [replay adapter](../../scripts/company_os_decision_learning_replay.py) binds a
customer-pilot replay to the SHA-256 digest of the approved protocol and refuses
a missing, draft, or changed protocol. Its permitted evidence class is still
`customer_pilot_outcome_evidence_pending_independent_review`; it cannot self-
award decision-effectiveness or business-effectiveness.

Every artifact that communicates a result should include:

```json
{
  "claim_contract": "hsm.company_os.decision_learning_claim_contract.v1",
  "earned_claim_level": "structural | decision-effective | business-effective | none",
  "evidence_class": "...",
  "scope": "named decision family and evaluation conditions",
  "lineage_completeness": "complete | partial | unavailable",
  "prohibited_claims": ["..."]
}
```

No producing script may raise its own result beyond **structural**. An
independent reviewer must assess the full protocol, trajectory, outcomes, and
claim scope before a decision-effective or business-effective label is issued.
