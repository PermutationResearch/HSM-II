# company-os-api

Company OS HTTP contracts and worker orchestration above `company-os-core`.

The crate owns stable task request/response DTOs, typed worker frames, stream
validation, and worker-lane orchestration. Concrete Axum routers and runtime
drivers are supplied by the root composition crate during the Gate 5/6
migration. This crate must not depend on the root `hyper-stigmergy` package.
