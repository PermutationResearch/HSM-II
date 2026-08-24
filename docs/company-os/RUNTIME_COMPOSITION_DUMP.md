# Effective runtime composition

`hsm_console --dump-composition` prints the redacted composition that the
current process can boot and a SHA-256 digest of its canonical JSON document.
It exits before opening PostgreSQL, starting workers, or serving HTTP:

```text
cargo run --bin hsm_console -- --dump-composition
```

The document is an inspection projection, not a new configuration or runtime
authority. It reports the canonical runtime API, effective provider order and
configuration state, model-facing tools and descriptor hashes, dynamic MCP/
operations/skill registrations, the separate native `EnhancedPersonalAgent`
Ollama path, skill file digests, prompt contributors, memory policy, deployment
profile, sandbox and persistence owners, extension surfaces, and configuration
provenance. Secret values are never printed; credentials are represented by
names/presence and endpoints containing userinfo are redacted.

MCP manifest tools are enumerated without network I/O. If
`HSM_PERSONAL_MCP_DISCOVER=1`, the manifest records that additional names are
deferred to the agent's runtime `tools/list` discovery; the dump does not claim
that network-discovered set is complete.

Newly admitted Company OS runs receive the same server-owned
`runtime_composition_schema` and `runtime_composition_digest` in their run
metadata. A caller-supplied digest is overwritten. The digest is evidence of
the composition projection at admission time; it does not replace tenant
authority, workflow policy, receipts, settlement, rollout, or reconciliation.

The manifest deliberately distinguishes providers that are merely in the
configured order from providers whose credentials or local endpoint are
configured. Reachability is not claimed by this static dump; use the existing
health and provider smoke checks for that evidence.

Each configured provider also includes its redacted deployment-resolved
guardrails: explicit fallback reversion policy, process-local concurrency
ceiling, first-event and idle-stream watchdogs, and retry attempt/delay
ceilings. Invalid guardrail configuration is reported as invalid and prevents
`LlmClient` construction; no secret value is rendered. See
`docs/company-os/RUNTIME_GUARDRAILS.md` for authority and enforcement semantics.

For profile-layer inspection, use `hsm_console --dump-profile`. It prints the
canonical composition, deployment-profile layer, and reserved operator-overlay
layer with per-layer digests and a governance block. This is a review/diff
surface only: activation, approval, canary, rollback, and receipts remain
owned by runtime-policy and Company OS governance.

To compare a previously saved redacted composition or complete layered profile
with the current one, use `hsm_console --profile-diff composition.json`. The
input may be the inner `composition` object from `--dump-composition` or the
full versioned document from `--dump-profile`. The output is a path-level diff
with before/after digests. Wrong-schema, secret-bearing, or non-diagnostic
profiles are refused; the result is never activated.
