# Company OS Log and Reason-Code Contract

Status: local contract slice for `hsm-reason-code-catalog-log-schema-contract-6s30`.
The machine-readable reason catalog is [REASON_CODE_CATALOG.v1.json](/Users/cno/hyper-stigmergic-morphogenesisII/docs/company-os/REASON_CODE_CATALOG.v1.json). The local audit is `node scripts/company-os-reason-code-catalog.mjs --check`.

## Boundary

The catalog covers stable diagnostic discriminators emitted through named
contracts: `reason_code` receipt fields, the `enabled`/`skipped` adaptive
retrieval APIs, the run-settlement constant, and the VCS rewind reason field.
Human-facing `reason` prose is deliberately outside the catalog. A text scan
must not infer that prose is a stable code.

Every catalog row carries a stable exact code or a documented prefix pattern,
meaning, emitting contract, owner, remediation, and retryability. A new value
must be added to the catalog before the local audit can pass. A catalog value
that no longer appears in its named emitter also fails, so deletion and rename
drift are visible.

Dynamic values are bounded at the emitter boundary. The current example is
`missing_provenance:<field-list>`; the prefix is contractual and the suffix is
bounded provenance metadata, not a free-form replacement for the code.

## Structured Fields

The following fields are contractual when present in a structured event or
receipt:

| Field | Contract | Cardinality and safety |
| --- | --- | --- |
| `schema` | Versioned event/receipt schema identifier | Stable bounded identifier |
| `reason_code` | Catalog code or catalog prefix pattern | Never raw exception text, credentials, prompt text, or an unregistered value |
| `contract` | Named emitter contract from the catalog | Closed set |
| `owner` | Operational owner of the emitting contract | Stable bounded identifier |
| `retryable` | Whether retry is meaningful for the code | Boolean, not inferred from prose |
| `source` / `artifact_ref` | Redacted durable evidence identity | Bounded reference; body content remains in its governed store |
| `company_id` | Tenant scope on durable records | Query/receipt scope only; never a Prometheus label |
| `run_id` / `task_id` | Operational correlation on durable records | Correlation fields only; never counter or histogram labels |

Adding or renaming a contractual field requires a versioned schema change,
updated consumers, a catalog/test change, and an observed verification result.
Removing a field requires a migration note and a bounded compatibility window.
Do not silently turn a human-facing field into a stable discriminator.

## Metric Names

The existing Prometheus names are part of the observability surface. Their
labels are closed enums and must remain bounded:

- `hsm_llm_requests_total` and `hsm_llm_request_seconds` use `outcome`
  (`ok`/`error`); `hsm_llm_tokens_total` uses `direction`. The scalar series
  `hsm_http_requests_total`, `hsm_http_request_duration_seconds`,
  `hsm_active_connections`, `hsm_legacy_llm_requests_total`,
  `hsm_llm_latency_milliseconds`, `hsm_tool_executions_total`,
  `hsm_failures_total`, `hsm_council_decisions_total`,
  `hsm_promises_kept_total`, and `hsm_promises_broken_total` were removed:
  nothing incremented them, so they exported a permanent zero. A metric may be
  registered only together with its emitter.
- `hsm_phase_duration_seconds` uses `phase,outcome`.
- `hsm_phase_entries_total` uses `phase,outcome`.
- `hsm_phase_tokens_total` uses `phase,direction`.
- `hsm_escalations_total` uses the normalized `reason` enum, not operator prose.
- `hsm_skill_promotions_total` uses `outcome`.
- `hsm_lock_wait_seconds` uses the closed `lock` enum.
- `hsm_broker_connections_total` and `hsm_broker_frames_total` use `outcome`.

Never add `run_id`, `task_id`, `company_id`, principal identity, provider
response, raw reason text, or another unbounded value to a counter or histogram
label. Per-tenant and per-run analysis belongs in the durable Company OS
ledger, where retention and access controls apply.

`hsm_reason_code_emissions_total` is reserved in the machine-readable catalog
for a later emitter implementation; it is not claimed as a live metric by
this slice. When implemented, it may use only `contract,code,outcome`, and the
unknown-code counter may use only `contract`.

## Verification and Promotion

The local audit proves catalog shape, metadata completeness, named emitter
coverage, unknown-code refusal, catalog/runtime drift, and metric-label
cardinality. It does not prove runtime atomicity, tenant isolation, or a live
CI execution.

The Bead remains open because its observed-green feature-branch CI requirement
depends on `hsm-i75c`. Workflow wiring and the observed run URL must be added
after that default-branch gate is actually available. Local green output is
useful evidence, but it is not a substitute for that external observation.
