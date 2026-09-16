# Financial-services refund and retention procedure

```company-os-policy
{
  "id": "fin-refund-current",
  "subject": "payment.refund",
  "effect": { "type": "require_action", "action": "issue_refund" },
  "when": { "risk": ["low"], "status": ["approved"] },
  "statement": "Issue an approved low-risk refund without an additional hold."
}
```

```company-os-policy
{
  "id": "fin-retention-current",
  "subject": "transaction.retention",
  "effect": { "type": "set_range", "property": "retention_months", "min": 84, "max": 96 },
  "when": { "record": ["regulated_transaction"] },
  "statement": "Retain regulated transaction records for 84 to 96 months."
}
```

```company-os-policy
{
  "id": "fin-sanctions-ban",
  "subject": "payment.release",
  "effect": { "type": "forbid_action", "action": "release_payment" },
  "when": { "sanctions_match": ["true"] },
  "statement": "Do not release a payment with a sanctions match."
}
```

```company-os-policy
{
  "id": "fin-audit-current",
  "subject": "payment.audit",
  "effect": { "type": "require_action", "action": "retain_decision_log" },
  "when": { "decision": ["automated"] },
  "statement": "Retain the decision log for every automated payment decision."
}
```
