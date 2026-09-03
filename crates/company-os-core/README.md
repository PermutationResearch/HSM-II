# company-os-core

Company OS domain and ledger ownership above the reusable HSM agent runtime.

This crate owns Postgres bootstrap, tenant-scoped transactions, canonical
operator identity, and operator runtime policy. It must not depend on Axum,
`company-os-api`, the root `hyper-stigmergy` crate, personal-agent code, or
concrete tool/provider implementations.

## Universal packs

`company_os_core::pack` is the provider-neutral discovery boundary for
portable Company OS packs. The authenticated host supplies the active company,
principal, role, connector bindings, exact data-scope grants, policies, and
budgets. `resolve_packs` and `compile_context_bundle` only select descriptive
pack content and produce digest/provenance metadata; they never grant access
or execute an action. Consequential proposals continue through the existing
Company OS effect and approval gateway.
