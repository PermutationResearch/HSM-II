//! Canonical, read-only session metadata for an admitted Company OS run.
//!
//! Claude/Codex/worker harnesses keep provider-specific session state in
//! different places.  This projection does not try to replace those stores;
//! it binds their durable references to the Company OS run, fork, snapshot,
//! VCS, model-binding, and receipt identities.  Secrets and raw resume tokens
//! are deliberately reduced to presence + digest.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

pub const SESSION_PROJECTION_SCHEMA_V1: &str = "hsm.company_os.session_projection.v1";

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/session",
        get(get_session_projection),
    )
}

#[derive(sqlx::FromRow)]
struct RunRow {
    id: Uuid,
    task_id: Option<Uuid>,
    external_system: String,
    status: String,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    native_session_id: Option<String>,
    worker_lease_generation: Option<Uuid>,
    next_event_seq: i64,
    meta: SqlxJson<Value>,
}

#[derive(sqlx::FromRow)]
struct EventRow {
    id: Uuid,
    event_seq: i64,
    event_type: String,
    ts: DateTime<Utc>,
    payload: SqlxJson<Value>,
}

#[derive(sqlx::FromRow)]
struct ForkRow {
    fork_id: Uuid,
    parent_run_id: Uuid,
    fork_point_sequence: i64,
    branch_id: Option<Uuid>,
    branch_label: Option<String>,
    branch_state: Option<String>,
}

#[derive(sqlx::FromRow)]
struct SubagentRow {
    spawn_id: Uuid,
    parent_run_id: Uuid,
    parent_task_id: Uuid,
    root_run_id: Uuid,
    spawn_depth: i32,
    role: String,
    child_task_id: Uuid,
    child_run_id: Option<Uuid>,
    state: String,
}

fn first_string(meta: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        meta.get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    })
}

fn nested_string(meta: &Value, paths: &[&[&str]]) -> Option<String> {
    paths.iter().find_map(|path| {
        let value = path.iter().try_fold(meta, |value, key| value.get(*key))?;
        value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    })
}

fn digest_opaque(value: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(value.as_bytes()))
}

fn opaque_ref(value: Option<String>) -> Value {
    match value {
        Some(value) => json!({
            "present": true,
            "digest": digest_opaque(&value),
        }),
        None => json!({"present": false}),
    }
}

fn event_session_hint(payload: &Value, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .get("runtime_event")
                .and_then(|v| v.get(key))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn session_id(run: &RunRow) -> (Option<String>, &'static str) {
    if let Some(value) = run.native_session_id.clone() {
        return (Some(value), "native_worker_lease");
    }
    if let Some(value) = first_string(&run.meta.0, &["session_id", "dialogue_session_id"]) {
        return (Some(value), "run_metadata");
    }
    if let Some(value) = nested_string(
        &run.meta.0,
        &[
            &["session", "id"],
            &["provider_session", "id"],
            &["provider_session_id"],
        ],
    ) {
        return (Some(value), "run_metadata_provider_session");
    }
    (None, "unbound")
}

fn current_leaf(run: &RunRow, latest: Option<&EventRow>) -> Value {
    let from_meta = run.meta.0.get("current_leaf").cloned();
    if let Some(value) = from_meta {
        return json!({"source":"run_metadata", "value":value});
    }
    latest
        .map(|event| {
            json!({
                "source":"run_execution_events",
                "event_id":event.id,
                "event_seq":event.event_seq,
                "event_type":event.event_type,
                "ts":event.ts,
                "provider_event_id":event_session_hint(&event.payload.0, "event_id"),
            })
        })
        .unwrap_or_else(|| json!({"source":"none"}))
}

fn latest_task_progress(meta: &Value) -> Value {
    meta.get("task_progress").cloned().unwrap_or(Value::Null)
}

async fn get_session_projection(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db_read_only.as_ref().or(st.company_db.as_ref()) else {
        return Err(no_db());
    };
    let actor = super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let run = sqlx::query_as::<_, RunRow>(
        r#"SELECT id,task_id,external_system,status,started_at,finished_at,
                  native_session_id,worker_lease_generation,next_event_seq,meta
           FROM agent_runs WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await
    .map_err(internal)?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"run not found"})),
        )
    })?;

    let latest = sqlx::query_as::<_, EventRow>(
        r#"SELECT id,event_seq,event_type,ts,payload
           FROM run_execution_events
           WHERE company_id=$1 AND run_id=$2
           ORDER BY event_seq DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await
    .map_err(internal)?;

    let receipt_ids: Vec<(Uuid, i64)> = sqlx::query_as(
        r#"SELECT id,event_seq FROM run_execution_events
           WHERE company_id=$1 AND run_id=$2
           ORDER BY event_seq DESC LIMIT 50"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(pool)
    .await
    .map_err(internal)?;

    let parent = sqlx::query_as::<_, ForkRow>(
        r#"SELECT fork.id AS fork_id,fork.parent_run_id,fork.fork_point_sequence,
                  branch.id AS branch_id,branch.label AS branch_label,branch.state AS branch_state
           FROM company_os_run_fork_branches branch
           JOIN company_os_run_forks fork ON fork.company_id=branch.company_id AND fork.id=branch.fork_id
           WHERE branch.company_id=$1 AND branch.branch_run_id=$2
           ORDER BY fork.created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await
    .map_err(internal)?;
    let children = sqlx::query_as::<_, ForkRow>(
        r#"SELECT fork.id AS fork_id,fork.parent_run_id,fork.fork_point_sequence,
                  branch.id AS branch_id,branch.label AS branch_label,branch.state AS branch_state
           FROM company_os_run_fork_branches branch
           JOIN company_os_run_forks fork ON fork.company_id=branch.company_id AND fork.id=branch.fork_id
           WHERE fork.company_id=$1 AND fork.parent_run_id=$2
           ORDER BY fork.created_at DESC, branch.created_at ASC LIMIT 50"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    let subagents = sqlx::query_as::<_, SubagentRow>(
        r#"SELECT id AS spawn_id,parent_run_id,parent_task_id,root_run_id,
                  spawn_depth,role,child_task_id,child_run_id,state
             FROM company_os_subagent_spawns
            WHERE company_id=$1 AND (parent_run_id=$2 OR child_run_id=$2)
            ORDER BY created_at DESC, id DESC LIMIT 100"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(pool)
    .await
    .map_err(internal)?;

    let snapshots: Value = sqlx::query_scalar(
        r#"SELECT COALESCE(jsonb_agg(row_to_json(snapshot)::jsonb ORDER BY snapshot.created_at DESC),'[]'::jsonb)
           FROM (SELECT id,hash,version,workflow,source_system,created_at
                   FROM company_snapshots
                  WHERE company_id=$1 AND run_id=$2
                  ORDER BY created_at DESC LIMIT 50) snapshot"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(pool)
    .await
    .map_err(internal)?;
    let vcs_points: Value = sqlx::query_scalar(
        r#"SELECT COALESCE(jsonb_agg(row_to_json(point)::jsonb ORDER BY point.created_at DESC),'[]'::jsonb)
           FROM (SELECT snapshot_id,phase_boundary,repository_generation,workspace_generation,
                        content_digest,backend,vcs_commit_id,status,created_at
                   FROM company_vcs_rewind_points
                  WHERE company_id=$1 AND run_id=$2
                  ORDER BY created_at DESC LIMIT 50) point"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(pool)
    .await
    .map_err(internal)?;

    let (id, id_source) = session_id(&run);
    let latest_resume = latest.as_ref().and_then(|event| {
        event_session_hint(&event.payload.0, "resume_token")
            .or_else(|| event_session_hint(&event.payload.0, "resumeToken"))
    });
    let resume_token =
        first_string(&run.meta.0, &["resume_token", "resumeToken"]).or(latest_resume);
    let binding = run
        .meta
        .0
        .get(super::host_model_binding::HOST_MODEL_BINDING_META_KEY);
    let provider = run
        .meta
        .0
        .get("provider")
        .and_then(Value::as_str)
        .or_else(|| {
            binding
                .and_then(|value| value.get("provider"))
                .and_then(Value::as_str)
        });
    let model = run
        .meta
        .0
        .get("effective_model")
        .and_then(Value::as_str)
        .or_else(|| run.meta.0.get("model").and_then(Value::as_str))
        .or_else(|| {
            binding
                .and_then(|value| value.get("effective_model"))
                .and_then(Value::as_str)
        });

    let child_lineage = children
        .into_iter()
        .map(|fork| {
            json!({
                "fork_id":fork.fork_id,
                "parent_run_id":fork.parent_run_id,
                "fork_point_sequence":fork.fork_point_sequence,
                "branch_id":fork.branch_id,
                "branch_label":fork.branch_label,
                "branch_state":fork.branch_state,
            })
        })
        .collect::<Vec<_>>();
    let parent_lineage = parent.map(|fork| {
        json!({
            "fork_id":fork.fork_id,
            "parent_run_id":fork.parent_run_id,
            "fork_point_sequence":fork.fork_point_sequence,
            "branch_id":fork.branch_id,
            "branch_label":fork.branch_label,
            "branch_state":fork.branch_state,
        })
    });
    let subagent_lineage = subagents
        .into_iter()
        .map(|spawn| {
            json!({
                "spawn_id": spawn.spawn_id,
                "direction": if spawn.parent_run_id == run.id { "child" } else { "parent" },
                "parent_run_id": spawn.parent_run_id,
                "parent_task_id": spawn.parent_task_id,
                "root_run_id": spawn.root_run_id,
                "spawn_depth": spawn.spawn_depth,
                "role": spawn.role,
                "child_task_id": spawn.child_task_id,
                "child_run_id": spawn.child_run_id,
                "state": spawn.state,
            })
        })
        .collect::<Vec<_>>();
    let latest_progress = latest_task_progress(&run.meta.0);

    Ok(Json(json!({
        "schema": SESSION_PROJECTION_SCHEMA_V1,
        "company_id": company_id,
        "authenticated_principal": actor,
        "run_id": run.id,
        "task_id": run.task_id,
        "session": {
            "session_id": id,
            "identity_source": id_source,
            "provider": provider,
            "provider_session": nested_string(&run.meta.0, &[
                &["provider_session_id"], &["provider_session", "id"],
            ]).map(|value| json!({"present":true,"digest":digest_opaque(&value)})),
            "current_leaf": current_leaf(&run, latest.as_ref()),
            "resumable": matches!(run.status.as_str(), "running" | "waiting" | "deferred" | "checkpointed"),
            "resume_state": run.meta.0.get("resume_state").cloned().unwrap_or_else(|| json!({"status":run.status})),
            "resume_token": opaque_ref(resume_token),
        },
        "run": {
            "status": run.status,
            "external_system": run.external_system,
            "started_at": run.started_at,
            "finished_at": run.finished_at,
            "next_event_seq": run.next_event_seq,
            "worker_lease_generation": run.worker_lease_generation,
        },
        "lineage": {"parent": parent_lineage, "children": child_lineage, "subagents": subagent_lineage},
        "progress": {
            "latest": latest_progress,
            "source": "agent_runs.meta.task_progress",
        },
        "model": {
            "provider": provider,
            "effective_model": model,
            "host_model_binding": binding,
        },
        "checkpoints": {
            "snapshots": snapshots,
            "vcs_rewind_points": vcs_points,
            "metadata_refs": run.meta.0.get("checkpoint_refs").cloned().unwrap_or_else(|| json!([])),
        },
        "receipts": {
            "latest_event_id": latest.as_ref().map(|event| event.id),
            "latest_event_seq": latest.as_ref().map(|event| event.event_seq),
            "event_ids": receipt_ids.into_iter().map(|(id,seq)| json!({"id":id,"event_seq":seq})).collect::<Vec<_>>(),
        },
    })))
}

fn internal(error: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":error.to_string()})),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_refs_never_return_resume_token_material() {
        let value = opaque_ref(Some("resume-secret".into()));
        assert_eq!(value["present"], true);
        assert!(value.get("digest").is_some());
        assert!(value.to_string().find("resume-secret").is_none());
    }

    #[test]
    fn session_identity_prefers_native_lease_then_metadata() {
        let run = RunRow {
            id: Uuid::new_v4(),
            task_id: None,
            external_system: "claude".into(),
            status: "running".into(),
            started_at: Utc::now(),
            finished_at: None,
            native_session_id: Some("native-session".into()),
            worker_lease_generation: None,
            next_event_seq: 0,
            meta: SqlxJson(json!({"session_id":"metadata-session"})),
        };
        assert_eq!(
            session_id(&run),
            (Some("native-session".into()), "native_worker_lease")
        );
    }

    #[test]
    fn session_projection_progress_is_the_latest_typed_run_metadata() {
        let meta = json!({
            "task_progress": {
                "schema": "hsm.company_os.task_progress.v1",
                "task_id": Uuid::new_v4(),
                "run_id": Uuid::new_v4(),
                "parent_run_id": Uuid::new_v4(),
                "status": "waiting_dependency",
                "completed_steps": 2,
                "total_steps": 4,
                "output_refs": ["receipt:child"],
                "stop_state": null,
                "dependency_notifications": ["sha256:dependency"]
            }
        });
        let progress = latest_task_progress(&meta);
        assert_eq!(progress["schema"], "hsm.company_os.task_progress.v1");
        assert_eq!(progress["status"], "waiting_dependency");
        assert_eq!(progress["completed_steps"], 2);
        assert!(latest_task_progress(&json!({})).is_null());
    }
}
