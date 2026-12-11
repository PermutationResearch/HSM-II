# Company OS Value Proposition

## Canonical positioning

**Company OS is built to let a business own and operate its AI stack from
compute to frontline work.** The goal is for the company to train or fine-tune
open-weight models on infrastructure it controls using its own business
ontology and data it authorizes for training. The ontology defines the
entities, relationships, rules, and responsibilities that structure the
business. The company retains control of its data, operating logic, model
artifacts, and business decisions.

Company OS applies company rules through governed data access, tools,
workflows, and approvals. Operators can trace recorded decisions to their
inputs, authority, and outcomes and use reviewed evidence to improve future
work. The [canonical product path](CANONICAL_PRODUCT_PATH.md#customer-controlled-ai-stack)
describes the current capabilities and what remains to prove.

## Governed delegation today

Company OS helps businesses delegate work to AI agents while keeping control of
who can authorize an action, where it runs, what data it can disclose, and how
its result can be verified. The operating goal is more accepted work per dollar
with quality, safety, and accountability held to an explicit standard.

## Four pillars of governed delegation

| Pillar                                          | Role                                                                                                                                                                                                                                          | Evidence and current limits                                                                                                                                                                                                                                                                                                                                                                     |
| ----------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Company OS — authority and evidence**         | Record a structured proposal with the action, relevant inputs, destination, and risk. For an action requiring review, enforce the policy-designated human approval against the exact proposal and retain the outcome and evidence references. | The [approval and receipt guide](APPROVALS_AND_RECEIPTS.md) explains how to inspect approvals and reconcile recorded outcomes with evidence. Verify coverage and independent signatures separately for each system that participates in the workflow.                                                                                                                                           |
| **Hearth — isolated execution and recovery**    | Run agent code and tools in a dedicated Firecracker microVM for the customer, with persistent ZFS storage and a journal for governed tool calls. Restore the machine's state from a known checkpoint where supported.                         | Hearth documents persistent machines and ZFS images and clones as prototype capabilities. Prove tenant isolation and restore on the deployed configuration. For an uncertain external effect, reconcile with the destination before retrying. Reversing an external effect requires a separate compensating action where available.                                                             |
| **Sentinel — data boundary**                    | Enforce customer-specific access, allowed destinations, data minimization and redaction, and usage limits at the gateway. A dedicated customer deployment is the target for customers who require it.                                         | [Sentinel](https://github.com/PermutationResearch/sentinel) documents per-client proxy policies and signed gateway verdicts. Prove the worker's network boundary, effective policy, transmitted fields, and provider retention for the deployment being offered. A verdict covers the traffic Sentinel sees.                                                                                    |
| **agent-me — improvement from reviewed traces** | Select permitted traces of real work, redact sensitive data, and use human corrections to build evaluation cases and propose changes to the prompts, tools, or rules around the agent.                                                        | Local trace review, selected export, and optimization are documented in agent-me. Company OS defines [evaluation packs and scoring](eval-pack-and-scoring-contract.md) and [governed trace-to-skill promotion](trace-to-skill-promotion-contract.md). Verify the handoff, held-out results, and approval before activating a change. Private fine-tuning remains an optional future capability. |

Use the [Velora pilot](GESTION_VELORA_LIGHTHOUSE.md#four-pillar-validation) to
show the sequence on one business workflow, with the status and evidence for
each control. The [sales proof pack](AGENTCHAT_SALES_PROOF_PACK.md) explains
what to show a buyer and which capabilities still need qualification.

## Interpretation

Adoption and engagement describe whether AI becomes part of a company's
operating rhythm. Tokens, requests, turns, tool calls, and human review are
measurable cost drivers. Model selection, prompt caching, governed code mode,
shared company context, and managed workforce agents can improve throughput.
Measure accepted work, human supervision, and total cost against the existing
process and a capable agent baseline.

In Company OS terms, this leverage is expressed through the company world
model, workforce agents, shared memory and context, governed tools and code
execution, workflow telemetry, quality packs, Pareto comparisons, and
promotion gates.
