# company-os-core

Company OS domain and ledger ownership above the reusable HSM agent runtime.

This crate owns Postgres bootstrap, tenant-scoped transactions, canonical
operator identity, and operator runtime policy. It must not depend on Axum,
`company-os-api`, the root `hyper-stigmergy` crate, personal-agent code, or
concrete tool/provider implementations.
