//! Governed HTTP surface for broker-owned worktree rewind points.
//!
//! Mutation payloads contain only ledger identities and a scoped capability.
//! Filesystem paths are resolved exclusively by the dedicated VCS broker.

use axum::{
    Json, Router,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::vcs_backend::{RepositoryIdentity, VcsBackendKind, WorkspaceIdentity};
use super::vcs_broker::{VcsBrokerClient, VcsBrokerOperation, VcsBrokerRequest, VcsBrokerResponse};
use super::vcs_workspace_ledger::{
    VcsRewindPhaseBoundary, VcsRewindRestoreError, VcsWorkspaceMutationCapability,
    authorize_vcs_rewind_restore, list_vcs_rewind_points,
};
use super::{db_err, no_db};

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/rewind-points",
            get(get_run_rewind_points).post(post_run_rewind_point),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/rewind-points/:snapshot_id/restore",
            post(post_restore_rewind_point),
        )
}

#[derive(sqlx::FromRow)]
struct RewindWorkspaceContext {
    repository_id: Uuid,
    repository_generation: i64,
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    workspace_generation: i64,
    backend: String,
    workspace_slug: String,
}

#[derive(Deserialize)]
struct CreateRewindBody {
    workspace_slug: String,
    phase_boundary: VcsRewindPhaseBoundary,
    capability_hash: String,
}

#[derive(Deserialize)]
struct RestoreRewindBody {
    capability_hash: String,
}

#[derive(sqlx::FromRow)]
struct AutomaticCheckpointContext {
    repository_id: Uuid,
    repository_generation: i64,
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    workspace_generation: i64,
    backend: String,
    workspace_slug: String,
    capability_hash: String,
}

fn backend_kind(value: &str) -> Result<VcsBackendKind, (StatusCode, Json<Value>)> {
    match value {
        "git" => Ok(VcsBackendKind::Git),
        "jujutsu" => Ok(VcsBackendKind::Jujutsu),
        _ => Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "rewind workspace backend is invalid" })),
        )),
    }
}

fn positive_generation(value: i64) -> Result<u64, (StatusCode, Json<Value>)> {
    u64::try_from(value)
        .ok()
        .filter(|generation| *generation > 0)
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": "rewind workspace generation is invalid" })),
            )
        })
}

fn broker_config() -> Result<(PathBuf, u32, u32), (StatusCode, Json<Value>)> {
    let socket = std::env::var("HSM_VCS_BROKER_SOCKET")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from);
    let uid = std::env::var("HSM_VCS_BROKER_UID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let gid = std::env::var("HSM_VCS_BROKER_GID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    match (socket, uid, gid) {
        (Some(socket), Some(uid), Some(gid)) if socket.is_absolute() => Ok((socket, uid, gid)),
        _ => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "VCS broker is not configured for governed rewind",
                "required": ["HSM_VCS_BROKER_SOCKET", "HSM_VCS_BROKER_UID", "HSM_VCS_BROKER_GID"]
            })),
        )),
    }
}

async fn dispatch_broker_request(
    request: VcsBrokerRequest,
) -> Result<VcsBrokerResponse, (StatusCode, Json<Value>)> {
    let (socket, uid, gid) = broker_config()?;
    tokio::task::spawn_blocking(move || {
        let mut client = VcsBrokerClient::connect(&socket, uid, gid)?;
        client.send_request(&request)?;
        client.read_response_with_timeout(std::time::Duration::from_secs(180))
    })
    .await
    .map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("VCS broker task failed: {error}") })),
        )
    })?
    .map_err(|error| (StatusCode::BAD_GATEWAY, Json(json!({ "error": error }))))
}

fn broker_response_error(response: &VcsBrokerResponse) -> (StatusCode, Json<Value>) {
    let error_class = response.error_class().unwrap_or("broker_failure");
    let status = match error_class {
        "active_leases" | "generation_drift" => StatusCode::CONFLICT,
        "not_found" => StatusCode::NOT_FOUND,
        _ => StatusCode::BAD_GATEWAY,
    };
    (status, Json(json!({ "error": error_class })))
}

async fn revalidate_vcs_mutation_admission(
    pool: &sqlx::PgPool,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
) -> Result<(), (StatusCode, Json<Value>)> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("vcs_rewind.admission_begin", error))?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("vcs_rewind.admission_commit", error))?;
    Ok(())
}

async fn load_workspace_context(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    workspace_slug: &str,
) -> Result<RewindWorkspaceContext, (StatusCode, Json<Value>)> {
    sqlx::query_as::<_, RewindWorkspaceContext>(
        r#"SELECT repository_id, repository_generation, task_id, run_id,
                  agent_id, generation AS workspace_generation, backend, workspace_slug
             FROM company_vcs_workspace_intents
            WHERE company_id=$1 AND run_id=$2 AND workspace_slug=$3 AND state='completed'"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(workspace_slug)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("vcs_rewind.load_workspace", error))?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "completed VCS workspace not found for run" })),
        )
    })
}

async fn load_snapshot_context(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    snapshot_id: Uuid,
) -> Result<RewindWorkspaceContext, (StatusCode, Json<Value>)> {
    sqlx::query_as::<_, RewindWorkspaceContext>(
        r#"SELECT intent.repository_id, point.repository_generation,
                  point.task_id, point.run_id, intent.agent_id,
                  point.workspace_generation, point.backend, point.workspace_slug
             FROM company_vcs_rewind_points point
             JOIN company_vcs_workspace_intents intent
               ON intent.company_id=point.company_id
              AND intent.workspace_slug=point.workspace_slug
            WHERE point.company_id=$1 AND point.run_id=$2 AND point.snapshot_id=$3"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(snapshot_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("vcs_rewind.load_snapshot", error))?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "rewind point not found" })),
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn broker_request(
    context: RewindWorkspaceContext,
    company_id: Uuid,
    capability: VcsWorkspaceMutationCapability,
    operation: VcsBrokerOperation,
) -> Result<VcsBrokerRequest, (StatusCode, Json<Value>)> {
    let repository_generation = positive_generation(context.repository_generation)?;
    let workspace_generation = positive_generation(context.workspace_generation)?;
    let backend = backend_kind(&context.backend)?;
    let identity = WorkspaceIdentity::new(
        RepositoryIdentity::new(company_id, context.repository_id),
        context.task_id,
        context.run_id,
        &context.agent_id,
        workspace_generation,
    )
    .map_err(|error| (StatusCode::CONFLICT, Json(json!({ "error": error }))))?;
    if identity.slug() != context.workspace_slug {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "rewind workspace identity does not match its broker slug" })),
        ));
    }
    VcsBrokerRequest::new_authorized(
        Uuid::new_v4(),
        capability,
        company_id,
        context.repository_id,
        repository_generation,
        context.task_id,
        context.run_id,
        context.agent_id,
        workspace_generation,
        backend,
        operation,
    )
    .map_err(|error| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": error })),
        )
    })
}

async fn get_run_rewind_points(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    let run_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2)")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(pool)
            .await
            .map_err(|error| db_err("get_run_rewind_points.run", error))?;
    if !run_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "agent run not found" })),
        ));
    }
    let points = list_vcs_rewind_points(pool, company_id, run_id)
        .await
        .map_err(|error| db_err("get_run_rewind_points.list", error))?;
    Ok(Json(json!({
        "run_id": run_id,
        "rewind_points": points,
        "proof_schema": "hsm.company_os.vcs_rewind_point.v1",
    })))
}

async fn post_run_rewind_point(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateRewindBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    revalidate_vcs_mutation_admission(pool, &headers, &admission).await?;
    let capability = VcsWorkspaceMutationCapability::from_bearer_hash(&body.capability_hash)
        .map_err(|error| (StatusCode::UNAUTHORIZED, Json(json!({ "error": error }))))?;
    let context = load_workspace_context(pool, company_id, run_id, &body.workspace_slug).await?;
    let snapshot_id = Uuid::new_v4();
    let request = broker_request(
        context,
        company_id,
        capability,
        VcsBrokerOperation::CheckpointRewind {
            snapshot_id,
            phase_boundary: body.phase_boundary,
        },
    )?;
    let response = dispatch_broker_request(request).await?;
    if !response.is_success() {
        return Err(broker_response_error(&response));
    }
    let point = list_vcs_rewind_points(pool, company_id, run_id)
        .await
        .map_err(|error| db_err("post_run_rewind_point.list", error))?
        .into_iter()
        .find(|point| point.snapshot_id == snapshot_id)
        .ok_or_else(|| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "broker completed without durable rewind proof" })),
            )
        })?;
    Ok((StatusCode::CREATED, Json(json!({ "rewind_point": point }))))
}

async fn post_restore_rewind_point(
    State(state): State<ConsoleState>,
    Path((company_id, run_id, snapshot_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RestoreRewindBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    revalidate_vcs_mutation_admission(pool, &headers, &admission).await?;
    let capability = VcsWorkspaceMutationCapability::from_bearer_hash(&body.capability_hash)
        .map_err(|error| (StatusCode::UNAUTHORIZED, Json(json!({ "error": error }))))?;
    let context = load_snapshot_context(pool, company_id, run_id, snapshot_id).await?;
    let restore = authorize_vcs_rewind_restore(pool, company_id, snapshot_id, &capability)
        .await
        .map_err(restore_error_response)?;
    restore.release().await.map_err(restore_error_response)?;
    let request = broker_request(
        context,
        company_id,
        capability,
        VcsBrokerOperation::RestoreRewind { snapshot_id },
    )?;
    let response = dispatch_broker_request(request).await?;
    if !response.is_success() {
        return Err(broker_response_error(&response));
    }
    let point = list_vcs_rewind_points(pool, company_id, run_id)
        .await
        .map_err(|error| db_err("post_restore_rewind_point.list", error))?
        .into_iter()
        .find(|point| point.snapshot_id == snapshot_id && point.status == "restored")
        .ok_or_else(|| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "broker restored without durable governance receipt" })),
            )
        })?;
    Ok(Json(json!({ "rewind_point": point, "restored": true })))
}

fn restore_error_response(error: VcsRewindRestoreError) -> (StatusCode, Json<Value>) {
    let status = match &error {
        VcsRewindRestoreError::NotFound => StatusCode::NOT_FOUND,
        VcsRewindRestoreError::GenerationDrift
        | VcsRewindRestoreError::ActiveLeases(_)
        | VcsRewindRestoreError::AlreadyRestored => StatusCode::CONFLICT,
        VcsRewindRestoreError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "error": error.to_string() })))
}

/// Checkpoints every governed workspace for `run_id` immediately before the
/// first execution event in a Signal/Frame/Execute/Gate phase is admitted.
/// Runs without a completed VCS workspace are unaffected; once a governed
/// workspace exists, a missing broker or failed checkpoint blocks the phase
/// event so the boundary cannot advance without rewind proof.
pub(crate) async fn checkpoint_run_phase_boundary(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    phase: &str,
) -> Result<(), String> {
    let Some(phase_boundary) = rewind_phase_boundary(phase) else {
        return Ok(());
    };
    let contexts = sqlx::query_as::<_, AutomaticCheckpointContext>(
        r#"SELECT intent.repository_id, intent.repository_generation,
                  intent.task_id, intent.run_id, intent.agent_id,
                  intent.generation AS workspace_generation,
                  intent.backend, intent.workspace_slug, capability.capability_hash
             FROM company_vcs_workspace_intents intent
             JOIN company_vcs_workspace_capabilities capability
               ON capability.company_id=intent.company_id
              AND capability.repository_id=intent.repository_id
              AND capability.repository_generation=intent.repository_generation
              AND capability.task_id=intent.task_id AND capability.run_id=intent.run_id
              AND capability.agent_id=intent.agent_id
              AND capability.generation=intent.generation
              AND capability.backend=intent.backend
              AND capability.workspace_slug=intent.workspace_slug
            WHERE intent.company_id=$1 AND intent.run_id=$2 AND intent.state='completed'
              AND capability.status='active' AND capability.expires_at > now()
              AND NOT EXISTS (
                  SELECT 1 FROM company_vcs_rewind_points point
                   WHERE point.company_id=intent.company_id
                     AND point.workspace_slug=intent.workspace_slug
                     AND point.phase_boundary=$3
                     AND point.workspace_generation=intent.generation
              )
            ORDER BY intent.workspace_slug"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(phase_boundary.as_str())
    .fetch_all(pool)
    .await
    .map_err(|error| format!("phase-boundary rewind lookup failed: {error}"))?;

    for context in contexts {
        let capability = VcsWorkspaceMutationCapability::from_bearer_hash(&context.capability_hash)
            .map_err(|error| format!("phase-boundary rewind capability is invalid: {error}"))?;
        let request = broker_request(
            RewindWorkspaceContext {
                repository_id: context.repository_id,
                repository_generation: context.repository_generation,
                task_id: context.task_id,
                run_id: context.run_id,
                agent_id: context.agent_id,
                workspace_generation: context.workspace_generation,
                backend: context.backend,
                workspace_slug: context.workspace_slug,
            },
            company_id,
            capability,
            VcsBrokerOperation::CheckpointRewind {
                snapshot_id: Uuid::new_v4(),
                phase_boundary,
            },
        )
        .map_err(|(status, body)| {
            format!(
                "phase-boundary rewind request refused ({status}): {}",
                body.0
            )
        })?;
        let response = dispatch_broker_request(request)
            .await
            .map_err(|(status, body)| {
                format!("phase-boundary rewind broker failed ({status}): {}", body.0)
            })?;
        if !response.is_success() {
            return Err(format!(
                "phase-boundary rewind broker refused: {}",
                response.error_class().unwrap_or("broker_failure")
            ));
        }
    }
    Ok(())
}

fn rewind_phase_boundary(phase: &str) -> Option<VcsRewindPhaseBoundary> {
    match phase.trim().to_ascii_lowercase().as_str() {
        "signal" => VcsRewindPhaseBoundary::Signal,
        "frame" => VcsRewindPhaseBoundary::Frame,
        "execute" => VcsRewindPhaseBoundary::Execute,
        "gate" => VcsRewindPhaseBoundary::Gate,
        _ => return None,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_checkpoint_selects_every_governed_phase_boundary() {
        assert_eq!(
            rewind_phase_boundary("Signal"),
            Some(VcsRewindPhaseBoundary::Signal)
        );
        assert_eq!(
            rewind_phase_boundary(" frame "),
            Some(VcsRewindPhaseBoundary::Frame)
        );
        assert_eq!(
            rewind_phase_boundary("EXECUTE"),
            Some(VcsRewindPhaseBoundary::Execute)
        );
        assert_eq!(
            rewind_phase_boundary("gate"),
            Some(VcsRewindPhaseBoundary::Gate)
        );
        assert_eq!(rewind_phase_boundary("repair"), None);
        assert_eq!(rewind_phase_boundary(""), None);
    }
}
