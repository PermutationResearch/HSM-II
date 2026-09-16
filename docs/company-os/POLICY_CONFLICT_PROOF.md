# Structured Markdown policy-conflict proof

Status: an offline synthetic proof harness exists for automatic conflict detection between two Markdown procedures. It detects contradictions in explicit `company-os-policy` JSON clauses, preserves exact Markdown citations, scores results against independent gold labels, and emits inert draft control proposals.

This is not proof of arbitrary natural-language policy understanding. It does not submit, approve, publish, revoke, or execute a handbook revision. PostgreSQL Company OS remains the authority for the existing handbook proposal, human decision, and publication path.

## Run the reference proof

```bash
node scripts/company-os-policy-conflict-proof.mjs --strict
```

The default command prints a Markdown report. Optional machine-readable and review artifacts can be written with:

```bash
node scripts/company-os-policy-conflict-proof.mjs \
  --strict \
  --json runs/policy-conflict-proof/report.json \
  --markdown runs/policy-conflict-proof/report.md
```

The checked-in pack is `fixtures/company-os-policy-conflict-proof/manifest.v1.json`. It covers healthcare, logistics, and financial services. The decision rule requires:

- Precision of at least 0.90.
- Recall of 1.00.
- Critical-conflict recall of 1.00.
- No detected pair that the gold pack explicitly protects as compatible or resolved.
- All three required verticals.

Strict mode exits nonzero when the report fails that rule. Malformed clauses, duplicate rule identities, unsupported effects, invalid conditions, missing cases, and malformed manifests fail closed rather than becoming uncertain passes.

## Markdown clause contract

Human explanation remains ordinary Markdown. Machine-checkable policy is embedded in a fenced JSON block:

````markdown
Notify affected customers after a confirmed high-severity incident.

```company-os-policy
{
  "id": "notify-confirmed-incident",
  "subject": "incident.disclosure",
  "effect": { "type": "require_action", "action": "notify_customer" },
  "when": { "severity": ["high"], "status": ["confirmed"] },
  "statement": "Notify affected customers after a confirmed high-severity incident."
}
```
````

The current proof engine supports two contradiction families:

1. The same action is both required and forbidden under overlapping conditions.
2. The same property is assigned disjoint required numeric ranges under overlapping conditions.

Conditions are explicit finite string sets. A missing condition key behaves as a wildcard; a shared key with disjoint values makes the two rules non-overlapping. A contradictory overlap is suppressed only when one clause explicitly names the other clause in `overrides`.

Every clause must have a unique stable `id`, a shared `subject`, a typed `effect`, explicit conditions, and a human-readable `statement`. Unknown fields are rejected so prose cannot smuggle authority or unreviewed semantics into the machine contract.

## Evidence model

Each report contains:

- Exact SHA-256 identities for the analyzer, gold manifest, and six Markdown procedures.
- Expected, detected, missed, unexpected, and protected conflict pairs by vertical.
- Precision, recall, and critical-recall calculations.
- Exact source paths and line spans for every detected conflict.
- Draft control proposals bound to analyzer, manifest, and procedure digests.

The gold manifest is independent test data. A reference-pack pass proves only that this deterministic engine matches those checked-in structured cases. It does not prove legal correctness, general semantic understanding, current customer value, or performance on unseen company procedures.

## Authority-preserving workflow

The intended governed loop is:

1. Read two candidate procedure revisions without changing either one.
2. Detect structured contradictions and create evidence-bound draft control proposals.
3. Require a human owner to reconcile the cited clauses and author the exact proposed handbook bytes.
4. Submit those bytes through the existing authenticated handbook proposal route.
5. Record an independent human decision bound to the exact proposal digest.
6. Publish only through the existing PostgreSQL revision function and stale-base checks.
7. Re-run conflict analysis and execution qualification against the new immutable revision.

The analyzer owns steps 1 and 2 only. Approval is not activation, and a draft control proposal is not authority.

## Next qualification

Before this capability can move beyond `proposed`:

1. Expand the gold corpus with domain-expert labels, compatible overlaps, exceptions, malformed clauses, and adversarial phrasing.
2. Add a customer-native review surface that presents exact citations without allowing the client to mint authority.
3. Bind one approved resolution through proposal, human decision, publication, task execution, receipt, and recovery.
4. Run blinded procedures from real design partners in at least three verticals.
5. Measure policy-review time, false alarms, high-risk false negatives, operator completion, and corrected outcomes separately.

Natural-language extraction, policy impact analysis, automatic publication, and executable permission compilation remain separate future capabilities.
