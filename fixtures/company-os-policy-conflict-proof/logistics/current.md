# Logistics cold-chain and release procedure

```company-os-policy
{
  "id": "log-temperature-current",
  "subject": "shipment.cold_chain",
  "effect": { "type": "set_range", "property": "temperature_celsius", "min": 2, "max": 8 },
  "when": { "cargo": ["biologic"], "state": ["in_transit"] },
  "statement": "Keep biologic cargo between 2°C and 8°C in transit."
}
```

```company-os-policy
{
  "id": "log-release-current",
  "subject": "shipment.release",
  "effect": { "type": "require_action", "action": "release_shipment" },
  "when": { "customs": ["cleared"], "documents": ["complete"] },
  "statement": "Release a shipment when customs clearance and documents are complete."
}
```

```company-os-policy
{
  "id": "log-reroute-ban",
  "subject": "shipment.routing",
  "effect": { "type": "forbid_action", "action": "reroute_shipment" },
  "when": { "cargo": ["hazardous"] },
  "statement": "Do not reroute hazardous cargo."
}
```

```company-os-policy
{
  "id": "log-inspection-current",
  "subject": "shipment.handoff",
  "effect": { "type": "require_action", "action": "inspect_seal" },
  "when": { "handoff": ["carrier"] },
  "statement": "Inspect the container seal at every carrier handoff."
}
```
