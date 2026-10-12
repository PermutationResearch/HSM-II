# Private memory source inventory

`scripts/company-os-memory-source-inventory.mjs` samples a selected company's canonical artifact, pending-candidate and current-memory reads. It requires an explicitly supplied principal token and uses the existing API authorization checks. It does not grant a source-metadata permission or discover credentials.

Run against an API origin using an authorized operator environment. Supply `HSM_COMPANY_PRINCIPAL_TOKEN` and, when the API requires it, `HSM_COMPANY_API_BEARER_TOKEN` through the environment. Do not put credentials in command arguments or the report.

```sh
node scripts/company-os-memory-source-inventory.mjs \
  --api-url http://127.0.0.1:3000 \
  --company-id SELECTED_COMPANY_UUID \
  --output /absolute/path/fresh-private-inventory.json
```

The output is created exclusively with owner-only permissions. Existing files are refused. Non-loopback plaintext HTTP, redirects, foreign-company records, oversized responses and unbounded row lists are refused. A failed canonical read produces an unavailable observation and a nonzero CLI exit, without copying API error bodies.

Records contain opaque IDs, status, timestamps and hashes of provenance labels. Content, titles, source URLs, metadata and credentials are omitted. The report is operator-private: hashes and opaque identifiers do not make it suitable for public sharing. Each read is a bounded sample; omissions do not establish source absence.

The source-family inventory distinguishes implemented code wiring from observed ingestion. Document capture and governed explicit saves have routes. Task completion capture is conditional on successful execution and the feature flag, and remains generated candidate evidence. Reviewed ROODB/Ladybug promotion covers part of playbook storage. Connector artifacts, decision capture and general playbook capture remain unavailable without genuine adapters. A caller-supplied source label never changes these states or proves that an adapter ran.

The report always records `maturity_gate_passed: false`. Representative ingestion, source-metadata permission separation and independent evidence remain separate acceptance requirements. No customer corpus or live provider is needed for the reusable runner tests:

```sh
node --test scripts/company-os-memory-source-inventory.test.mjs
```

These tests use an owned loopback HTTP fixture, with joined shutdown, to verify authenticated company binding, disclosure limits, refusal behavior and truthful unsupported-family reporting.
