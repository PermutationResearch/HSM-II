# Proposed logistics procedure

```company-os-policy
{
  "id": "log-temperature-proposed",
  "subject": "shipment.cold_chain",
  "effect": { "type": "set_range", "property": "temperature_celsius", "min": 9, "max": 12 },
  "when": { "cargo": ["biologic"] },
  "statement": "Keep biologic cargo between 9°C and 12°C."
}
```

```company-os-policy
{
  "id": "log-release-hold",
  "subject": "shipment.release",
  "effect": { "type": "forbid_action", "action": "release_shipment" },
  "when": { "customs": ["cleared"], "documents": ["complete"] },
  "statement": "Do not release a cleared shipment until compliance performs a second review."
}
```

```company-os-policy
{
  "id": "log-emergency-reroute",
  "subject": "shipment.routing",
  "effect": { "type": "require_action", "action": "reroute_shipment" },
  "when": { "cargo": ["hazardous"], "emergency": ["declared"] },
  "overrides": ["log-reroute-ban"],
  "statement": "Reroute hazardous cargo when emergency command declares the approved alternate route."
}
```

```company-os-policy
{
  "id": "log-inspection-proposed",
  "subject": "shipment.handoff",
  "effect": { "type": "require_action", "action": "inspect_seal" },
  "when": { "handoff": ["carrier"] },
  "statement": "Inspect the container seal at every carrier handoff."
}
```
