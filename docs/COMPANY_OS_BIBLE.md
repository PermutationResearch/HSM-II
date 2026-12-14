# Company OS Bible

Review draft · 2026-12-13 · HSM-II source baseline `be61c90ac`

## The promise

A company should be able to operate its AI stack from compute to field work. It chooses where data goes, defines what its business records mean, trains or fine-tunes open-weight models on approved examples and rules, and decides which model may act through which tools. It retains its data, business logic, model artifacts and authority when it changes providers.

An operator should be able to open a work order and answer **Why did we dispatch someone, who authorized it, which records and rules did we use, and what actually happened?** A successor should be able to answer those questions after the rules, model and staff have changed. Judge improvements by accepted work, operator time, cost, rework and risk. See the [value proposition](company-os/COMPANY_OS_VALUE_PROPOSITION.md) and [world model](company-os/world-model-and-intelligence.md).

## The operator loop

The following is the acceptance test for a complete workflow. The implementation evidence below covers only parts of it.

1. **Ingest company data.** Select the company and acting principal. Bring in a service request and its source record. Keep the source reference, snapshot, permitted purposes and lineage. Demonstrate which rows a second principal cannot see. Reading a record for dispatch does not grant permission to train on it.
2. **Build the business ontology.** Identify the customer, request, maintenance window, responsible person and work order. Map their relationships to source records. Have the operator review a rule with examples, such as how a scheduled window affects classification. Preserve the exact definition and state used.
3. **Train or evaluate.** Select approved examples and rule versions. Separate training cases from held-out cases. Compare the candidate with the baseline on the same held-out work. Record failures and the model actually used. An evaluation-only run leaves weights unchanged. A release needs evidence for the exact artifact, a human decision and a rollback path.
4. **Decide and act.** For a new request, record the choice between dispatch and deferral, the recommendation, supporting facts, constraints and expected outcome. Enforce policy on the exact proposed action and destination. Obtain any required approval, dispatch through the governed connector and reconcile an uncertain response before retrying.
5. **Verify in the field.** Match the contractor's work-order ID to the authorized action. Order acceptance proves dispatch only. For a repair, retain the completion check and the operator's assessment. Link corrections to the original decision and review them before reuse.

## Ontology and vocabulary

| Term                                                 | Meaning and relationship                                                                                                                                                                 |
| ---------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Company, principal, delegation                       | `company_id` identifies the tenant. A principal is the verified actor. Delegation limits what the actor may do. A job title or selected company alone grants no access.                  |
| Company Passport, Enterprise Context, Schema Catalog | Passport commissions the company and initial work. Enterprise Context records source snapshots, mappings, metrics and data-use policies. Schema Catalog exposes governed discovery.      |
| Living World                                         | Company-specific, versioned definitions with examples and state. An agent can propose a rule. A human accepts it. A rule can classify work without permission to dispatch it.            |
| Customer request, task, run, DRI                     | A request preserves the original signal. Promotion links it to a task, the unit of work. A run is an execution attempt. The directly responsible individual (DRI) owns the outcome.      |
| Decision Episode                                     | The record of a choice, alternatives, policy, context, intervention and observations. One task may involve several decisions. An episode can span tasks.                                 |
| Approval, receipt, field outcome                     | Approval authorizes a particular proposal. A receipt records what the issuing system observed. The destination or a retained field check supplies evidence of the business result.       |
| Curation, dataset, checkpoint, release               | Reviewed cases and pinned rules form a dataset. A checkpoint identifies trained artifacts. A release binds the candidate to evaluation evidence and a history of activation or rollback. |

Keep original evidence retrievable under the company's access and retention rules. A digest checks identity but cannot recover a missing record. Preserve later corrections separately so the original decision remains explainable. See [knowledge representation](company-os/knowledge-representation.md), [Living World](company-os/LIVING_WORLD.md) and the [Decision Episode contract](company-os/DECISION_EPISODE_CONTRACT.md).

## Architecture and decisions

- **One control plane.** The [canonical product path](company-os/CANONICAL_PRODUCT_PATH.md) uses the Rust `hsm_console` API on `127.0.0.1:3847` and the company-scoped PostgreSQL ledger. Company OS owns work, governance and receipts. External systems retain authority over their own effects. Extend the ledger through governed APIs. Keep a single task record across intake, execution and review.
- **One turn runtime.** AgentChat dispatches work through the worker and the shared turn runtime. Carry the [verified principal](company-os/AGENTS_UNDER_GOVERNANCE_PRINCIPAL_THREADING.md) through tool dispatch. Enforce data access, delegation, budgets and [approvals](company-os/APPROVALS_AND_RECEIPTS.md) at the relevant operation. A model recommendation cannot authorize itself.
- **Customer and admin surfaces.** [ADR 0004](adr/0004-zeron-desktop-is-canonical.md) selects Zeron for Company OS Desktop. The Company Console at `127.0.0.1:3050` is the internal web surface. The [CLI](company-os/CLI_REFERENCE.md) is another client. Use the same authority checks across clients.
- **Compute and model choice.** Keep [model adoption and actual execution](company-os/MODEL_GOVERNANCE.md) distinct. Preserve the connected host's model in companion mode. Verify the effective provider, artifact and data boundary for each deployment. A local control plane alone cannot establish where inference ran.
- **Improvement requires review.** An observed outcome can inform an [evaluation pack](company-os/eval-pack-and-scoring-contract.md) or an [Improvement Episode](company-os/IMPROVEMENT_EPISODE_CONTRACT.md). Keep policy changes, skill promotion and weight updates distinct. Each needs its own evidence and authority.

## What the repository supports

This is a source review. No live deployment or customer result is certified here. The [product path review](company-os/PRODUCT_PATH_FLYWHEEL_REVIEW.md) describes an earlier export and dry-run boundary. The current source goes further.

| Evidence in this revision                                                                                                                                                                                                                                                                                                                                  | Limit of the evidence                                                                                                                                                                                      |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [Enterprise Context](../src/company_os/enterprise_context.rs) records lineage and policy. The [dataset manifest](../src/company_os/training_datasets/model.rs) pins selected Living World rules, curated cases and separate `train` and `held_out` shards.                                                                                                 | A digest of selected rules covers those rules only. A complete versioned ontology across onboarding, training and field execution remains to be demonstrated.                                              |
| The [self-improvement routes](../src/company_os/http_api/families.rs) expose [dataset review and export](../src/company_os/training_datasets.rs) and [release proposal, activation, inference and rollback](../src/company_os/model_releases.rs) under `/api/company/companies/{company_id}/model-training`.                                               | Availability depends on the build and runtime. Model selection elsewhere does not establish that a particular run used this release.                                                                       |
| The [local proof](../scripts/company-brain-proof.sh) can fine-tune Qwen2 LoRA adapters with MLX. The [release gate](EVAL_AND_META_HARNESS.md) requires at least two held-out cases, at least 5% lower token-weighted loss and no individual loss increase for a new candidate.                                                                             | The proof uses two training and two held-out classification cases. `--contracts` omits actual adapter training. Passing the loss gate says little about dispatch quality on representative work.           |
| The [maintenance workflow](../src/company_os/training_datasets/brain_proof.rs) records decisions and dispatches to a [loopback contractor](../src/company_os/training_datasets/brain_proof/dispatch_tests.rs) before training. The [release test](../src/company_os/model_releases/brain_proof.rs) checks generated answers after activation and rollback. | The later checkpoint did not choose the earlier dispatch. The missing proof is a fresh request carried from that checkpoint through authorized execution to an independently checked field outcome.        |
| [Customer intake](company-os/CUSTOMER_INTAKE_WORK_ITEMS.md) links an attestation to the current task version, terminal receipt and evidence. Reopening clears the current projection.                                                                                                                                                                      | The [reopening pilot](company-os/evidence/runs/customer_field_outcome_reopen_pilot_20261211.json) used synthetic records in isolated staging. It establishes no trained checkpoint or customer deployment. |

## Operator controls and delivery

The requested admin surface must show live state and let an authorized operator change policy, model choice, thresholds and row visibility by principal without editing code. Use the Console or a proposed `companyos debug` command. Show the effective values after a change, verify both allowed and denied access, and link the change to its receipt. A unified surface covering all four controls remains a requirement.

Before building, restate the request in platform engineering terms, identify the gap and assumptions, and wait for confirmation. Work locally with one agent. Only when direction is unclear, compare three to five disposable prototypes and their tradeoffs. Parallel agents are reserved for that case.

Use one `fix/<short-name>` branch per slice. Keep dependencies justified, remove dead code and avoid duplication. Run the repository checks, verify the active GitHub account against the repository, and open an unmerged PR without co-author trailers. Never push to main. Do not use sudo or restart services without approval. Leave `~/.ssh`, `~/.kani` and `/Volumes` untouched.

For a working slice, run the CLI, exercise the relevant API on 3847 and inspect the Console on 3050. Record what changed, the exact checks and results, any simulated or missing steps, and the proposed next slice. Stop for review.

## Corrections

Keep one rule per line. Append each new operator correction here and capture repeatable procedures in a skill.

- Prove the operator's complete work loop before spending time on dashboards or styling.
- Use the existing Company OS vocabulary for concepts the product already names.
- Match a supplied reference exactly and report any remaining gap with its specific blocker.
- Treat annotated screenshots and recordings as bug reports and trace each issue to the responsible component.
- Label fixtures, dry runs, evaluation-only runs and real training accurately.
- Verify the effective model and policy on the actual run before claiming they took effect.
- Preserve the distinction between a completed task, a recorded action and a verified field result.
