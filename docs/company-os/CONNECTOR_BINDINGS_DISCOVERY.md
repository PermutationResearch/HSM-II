# Connector credential bindings and task discovery

## Credential bindings

OpenAPI sources and external-adapter wakes can declare vault references and
their outbound request targets. The manifest carries provider keys and target
locations only; secret values are resolved just in time for an authorized
dispatch.

```json
{
  "credentialBindings": [
    {
      "credentialProviderKey": "work-mail",
      "target": { "kind": "header", "name": "Authorization", "prefix": "Bearer " }
    },
    {
      "credentialProviderKey": "directory-api",
      "target": { "kind": "query", "name": "api_key" }
    },
    {
      "credentialProviderKey": "records-api",
      "target": { "kind": "json_field", "pointer": "/auth/access_token" }
    }
  ]
}
```

Targets are a request header, query parameter, or JSON Pointer into an object
request body. Target collisions and caller-supplied body fields are refused.
Credential-bearing requests require HTTPS. The old OpenAPI
`credential_key`/`auth_scheme` fields and external-adapter
`credentialProviderKey`/`credentialHeader` fields remain supported and map to
the same runtime contract.

For OpenAPI ingestion, provide `credential_bindings` instead of the legacy
single `credential_key` and authentication scheme. For external adapters,
provide `credentialBindings` in `adapterConfig`. Do not put secret values in
either configuration.

## Task-oriented discovery

`POST /api/company/companies/{company_id}/tools/discover` continues to accept
`query`; use a natural-language task such as `find a work email`. Ranking also
looks at declared capabilities and input field names. Each result contains
`input_schema`, `capabilities`, and `cost`. A missing cost declaration is
reported as `cost: null` with `cost_status: "not_declared"`.

OpenAPI operations can declare `x-hsm-capabilities` as an array of task phrases
or capability labels. They can declare `x-hsm-cost` in one of these forms:

```yaml
x-hsm-cost:
  kind: fixed_per_call
  amount: 0.01
  currency: USD
  unit: request
```

```yaml
x-hsm-cost:
  kind: provider_metered
  note: See the provider's current rate card.
```

Costs are source-declared informational metadata; Company OS does not infer or
settle provider charges from these values.

## Shared package references

The shared-package publish body accepts `toolKeys`. Each selected active tool
is pinned in `manifest.tools` with its schema/metadata contract hash, declared
capabilities and cost, and vault provider references/bindings. Publication and
package resolution refuse missing credentials or tool drift. The manifest
contains no secret values. Package install still does not grant tool or account
access; existing principal grants and governed tool execution remain in force.
