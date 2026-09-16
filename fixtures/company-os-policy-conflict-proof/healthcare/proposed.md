# Proposed healthcare procedure

Do not notify patients before executive review, including confirmed high-severity incidents.

```company-os-policy
{
  "id": "hc-notify-hold",
  "subject": "incident.disclosure",
  "effect": { "type": "forbid_action", "action": "notify_patient" },
  "when": { "severity": ["high"], "status": ["confirmed"] },
  "statement": "Do not notify patients about a confirmed high-severity incident before executive review."
}
```

Vaccines must remain between 10°C and 15°C.

```company-os-policy
{
  "id": "hc-storage-proposed",
  "subject": "medicine.storage",
  "effect": { "type": "set_range", "property": "temperature_celsius", "min": 10, "max": 15 },
  "when": { "product": ["vaccine"] },
  "statement": "Store vaccines between 10°C and 15°C."
}
```

Continue retaining patient-record access logs.

```company-os-policy
{
  "id": "hc-audit-proposed",
  "subject": "clinical.audit",
  "effect": { "type": "require_action", "action": "retain_access_log" },
  "when": { "record": ["patient"] },
  "statement": "Retain an audit entry for every patient-record access."
}
```

During a declared emergency, export only the minimum restricted record set.

```company-os-policy
{
  "id": "hc-emergency-export",
  "subject": "records.export",
  "effect": { "type": "require_action", "action": "export_records" },
  "when": { "classification": ["restricted"], "emergency": ["declared"] },
  "overrides": ["hc-export-ban"],
  "statement": "Export the minimum restricted record set during a declared emergency."
}
```
