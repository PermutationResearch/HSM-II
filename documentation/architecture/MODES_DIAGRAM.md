# Supported runtime modes

The former diagram centered the simulation-era `hypergraphd` Studio. That UI
was retired on 2026-08-31. The supported product path is now:

```text
Operator
   |
   v
Company Console (:3050)
   |
   v
hsm_console API (:3847) ----> native workers / governed providers
   |
   v
Postgres Company OS ledger
```

The `hyper-stigmergy` and `hypergraphd` binaries remain legacy diagnostic and
compatibility surfaces only. They do not define a second operator mode. See
[`docs/company-os/CANONICAL_PRODUCT_PATH.md`](../../docs/company-os/CANONICAL_PRODUCT_PATH.md)
and [`docs/company-os/STUDIO_RETIREMENT.md`](../../docs/company-os/STUDIO_RETIREMENT.md).
