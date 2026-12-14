# Company OS Bible

## Next slice

Prove that the activated company-trained checkpoint informed a new maintenance dispatch and that the repair was independently verified. Deliver the following sub-slices in separate PRs. Stop for review after each one.

1. **Prove the input and model.** A previously unseen request must be absent from both `train` and `held_out` for the active release. Check both shards for the same source case or matching prompt and conditions. Retain the comparison with the dataset digest. A new request ID alone is insufficient. Record the `release_id` and `checkpoint_digest` returned by inference.
2. **Authorize and dispatch.** Record how that inference and the applicable rule version informed the choice between dispatch and deferral. Bind the authorized person's approval to the exact action and destination. Execute through the governed connector and retain the receipt and contractor work-order ID.
3. **Verify the repair.** Match the work order to a completion record from the contractor's system or a retained field check by a human verifier. Neither the model's own assessment nor an order acknowledgment proves completion.

**Pass criterion.** Starting with the request ID, another operator can follow linked IDs in the company ledger through the model release, Decision Episode, approval, execution receipt and field outcome. They can retrieve the shard comparison, authorized inputs, rule version, recorded inference and independent completion evidence for that same order. A missing link or a mismatched order fails the proof.

## The promise

A company should control its AI stack from compute to field work. It decides which data may train open-weight models, defines its business ontology, owns the resulting artifacts and controls how decisions are made and applied.

**Why did we dispatch someone, who authorized it, which records and rules did we use, and what actually happened?** The answer must remain available after staff, models and rules change.

## Not yet true

- No verified customer deployment of the complete workflow.
- No demonstrated end-to-end ontology version linking onboarding, training and field execution.
- No single admin console for policy, model choice, thresholds and row visibility by principal.
- No demonstrated improvement in dispatch quality on representative company requests.

## The operator loop

1. Ingest a source record under the correct company and principal. Preserve lineage and permitted uses. Read access alone does not authorize training. Check which rows another principal cannot see.
2. Map customers, requests, maintenance windows and work orders. Review classification rules against examples and retain their versions.
3. Train or evaluate on authorized data. Compare candidate and baseline on held-out cases. Record failures, the human release decision and a rollback path.
4. Record alternatives and expected outcomes. Enforce policy before acting. Reconcile uncertain effects with the destination before retrying.
5. Verify the field result. Review corrections before reuse and measure accepted work, human time, cost, rework and risk.

## Ontology and vocabulary

- **Company, principal, delegation.** `company_id` identifies the tenant. A principal is the verified actor. Delegation limits what that actor can do.
- **Company Passport, Enterprise Context, Schema Catalog.** Passport commissions the company. Enterprise Context records snapshots, mappings and data-use policies. Schema Catalog supports governed discovery.
- **Living World.** A human accepts versioned business definitions with examples and state. Classification alone grants no execution authority.
- **Request, task, run, DRI.** A customer request preserves the original signal. A task tracks work. A run records one attempt. The directly responsible individual owns the outcome.
- **Decision Episode.** A choice with alternatives, context, rules and observations. Approval authorizes a proposal. A receipt records what the issuing system observed. A field outcome records the observed business result.
- **Curation, dataset, checkpoint, release.** Curated examples and pinned rules form a dataset. A release links a trained checkpoint to evaluation evidence and its activation or rollback history.

## Architecture and decisions

The [control plane](company-os/CANONICAL_PRODUCT_PATH.md) uses the Rust `hsm_console` API on port 3847 and one company-scoped PostgreSQL ledger. Zeron is the customer desktop. The Company Console on port 3050 serves internal operators. The CLI is another client.

AgentChat carries the verified principal through the shared turn runtime to tool dispatch. Enforce data-use policy, delegation, budgets and approvals at the operation. Verify which provider and artifact actually ran. Local control alone does not establish where inference ran.

Retain the underlying evidence under company access and retention rules. A digest cannot reconstruct a missing record. Keep later corrections distinct from the original decision. Review changes to policy, skills and model weights separately.

## Evidence and limitations

Source review against `main` at `5d532d842` on 2026-12-14. Read linked documents only when the task touches their subject.

| Evidence                                                                                                                                                                                                                           | Limit                                                                                                                                               |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| The [dataset manifest](../src/company_os/training_datasets/model.rs) pins selected rules, cases and shard digests.                                                                                                                 | Only the selected rules are covered.                                                                                                                |
| With `self-improvement` enabled, [release routes](../src/company_os/model_releases.rs) support activation, inference and rollback.                                                                                                 | A configured release alone cannot identify what informed a dispatch.                                                                                |
| The [local Qwen2 LoRA proof](EVAL_AND_META_HARNESS.md) uses two training and two held-out cases. New candidates need at least 5% lower token-weighted loss and no case regression.                                                 | This tiny classification test says little about dispatch quality. `--contracts` skips training.                                                     |
| The [maintenance test](../src/company_os/training_datasets/brain_proof.rs) dispatches to a loopback contractor before training. The [release test](../src/company_os/model_releases/brain_proof.rs) then checks generated answers. | The trained checkpoint could not have informed the earlier dispatch.                                                                                |
| [Customer intake](company-os/CUSTOMER_INTAKE_WORK_ITEMS.md) ties attestation to a task version, terminal receipt and check reference.                                                                                              | The [reopening pilot](company-os/evidence/runs/customer_field_outcome_reopen_pilot_20261211.json) used synthetic staging data without a checkpoint. |

## Corrections

- Put the next proof first, give it a falsifiable pass criterion and stop for review between sub-slices.
- Keep development instructions in the root [AGENTS.md](../AGENTS.md), which [CLAUDE.md](../CLAUDE.md) imports. Session-specific instructions stay in the prompt.
- Keep session reading short and follow references only as needed.
- Pair every proof with its limit and list unverified product claims under “Not yet true”.
- When a PR changes a documented capability, update its evidence, limits, outstanding claims and reviewed revision in that same PR.
- Prove the operator loop before polishing dashboards and reuse the existing Company OS vocabulary.
- Treat supplied references as acceptance criteria and annotated screenshots or recordings as component-specific bug reports.
- Distinguish fixtures, dry runs, evaluation and training. Verify the effective model and policy for the actual run.
- Require linked ledger IDs and independent field evidence before claiming a completed outcome.
