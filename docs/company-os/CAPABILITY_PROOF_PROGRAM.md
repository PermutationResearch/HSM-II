# Company OS capability proof program

Company OS needs to distinguish what is implemented, what is customer-ready, what has executable evidence, and what is only a product hypothesis. The capability proof ledger is the generated presentation and validation layer for that distinction. It does not create a new operational authority.

## Public command

```bash
node scripts/company-os-capability-proof.mjs
```

The default command prints buyer-readable Markdown without changing the workspace. It can also create machine-readable and presentation artifacts:

```bash
node scripts/company-os-capability-proof.mjs \
  --json runs/capability-proof/report.json \
  --markdown runs/capability-proof/report.md
```

Use `--strict` as a fail-closed release check:

```bash
node scripts/company-os-capability-proof.mjs --strict
```

Strict mode exits nonzero until every release-baseline capability is declared `release-supported`, has a complete authority-to-native projection, and carries declared release evidence. The report still does not treat a path, test name, or local declaration as proof that a check ran or passed.

## Authority boundary

The report is derived from these existing sources:

- `docs/company-os/supported-capabilities.json` owns the canonical capability inventory and release posture.
- `docs/company-os/PRODUCT_SPINE.json` owns the canonical product path.
- `docs/company-os/REALITY_PROOF_INVENTORY.json` owns known gaps in contact with real external systems.
- `config/company-os-maturity-gates.v1.json` owns release maturity definitions.
- `config/company-os-approval-projection-inventory.v1.json` owns authority, projection, native-destination, test-contract, and blocker coverage for release-baseline capabilities.
- `config/company-os-capability-proof-audiences.v1.json` owns only audience explanations, proposed scenarios, cross-vertical examples, and proof requirements.

Every source receives a SHA-256 identity in the generated report. Missing, malformed, duplicate, or unmapped capability records fail closed.

## Evidence ladder

| Level | What may be claimed | What may not be claimed |
| --- | --- | --- |
| Proposed | A valuable scenario and a falsifiable proof plan exist. | The capability exists in the product. |
| Declared | A canonical inventory names the capability and its intended surface. | The implementation works or is customer-ready. |
| Artifact-backed | Authority, projection, native, or test paths are named. | Those paths are complete, executed, or passing. |
| Executably evidenced | A subject-bound run records commands, outcomes, artifacts, and provenance. | The result applies to another revision, environment, tenant, or vertical. |
| Release-supported | The complete release subject passes current signed gates and recovery checks. | General customer value or ROI without field evidence. |
| Customer-validated | A real operator achieves the defined business outcome under the intended conditions. | Universal value outside the measured cohort and conditions. |

Integrity and outcome quality stay separate. Correct execution settlement can prove what happened without proving that the result was accurate, useful, safe, or economically valuable.

## Cross-vertical proof matrix

The proposed scenarios must not be validated only in property management. Use the same governing contract in materially different environments so a passing result demonstrates a reusable Company OS capability rather than a bespoke workflow.

| Proof family | Initial verticals | Minimum decision evidence |
| --- | --- | --- |
| Policy conflict detection | Healthcare, logistics, financial services | Labeled positive, negative, exception, and adversarial cases; measured precision and recall; expert review of high-risk false negatives. |
| Policy impact analysis | Manufacturing, SaaS, retail | Independently enumerated affected and unaffected workflows; completeness threshold; false-positive budget; reviewed impact receipt. |
| Procedure freshness | Pharmaceuticals, hospitality, cybersecurity | Clock-controlled expiration cases; ownership and escalation; evidence that reminders cannot self-publish. |
| Incident command | Healthcare, hazardous-material logistics, fintech | Timed exercises; duplicate and conflicting command refusal; authority checks; durable timeline; recovery and post-incident evidence. |
| Vendor SLA | Construction, ecommerce fulfillment, IT services | Versioned contract terms; disputed and missing evidence; backtesting against adjudicated periods; explainable score sensitivity. |
| Customer appeals | Insurance, marketplaces, telecommunications | Secret and tenant-boundary red teaming; end-to-end correction, denial, timeout, escalation, and immutable appeal outcomes. |
| ROI recommendations | Banking, healthcare administration, manufacturing | Department-specific outcome definitions; full cost attribution; uncertainty; prospective evidence that value is not shifted elsewhere. |
| Handbook merger | Healthcare acquisition, international SaaS, manufacturing acquisition | Known equivalence and conflict sets; lineage; unresolved-conflict refusal; staged cutover and rollback. |
| Policy compiler | Procurement, healthcare access, financial controls | Typed deny-by-default IR; ambiguity refusal; equivalence and adversarial suites; shadow mode; no permission widening. |

The first synthetic implementation is the structured Markdown policy-conflict proof in `POLICY_CONFLICT_PROOF.md`. It uses exact machine-checkable clauses, three vertical packs, gold conflict labels, protected non-conflicts, exact citations, and inert control proposals. It remains synthetic evidence and does not change the `proposed` product status.

## Business-panel read

### Observed

- The canonical inventory currently contains 16 capabilities: 12 `must-port`, two `preview`, and two `developer-only`.
- The current approval projection inventory reports seven `partial` and five `missing` release-baseline capabilities; none is `complete`.
- The canonical capability inventory currently carries no declared evidence references for its 16 capabilities.
- The reality proof inventory records four external-contact gaps. Its dates and review state must be interpreted from that source rather than assumed current.

### Inferred

- **Drucker:** the valuable product is not “an AI that can do many things”; it is a management system that makes responsibility, evidence, and recovery operational.
- **Christensen:** the strongest job is replacing the manual work of proving which policy, person, model, and action produced an outcome.
- **Porter:** the defensible position is the governed integration execution and evidence layer across tools and models, not model access itself.
- **Taleb:** fail-closed uncertainty, bounded authority, and recovery reduce ruin risk from duplicated or untraceable external actions.
- **Meadows:** the highest-leverage loop is incident or outcome evidence becoming an inert control proposal, then independently verified before adoption.

### Unknown

- Whether nontechnical operators can complete the full lifecycle without expert assistance.
- Whether the current workflows improve customer outcomes or economics in a real company.
- Which vertical has the shortest sales cycle and highest willingness to pay for auditable operations.
- Whether cross-vertical policy analysis reaches acceptable false-negative rates.

## Next execution sequence

1. Close the 12 release-baseline projection gaps and move each capability only when complete executable evidence exists.
2. Bind the generated report to signed maturity evidence for one immutable release subject.
3. Run the four currently recorded external-contact proofs and update the reality inventory from direct evidence.
4. Select three design partners in different verticals and execute the same governed proof-task protocol.
5. Measure user completion, recovery success, outcome quality, time saved, cost per verified outcome, and trust defects separately.
6. Admit only the proposed capability that passes its cross-vertical decision rule; leave the others labeled `proposed`.

The immediate commercial milestone is not “prove every imaginable feature.” It is to prove one repeatable loop:

> approved company context → governed work → honest outcome → durable evidence → safe recovery → measurable business value

That loop is the foundation on which conflict detection, incident command, vendor governance, appeals, ROI analysis, mergers, and executable policy can be tested without turning hypotheses into claims.
