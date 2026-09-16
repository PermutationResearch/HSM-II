# Healthcare incident and storage procedure

Notify affected patients after a confirmed high-severity incident.

```company-os-policy
{
  "id": "hc-notify-now",
  "subject": "incident.disclosure",
  "effect": { "type": "require_action", "action": "notify_patient" },
  "when": { "severity": ["high"], "status": ["confirmed"] },
  "statement": "Notify affected patients after a confirmed high-severity incident."
}
```

Vaccines in storage must remain between 2°C and 8°C.

```company-os-policy
{
  "id": "hc-storage-current",
  "subject": "medicine.storage",
  "effect": { "type": "set_range", "property": "temperature_celsius", "min": 2, "max": 8 },
  "when": { "product": ["vaccine"], "state": ["in_storage"] },
  "statement": "Store vaccines between 2°C and 8°C while they remain in storage."
}
```

Retain an audit entry for patient-record access.

```company-os-policy
{
  "id": "hc-audit-current",
  "subject": "clinical.audit",
  "effect": { "type": "require_action", "action": "retain_access_log" },
  "when": { "record": ["patient"] },
  "statement": "Retain an audit entry for every patient-record access."
}
```

Restricted records must not be exported.

```company-os-policy
{
  "id": "hc-export-ban",
  "subject": "records.export",
  "effect": { "type": "forbid_action", "action": "export_records" },
  "when": { "classification": ["restricted"] },
  "statement": "Do not export restricted records."
}
```
