# Proposed financial-services procedure

```company-os-policy
{
  "id": "fin-refund-hold",
  "subject": "payment.refund",
  "effect": { "type": "forbid_action", "action": "issue_refund" },
  "when": { "risk": ["low"], "status": ["approved"] },
  "statement": "Do not issue any refund until a second reviewer approves it."
}
```

```company-os-policy
{
  "id": "fin-retention-proposed",
  "subject": "transaction.retention",
  "effect": { "type": "set_range", "property": "retention_months", "min": 12, "max": 24 },
  "when": { "record": ["regulated_transaction"] },
  "statement": "Retain regulated transaction records for 12 to 24 months."
}
```

```company-os-policy
{
  "id": "fin-sanctions-clear",
  "subject": "payment.release",
  "effect": { "type": "require_action", "action": "release_payment" },
  "when": { "sanctions_match": ["false"] },
  "statement": "Release an otherwise approved payment when sanctions screening is clear."
}
```

```company-os-policy
{
  "id": "fin-audit-proposed",
  "subject": "payment.audit",
  "effect": { "type": "require_action", "action": "retain_decision_log" },
  "when": { "decision": ["automated"] },
  "statement": "Retain the decision log for every automated payment decision."
}
```
