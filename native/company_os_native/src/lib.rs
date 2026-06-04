//! Company OS native library — thin adapters over `hyper_stigmergy::company_os::native_api`.
//!
//! Default build: Rust library re-exports the native API contract (no Elixir required).
//! With `--features nif`: compiles a small Rustler bridge for BEAM integration.
//!
//! ```text
//! hsm_console HTTP handler ──┐
//! company_os_native (NIF)  ├── native_api::* ── hyper-stigmergy business logic
//! SDK / tests              ──┘
//! ```

pub use hyper_stigmergy::company_os::native_api as api;

pub use api::{
    dynamic_workflow_plan_inner, dynamic_workflow_steps, grade_artifact_inner,
    grade_artifact_to_json, open_region, run_skill, runtime_status_json, snapshot_create,
    snapshot_envelope_inner, snapshot_get, snapshot_hash, snapshot_list, snapshot_replay,
    AsupersyncRegion, CreateSnapshotBody, DynamicWorkflowPlanRequest, ExecuteTaskWorkerBody,
    GradeArtifactRequest, GradeArtifactResult, ListSnapshotsQuery, NativeApiError, RegionStatus,
};

pub use hyper_stigmergy::company_os::native_api::execute_worker_inner;

#[cfg(feature = "nif")]
mod nif;
