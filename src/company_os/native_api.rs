//! Company OS native API — single source of truth for HTTP handlers and NIF adapters.
//!
//! Public contract (future Rustler surface):
//! - `run_skill/2`           → sealed native `RunAuthority` — `#[rustler::nif(schedule = "DirtyCpu")]`
//! - `grade_artifact/2`      → `grade_artifact_inner`     — `#[rustler::nif(schedule = "DirtyCpu")]`
//! - `snapshot_create/2`     → `snapshot_create_inner`
//! - `dynamic_workflow_plan/2` → `dynamic_workflow_plan_inner`
//! - `open_region/1`         → `asupersync_region::open_region`
//!
//! Handlers in `http_worker`, `snapshot_service`, etc. delegate here with zero behavior change.

use axum::Json;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

pub use super::asupersync_region::{AsupersyncRegion, RegionStatus, open_region};
pub use super::dynamic_workflow::{
    DynamicWorkflowPlanRequest, dynamic_workflow_pattern, dynamic_workflow_plan_inner,
    dynamic_workflow_steps,
};
pub use super::http_worker::ExecuteTaskWorkerBody;
pub use super::snapshot_service::{
    CreateSnapshotBody, ListSnapshotsQuery, snapshot_create_inner, snapshot_get_inner,
    snapshot_hash, snapshot_list_inner, snapshot_replay_inner,
};

/// Errors for native callers (HTTP maps via [`NativeApiError::into_http`], NIF via string terms).
#[derive(Debug, Clone)]
pub enum NativeApiError {
    NoDatabase,
    NotFound(String),
    BadRequest(String),
    ServiceUnavailable(String),
    Internal(String),
}

impl NativeApiError {
    pub fn into_http(self) -> (StatusCode, Json<Value>) {
        match self {
            Self::NoDatabase => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "Company OS database not configured" })),
            ),
            Self::NotFound(msg) => (StatusCode::NOT_FOUND, Json(json!({ "error": msg }))),
            Self::BadRequest(msg) => (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
            Self::ServiceUnavailable(msg) => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": msg })),
            ),
            Self::Internal(msg) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": msg })),
            ),
        }
    }

    pub fn from_http(status: StatusCode, body: &Value) -> Self {
        let msg = body
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("request failed")
            .to_string();
        match status {
            StatusCode::NOT_FOUND => Self::NotFound(msg),
            StatusCode::BAD_REQUEST => Self::BadRequest(msg),
            StatusCode::SERVICE_UNAVAILABLE => Self::ServiceUnavailable(msg),
            _ => Self::Internal(msg),
        }
    }
}

impl From<(StatusCode, Json<Value>)> for NativeApiError {
    fn from((status, Json(body)): (StatusCode, Json<Value>)) -> Self {
        Self::from_http(status, &body)
    }
}

// ── NIF alias: run_skill/2 ───────────────────────────────────────────────────

/// Native-surface execute-worker entrypoint shared by Rust SDK and future NIF callers.
pub async fn execute_worker_inner(
    st: &ConsoleState,
    task_id: Uuid,
    body: ExecuteTaskWorkerBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Company OS database not configured" })),
        ));
    };
    let company_id: Option<Uuid> = sqlx::query_scalar("SELECT company_id FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
    let Some(company_id) = company_id else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    let authority =
        super::http_worker::run_authority::RunAuthority::native(company_id, task_id, body);
    super::http_worker::execute_worker_with_authority(st, authority).await
}

/// Dispatch an execute-worker run (async background execution, immediate ack JSON).
///
/// NIF: `run_skill(task_id, opts)` → `#[rustler::nif(schedule = "DirtyCpu")]`
pub async fn run_skill(
    st: &ConsoleState,
    task_id: Uuid,
    body: ExecuteTaskWorkerBody,
) -> Result<Value, NativeApiError> {
    execute_worker_inner(st, task_id, body)
        .await
        .map(|j| j.0)
        .map_err(NativeApiError::from)
}

// ── NIF alias: grade_artifact/2 ────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct GradeArtifactRequest {
    pub artifact: Value,
    pub rubric: Option<String>,
    /// Optional meta-harness / turn signals (`execution_verified`, `tool_calls`, etc.).
    pub signals: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct GradeArtifactResult {
    pub passed: bool,
    pub score: f64,
    pub rubric: String,
    pub signals: Value,
    pub failure_class: Option<String>,
}

/// Cheap artifact grader — composes rubric heuristics + optional harness signals.
///
/// NIF: `grade_artifact(artifact, opts)` → `#[rustler::nif(schedule = "DirtyCpu")]`
///
/// Full eval-pack scoring remains in `eval_packs` + meta-harness; this is the fast path
/// for promotion gates and run-event `artifact_grade` payloads.
pub fn grade_artifact_inner(req: GradeArtifactRequest) -> GradeArtifactResult {
    let rubric = req
        .rubric
        .unwrap_or_else(|| "default_terminal_artifact".to_string());
    let signals = req.signals.unwrap_or_else(|| json!({}));
    let artifact = &req.artifact;

    let terminal = artifact
        .get("terminal_outcome")
        .or_else(|| artifact.get("outcome"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let has_evidence = artifact.get("evidence").is_some()
        || artifact.get("evidence_refs").is_some()
        || artifact
            .get("artifact_requirements")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());
    let tool_calls = signals
        .get("tool_calls")
        .and_then(|v| v.as_u64())
        .or_else(|| artifact.get("tool_calls").and_then(|v| v.as_u64()))
        .unwrap_or(0);
    let execution_verified = signals
        .get("execution_verified")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut score = 0.0f64;
    if terminal.eq_ignore_ascii_case("success") {
        score += 0.4;
    }
    if has_evidence {
        score += 0.25;
    }
    if tool_calls > 0 {
        score += 0.15;
    }
    if execution_verified {
        score += 0.2;
    }
    if artifact.get("schema").is_some() || artifact.get("artifact_kind").is_some() {
        score += 0.1;
    }
    score = score.min(1.0);

    let passed = score >= 0.6
        && (terminal.is_empty() || terminal.eq_ignore_ascii_case("success"))
        && (tool_calls > 0 || execution_verified || has_evidence);

    let failure_class = if passed {
        None
    } else if terminal.eq_ignore_ascii_case("error") || terminal.eq_ignore_ascii_case("blocked") {
        Some("terminal_outcome_failed".to_string())
    } else if tool_calls == 0 && !execution_verified {
        Some("missing_execution_evidence".to_string())
    } else {
        Some("rubric_threshold".to_string())
    };

    GradeArtifactResult {
        passed,
        score,
        rubric,
        signals: json!({
            "terminal_outcome": terminal,
            "tool_calls": tool_calls,
            "execution_verified": execution_verified,
            "has_evidence": has_evidence,
        }),
        failure_class,
    }
}

pub fn grade_artifact_to_json(result: &GradeArtifactResult) -> Value {
    json!({
        "schema": "hsm.company_os.artifact_grade.v1",
        "passed": result.passed,
        "score": result.score,
        "rubric": result.rubric,
        "signals": result.signals,
        "failure_class": result.failure_class,
    })
}

// ── Snapshot wrappers (pool-based, no ConsoleState) ────────────────────────────

pub async fn snapshot_create(
    pool: &PgPool,
    company_id: Uuid,
    body: CreateSnapshotBody,
) -> Result<Value, NativeApiError> {
    snapshot_create_inner(pool, company_id, body)
        .await
        .map_err(NativeApiError::from)
}

pub async fn snapshot_list(
    pool: &PgPool,
    company_id: Uuid,
    query: ListSnapshotsQuery,
) -> Result<Value, NativeApiError> {
    snapshot_list_inner(pool, company_id, query)
        .await
        .map_err(NativeApiError::from)
}

pub async fn snapshot_get(
    pool: &PgPool,
    company_id: Uuid,
    snapshot_id: Uuid,
) -> Result<Value, NativeApiError> {
    snapshot_get_inner(pool, company_id, snapshot_id)
        .await
        .map_err(NativeApiError::from)
}

pub async fn snapshot_replay(
    pool: &PgPool,
    company_id: Uuid,
    snapshot_id: Uuid,
) -> Result<Value, NativeApiError> {
    snapshot_replay_inner(pool, company_id, snapshot_id)
        .await
        .map_err(NativeApiError::from)
}

/// Runtime lane status for NIF `runtime_status/0`.
pub fn runtime_status_json() -> Value {
    json!({
        "structured_runtime": super::structured_runtime::structured_runtime_status_json(),
        "python_ffi": super::python_ffi::python_ffi_status_json(),
    })
}

/// Pure snapshot helper for NIF callers that want deterministic hash/version metadata
/// without giving the NIF direct ownership of a database pool.
pub fn snapshot_envelope_inner(snapshot: Value) -> Value {
    let workflow = snapshot
        .get("workflow")
        .and_then(|v| v.as_str())
        .unwrap_or("snapshot");
    let source_system = snapshot
        .get("source_system")
        .and_then(|v| v.as_str())
        .unwrap_or("company_os_native");
    let state = snapshot.get("state").cloned().unwrap_or_else(|| json!({}));
    let dom_summary = snapshot.get("dom_summary").and_then(|v| v.as_str());
    let screenshot_ref = snapshot.get("screenshot_ref").and_then(|v| v.as_str());
    let golden_labels = snapshot
        .get("golden_labels")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let metadata = snapshot
        .get("metadata")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let hash = snapshot_hash(
        workflow,
        source_system,
        &state,
        dom_summary,
        screenshot_ref,
        &golden_labels,
        &metadata,
    );
    json!({
        "schema": "hsm.company_os.snapshot_envelope.v1",
        "workflow": workflow,
        "source_system": source_system,
        "version": snapshot.get("version").and_then(|v| v.as_i64()).unwrap_or(1),
        "hash": hash,
        "state": state,
        "dom_summary": dom_summary,
        "screenshot_ref": screenshot_ref,
        "golden_labels": golden_labels,
        "metadata": metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grade_artifact_passes_well_formed_terminal_artifact() {
        let result = grade_artifact_inner(GradeArtifactRequest {
            artifact: json!({
                "schema": "hsm.company_os.dynamic_workflow.v1",
                "artifact_kind": "workflow_plan",
                "terminal_outcome": "success",
                "evidence_refs": ["run-1"],
            }),
            rubric: None,
            signals: Some(json!({ "tool_calls": 2, "execution_verified": true })),
        });
        assert!(result.passed);
        assert!(result.score >= 0.6);
    }

    #[test]
    fn grade_artifact_fails_without_evidence() {
        let result = grade_artifact_inner(GradeArtifactRequest {
            artifact: json!({ "terminal_outcome": "success" }),
            rubric: None,
            signals: None,
        });
        assert!(!result.passed);
        assert_eq!(
            result.failure_class.as_deref(),
            Some("missing_execution_evidence")
        );
    }

    #[test]
    fn snapshot_envelope_hash_is_deterministic() {
        let snapshot = json!({
            "workflow": "checkout",
            "source_system": "browser",
            "state": { "url": "https://example.test" },
            "metadata": { "case": "unit" }
        });
        let a = snapshot_envelope_inner(snapshot.clone());
        let b = snapshot_envelope_inner(snapshot);
        assert_eq!(a.get("hash"), b.get("hash"));
        assert_eq!(
            a.get("schema").and_then(|v| v.as_str()),
            Some("hsm.company_os.snapshot_envelope.v1")
        );
    }
}
