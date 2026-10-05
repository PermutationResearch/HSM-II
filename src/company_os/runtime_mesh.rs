//! Mesh-style executor pairing — laptop orchestrates, GPU box executes.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::work_package_governance::{
    delegation_enforced_tx, governance_context_tx, resolve_principal_tx, with_governance,
    SCOPE_TASKS,
};
use super::{db_err, no_db, verify_company};

type ApiError = (StatusCode, Json<Value>);

enum DispatchPrincipalSource<'a> {
    Request(&'a HeaderMap),
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "internal dispatch is exercised by runtime-mesh tests before production controller wiring"
        )
    )]
    Internal(&'static str),
}

async fn runtime_mesh_dispatch_guard_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    principal_source: DispatchPrincipalSource<'_>,
) -> Result<(String, Value), ApiError> {
    if let DispatchPrincipalSource::Request(headers) = &principal_source {
        super::event_provenance::install_from_headers_tx(tx, headers).await?;
    }
    super::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_TASKS).await?;
    let request_principal = matches!(&principal_source, DispatchPrincipalSource::Request(_));
    let (dispatcher_actor, auth) = match principal_source {
        DispatchPrincipalSource::Request(headers) => {
            resolve_principal_tx(tx, company_id, headers, "", "operator")
                .await
                .map_err(|error| {
                    sanitize_principal_error("runtime_mesh.resolve_principal", error)
                })?
        }
        DispatchPrincipalSource::Internal(actor) => (
            actor.to_string(),
            Some(json!({
                "auth_mode": "internal_system",
                "authenticated_principal": actor,
            })),
        ),
    };
    let governance = governance_context_tx(
        tx,
        company_id,
        &dispatcher_actor,
        SCOPE_TASKS,
        auth.as_ref(),
    )
    .await
    .map_err(|error| db_err("runtime_mesh.governance_context", error))?;
    let unscoped = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("unscoped_bearer");
    if delegation_enforced_tx(tx, company_id)
        .await
        .map_err(|error| db_err("runtime_mesh.delegation_policy", error))?
        && request_principal
        && unscoped
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "delegation required for runtime mesh dispatch",
                "scope": SCOPE_TASKS,
            })),
        ));
    }
    Ok((dispatcher_actor, governance))
}

fn sanitize_principal_error(context: &str, error: ApiError) -> ApiError {
    if error.0.is_server_error() {
        db_err(context, error.1 .0)
    } else {
        error
    }
}

#[derive(sqlx::FromRow)]
struct MeshDaemonRow {
    device_id: String,
    agent_ref: String,
    host: Option<String>,
    platform: Option<String>,
    execution_backend: Option<String>,
    execution_endpoint: Option<String>,
    metadata: sqlx::types::Json<Value>,
    status: String,
    last_heartbeat_at: chrono::DateTime<chrono::Utc>,
}

fn mesh_role(row: &MeshDaemonRow) -> &'static str {
    let meta = &row.metadata.0;
    if meta
        .get("mesh_role")
        .and_then(|v| v.as_str())
        .is_some_and(|r| r == "orchestrator")
    {
        return "orchestrator";
    }
    if meta
        .get("capabilities")
        .and_then(|v| v.get("gpu"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return "executor";
    }
    if row
        .execution_backend
        .as_deref()
        .is_some_and(|b| b.contains("gpu") || b == "ollama" || b == "vllm")
    {
        return "executor";
    }
    if row.execution_endpoint.is_some() {
        return "executor";
    }
    "orchestrator"
}

fn daemon_mesh_json(row: &MeshDaemonRow, now: chrono::DateTime<chrono::Utc>) -> Value {
    let age = (now - row.last_heartbeat_at).num_seconds();
    let online = row.status != "offline" && age <= 60;
    json!({
        "device_id": row.device_id,
        "agent_ref": row.agent_ref,
        "host": row.host,
        "platform": row.platform,
        "mesh_role": mesh_role(row),
        "online": online,
        "execution_backend": row.execution_backend,
        "execution_endpoint": row.execution_endpoint,
        "metadata": row.metadata.0,
        "seconds_since_heartbeat": age,
    })
}

async fn get_mesh_pairing(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let rows = sqlx::query_as::<_, MeshDaemonRow>(
        r#"SELECT device_id, agent_ref, host, platform, execution_backend, execution_endpoint,
                  metadata, status, last_heartbeat_at
           FROM runtime_daemons WHERE company_id = $1 ORDER BY last_heartbeat_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("runtime_mesh.get_pairing", error))?;

    let now = chrono::Utc::now();
    let nodes: Vec<Value> = rows.iter().map(|r| daemon_mesh_json(r, now)).collect();
    let orchestrators: Vec<&Value> = nodes
        .iter()
        .filter(|n| n.get("mesh_role").and_then(|v| v.as_str()) == Some("orchestrator"))
        .collect();
    let executors: Vec<&Value> = nodes
        .iter()
        .filter(|n| n.get("mesh_role").and_then(|v| v.as_str()) == Some("executor"))
        .collect();

    let suggested_pairing = match (orchestrators.first(), executors.first()) {
        (Some(o), Some(e)) => Some(json!({
            "orchestrator_agent_ref": o.get("agent_ref"),
            "executor_agent_ref": e.get("agent_ref"),
            "executor_endpoint": e.get("execution_endpoint"),
            "pattern": "laptop_orchestrates_gpu_executes",
        })),
        _ => None,
    };

    Ok(Json(json!({
        "company_id": company_id,
        "nodes": nodes,
        "orchestrator_count": orchestrators.len(),
        "executor_count": executors.len(),
        "suggested_pairing": suggested_pairing,
    })))
}

#[derive(Deserialize)]
struct DispatchTaskBody {
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    agent_ref: Option<String>,
    #[serde(default)]
    execution_backend: Option<String>,
    #[serde(default)]
    checkout: Option<bool>,
    /// When true and device_id/agent_ref omitted, pick the best online executor daemon.
    #[serde(default)]
    auto_select_executor: Option<bool>,
}

/// Mesh-lite: assign task to an online executor daemon (GPU box).
// Retained as the internal controller seam while the HTTP route owns its
// transaction; the focused mesh tests exercise it directly until that
// controller is wired.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn dispatch_task_to_executor(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    headers: &HeaderMap,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let row = pick_executor_daemon(pool, company_id)
        .await
        .map_err(|error| db_err("runtime_mesh.pick_internal_executor", error))?;
    let Some((device_id, agent_ref, backend)) = row else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "no online executor daemon",
                "hint": "Register hsm-daemon with HSM_DAEMON_GPU=1 or execution_endpoint set"
            })),
        ));
    };
    dispatch_task_inner(
        pool,
        company_id,
        task_id,
        &device_id,
        &agent_ref,
        backend.as_deref(),
        true,
        DispatchPrincipalSource::Request(headers),
    )
    .await
}

async fn pick_executor_daemon(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Option<(String, String, Option<String>)>, sqlx::Error> {
    let rows = sqlx::query_as::<_, MeshDaemonRow>(
        r#"SELECT device_id, agent_ref, host, platform, execution_backend, execution_endpoint,
                  metadata, status, last_heartbeat_at
           FROM runtime_daemons
           WHERE company_id = $1
             AND status IN ('online', 'idle')
             AND last_heartbeat_at >= now() - interval '60 seconds'
           ORDER BY last_heartbeat_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut executors: Vec<&MeshDaemonRow> =
        rows.iter().filter(|r| mesh_role(r) == "executor").collect();
    if executors.is_empty() {
        executors = rows
            .iter()
            .filter(|r| r.execution_endpoint.is_some())
            .collect();
    }
    Ok(executors.first().map(|r| {
        (
            r.device_id.clone(),
            r.agent_ref.clone(),
            r.execution_backend.clone(),
        )
    }))
}

#[cfg_attr(not(test), allow(dead_code))]
async fn dispatch_task_inner(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    device_id: &str,
    agent_ref: &str,
    execution_backend: Option<&str>,
    checkout: bool,
    principal_source: DispatchPrincipalSource<'_>,
) -> Result<Value, ApiError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("runtime_mesh.begin_dispatch", error))?;
    let result = dispatch_task_inner_tx(
        &mut tx,
        company_id,
        task_id,
        device_id,
        agent_ref,
        execution_backend,
        checkout,
        principal_source,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("runtime_mesh.commit_dispatch", error))?;
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_task_inner_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    device_id: &str,
    agent_ref: &str,
    execution_backend: Option<&str>,
    checkout: bool,
    principal_source: DispatchPrincipalSource<'_>,
) -> Result<Value, ApiError> {
    let (dispatcher_actor, governance) =
        runtime_mesh_dispatch_guard_tx(tx, company_id, principal_source).await?;
    let daemon = sqlx::query_as::<_, (Uuid, String)>(
        r#"SELECT id,agent_ref FROM runtime_daemons
           WHERE company_id = $1 AND device_id = $2 AND agent_ref = $3
             AND status IN ('online', 'idle')
             AND last_heartbeat_at >= now() - interval '60 seconds'
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(device_id)
    .bind(agent_ref)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("runtime_mesh.resolve_daemon", error))?;

    let Some((daemon_id, canonical_agent_ref)) = daemon else {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({ "error": "daemon not online", "device_id": device_id, "agent_ref": agent_ref }),
            ),
        ));
    };

    let admission = super::task_admission::check_checkout_admission_tx(
        tx,
        company_id,
        task_id,
        &canonical_agent_ref,
    )
    .await
    .map_err(|error| db_err("runtime_mesh.check_admission", error))?;
    let admission_kind = match admission {
        Ok(kind) => kind,
        Err(refusal) => {
            let status = if refusal == super::task_admission::TaskAdmissionRefusal::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::CONFLICT
            };
            return Err((
                status,
                Json(json!({
                    "error": if status == StatusCode::NOT_FOUND {
                        "task not found"
                    } else {
                        "task admission refused"
                    },
                    "reason": refusal.code(),
                })),
            ));
        }
    };

    if checkout {
        // The claim itself goes through the transition authority; a task that
        // is not open keeps its state and only the checkout fields move.
        match super::task_state::transition_tx(
            tx,
            task_id,
            company_id,
            Some(super::task_state::TaskState::Open),
            super::task_state::TaskState::InProgress,
            &canonical_agent_ref,
            "runtime_mesh.checkout",
        )
        .await
        {
            Ok(_)
            | Err(super::task_state::TransitionError::Refused(
                super::task_state::TransitionRefusal::Unexpected { .. }
                | super::task_state::TransitionRefusal::NotFound,
            )) => {}
            Err(error) => {
                return Err(db_err(
                    "runtime_mesh.checkout_transition",
                    error.into_sqlx(),
                ));
            }
        }
    }
    let task_update = if checkout {
        sqlx::query(
            r#"UPDATE tasks SET
                 owner_persona = $3,
                 checked_out_by = $3,
                 checked_out_until = NOW() + INTERVAL '1 hour',
                 updated_at = now()
               WHERE id = $1 AND company_id = $2"#,
        )
        .bind(task_id)
        .bind(company_id)
        .bind(&canonical_agent_ref)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("runtime_mesh.update_checkout", error))?
    } else {
        sqlx::query(
            r#"UPDATE tasks SET owner_persona=$3,updated_at=now()
               WHERE id=$1 AND company_id=$2"#,
        )
        .bind(task_id)
        .bind(company_id)
        .bind(&canonical_agent_ref)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("runtime_mesh.update_owner", error))?
    };
    if task_update.rows_affected() != 1 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found", "reason": "task_not_found" })),
        ));
    }

    if let Some(backend) = execution_backend.filter(|s| !s.is_empty()) {
        let backend_update = sqlx::query(
            r#"UPDATE runtime_daemons SET execution_backend=$2
               WHERE id=$1 AND company_id=$3"#,
        )
        .bind(daemon_id)
        .bind(backend)
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("runtime_mesh.update_backend", error))?;
        if backend_update.rows_affected() != 1 {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({ "error": "daemon not online", "device_id": device_id })),
            ));
        }
    }

    let origin = if matches!(
        governance.get("auth_mode").and_then(Value::as_str),
        Some("principal_token" | "internal_system")
    ) {
        "system"
    } else {
        "external"
    };
    let receipt_payload = with_governance(
        json!({
            "schema": "company_os.runtime_mesh_task_dispatch.v1",
            "task_id": task_id,
            "daemon_id": daemon_id,
            "device_id": device_id,
            "executor_agent_ref": canonical_agent_ref,
            "admission_kind": admission_kind.as_str(),
            "checkout": checkout,
            "execution_backend": execution_backend,
            "dispatcher_actor": dispatcher_actor,
        }),
        &governance,
    );
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES(
               $1,$2,'authored_runtime_mesh_task_dispatched','task',$3,$4,'info',$5
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(&dispatcher_actor)
    .bind(task_id.to_string())
    .bind(SqlxJson(receipt_payload))
    .bind(origin)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("runtime_mesh.insert_dispatch_receipt", error))?;

    Ok(json!({
        "ok": true,
        "task_id": task_id,
        "owner_persona": canonical_agent_ref,
        "device_id": device_id,
        "execution_backend": execution_backend,
        "mesh_role": "executor",
        "receipt_id": receipt_id,
    }))
}

async fn post_dispatch_task(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<DispatchTaskBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let auto = body.auto_select_executor.unwrap_or(false);
    let (device_id, agent_ref) = match (body.device_id, body.agent_ref) {
        (Some(d), Some(a)) if !d.trim().is_empty() && !a.trim().is_empty() => (d, a),
        _ if auto => {
            let picked = pick_executor_daemon(pool, company_id)
                .await
                .map_err(|error| db_err("runtime_mesh.pick_request_executor", error))?;
            let Some((d, a, _)) = picked else {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "no online executor daemon" })),
                ));
            };
            (d, a)
        }
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "device_id and agent_ref required, or set auto_select_executor=true"
                })),
            ));
        }
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("runtime_mesh.begin_request_dispatch", error))?;
    let out = dispatch_task_inner_tx(
        &mut tx,
        company_id,
        task_id,
        device_id.trim(),
        agent_ref.trim(),
        body.execution_backend.as_deref(),
        body.checkout.unwrap_or(true),
        DispatchPrincipalSource::Request(&headers),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("runtime_mesh.commit_request_dispatch", error))?;
    Ok(Json(out))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/runtime/mesh-pairing",
            get(get_mesh_pairing),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/dispatch",
            post(post_dispatch_task),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_mesh_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(
                   company_id,title,state,owner_persona,display_number
               ) VALUES($1,'Mesh task','open','original-owner',1)
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        sqlx::query(
            r#"INSERT INTO runtime_daemons(
                   company_id,device_id,agent_ref,status,metadata,
                   execution_backend,execution_endpoint,last_heartbeat_at
               ) VALUES(
                   $1,'device-a','executor-a','online',
                   '{"mesh_role":"executor"}','original-backend',
                   'http://executor-a',now()
               )"#,
        )
        .bind(company_id)
        .execute(pool)
        .await
        .expect("seed executor daemon");
        (company_id, task_id)
    }

    async fn link_task(pool: &PgPool, company_id: Uuid, task_id: Uuid, bead_id: &str) {
        sqlx::query(
            r#"INSERT INTO bead_task_correlations(
                   company_id,bead_id,task_id,phase,provenance,created_by
               ) VALUES($1,$2,$3,'linked','test','test')"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .execute(pool)
        .await
        .expect("link task to bead");
    }

    async fn settle_claim(pool: &PgPool, company_id: Uuid, task_id: Uuid, bead_id: &str) {
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'test','authored_bead_outbox_prepared','bead',$2,'{}','info','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .fetch_one(pool)
        .await
        .expect("seed claim receipt");
        let operation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_operations(
                   company_id,bead_id,task_id,operation,idempotency_key,request_hash,
                   status,receipt_id,created_by
               ) VALUES(
                   $1,$2,$3,'claim',$4,'test-request-hash','prepared',$5,'test'
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .bind(format!("test-claim-{}", Uuid::new_v4()))
        .bind(receipt_id)
        .fetch_one(pool)
        .await
        .expect("seed applied claim");
        let attempt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_attempts(
                   operation_id,attempt_number,execution_key,executor_identity,
                   executor_version,expected_before,expected_after
               ) VALUES($1,1,$2,'test','test','open','in_progress')
               RETURNING id"#,
        )
        .bind(operation_id)
        .bind(format!("test-execution-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("seed claim attempt");
        sqlx::query("UPDATE company_bead_outbox_operations SET status='executing' WHERE id=$1")
            .bind(operation_id)
            .execute(pool)
            .await
            .expect("seed executing claim");
        sqlx::query(
            r#"INSERT INTO company_bead_outbox_attempt_results(
                   attempt_id,resolution_hash,classification,external_status,detail
               ) VALUES(
                   $1,repeat('0',64),'applied','in_progress',
                   jsonb_build_object(
                       'schema','company_os.bead_outbox_observation.v1',
                       'classification','applied',
                       'external_status','in_progress'
                   )
               )"#,
        )
        .bind(attempt_id)
        .execute(pool)
        .await
        .expect("seed applied claim result");
        sqlx::query(
            r#"UPDATE company_bead_outbox_operations
               SET status='applied',
                   external_observation=jsonb_build_object(
                       'schema','company_os.bead_outbox_observation.v1',
                       'classification','applied',
                       'external_status','in_progress'
                   ),
                   resolution_hash=repeat('0',64)
               WHERE id=$1"#,
        )
        .bind(operation_id)
        .execute(pool)
        .await
        .expect("seed applied claim");
        sqlx::query(
            "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,0,'applied')",
        )
        .bind(operation_id)
        .execute(pool)
        .await
        .expect("seed applied claim event");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mesh_dispatch_is_atomic_and_governed_when_checkout_is_disabled(pool: PgPool) {
        let (company_id, task_id) = seed_mesh_task(&pool, "mesh-dispatch-external-claim").await;
        let bead_id = "hsm-mesh-dispatch-external-claim";
        link_task(&pool, company_id, task_id, bead_id).await;

        let refusal = dispatch_task_inner(
            &pool,
            company_id,
            task_id,
            "device-a",
            "executor-a",
            Some("new-backend"),
            false,
            DispatchPrincipalSource::Internal("test_dispatcher"),
        )
        .await
        .expect_err("unsettled linked task must be refused");
        assert_eq!(refusal.0, StatusCode::CONFLICT);
        assert_eq!(
            refusal.1 .0.get("reason").and_then(Value::as_str),
            Some("external_claim_unsettled")
        );
        let refused_state: (String, Option<String>, Option<String>, Option<String>) =
            sqlx::query_as(
                r#"SELECT t.state,t.owner_persona,t.checked_out_by,d.execution_backend
                   FROM tasks t
                   JOIN runtime_daemons d ON d.company_id=t.company_id AND d.device_id='device-a'
                   WHERE t.id=$1 AND t.company_id=$2"#,
            )
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("load refusal state");
        assert_eq!(
            refused_state,
            (
                "open".to_owned(),
                Some("original-owner".to_owned()),
                None,
                Some("original-backend".to_owned())
            ),
            "admission refusal must not partially reassign task or daemon"
        );

        settle_claim(&pool, company_id, task_id, bead_id).await;
        let admitted = dispatch_task_inner(
            &pool,
            company_id,
            task_id,
            "device-a",
            "executor-a",
            Some("new-backend"),
            false,
            DispatchPrincipalSource::Internal("test_dispatcher"),
        )
        .await
        .expect("settled claim dispatch");
        assert_eq!(
            admitted.get("owner_persona").and_then(Value::as_str),
            Some("executor-a")
        );
        let committed_state: (String, Option<String>, Option<String>, Option<String>) =
            sqlx::query_as(
                r#"SELECT t.state,t.owner_persona,t.checked_out_by,d.execution_backend
                   FROM tasks t
                   JOIN runtime_daemons d ON d.company_id=t.company_id AND d.device_id='device-a'
                   WHERE t.id=$1 AND t.company_id=$2"#,
            )
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("load committed state");
        assert_eq!(
            committed_state,
            (
                "open".to_owned(),
                Some("executor-a".to_owned()),
                None,
                Some("new-backend".to_owned())
            ),
            "checkout=false still requires admission but preserves task lifecycle state"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mesh_dispatch_renews_same_executor_and_refuses_a_different_executor(pool: PgPool) {
        let (company_id, task_id) = seed_mesh_task(&pool, "mesh-dispatch-renewal").await;
        dispatch_task_inner(
            &pool,
            company_id,
            task_id,
            "device-a",
            "executor-a",
            Some("backend-a"),
            true,
            DispatchPrincipalSource::Internal("test_dispatcher"),
        )
        .await
        .expect("fresh executor dispatch");
        dispatch_task_inner(
            &pool,
            company_id,
            task_id,
            "device-a",
            "executor-a",
            Some("backend-a-renewed"),
            true,
            DispatchPrincipalSource::Internal("test_dispatcher"),
        )
        .await
        .expect("same executor renewal");

        sqlx::query(
            r#"INSERT INTO runtime_daemons(
                   company_id,device_id,agent_ref,status,metadata,
                   execution_backend,execution_endpoint,last_heartbeat_at
               ) VALUES(
                   $1,'device-b','executor-b','online',
                   '{"mesh_role":"executor"}','backend-b',
                   'http://executor-b',now()
               )"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed different executor");
        let refusal = dispatch_task_inner(
            &pool,
            company_id,
            task_id,
            "device-b",
            "executor-b",
            Some("backend-b-mutated"),
            true,
            DispatchPrincipalSource::Internal("test_dispatcher"),
        )
        .await
        .expect_err("different executor must not steal an active checkout");
        assert_eq!(refusal.0, StatusCode::CONFLICT);

        let task_state: (String, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT state,owner_persona,checked_out_by FROM tasks WHERE id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("load renewed task");
        assert_eq!(
            task_state,
            (
                "in_progress".to_owned(),
                Some("executor-a".to_owned()),
                Some("executor-a".to_owned())
            )
        );
        let backend_b: Option<String> = sqlx::query_scalar(
            "SELECT execution_backend FROM runtime_daemons WHERE company_id=$1 AND device_id='device-b'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("load refused daemon backend");
        assert_eq!(backend_b.as_deref(), Some("backend-b"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mesh_dispatch_receipt_failure_rolls_back_every_mutation(pool: PgPool) {
        let (company_id, task_id) = seed_mesh_task(&pool, "mesh-dispatch-receipt-rollback").await;
        sqlx::query(
            r#"CREATE FUNCTION fail_mesh_dispatch_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'authored_runtime_mesh_task_dispatched' THEN
                   RAISE EXCEPTION 'mesh dispatch receipt unavailable';
                 END IF;
                 RETURN NEW;
               END $$"#,
        )
        .execute(&pool)
        .await
        .expect("install receipt failure function");
        sqlx::query(
            r#"CREATE TRIGGER fail_mesh_dispatch_receipt
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION fail_mesh_dispatch_receipt()"#,
        )
        .execute(&pool)
        .await
        .expect("install receipt failure trigger");

        let result = dispatch_task_inner(
            &pool,
            company_id,
            task_id,
            "device-a",
            "executor-a",
            Some("mutated-backend"),
            true,
            DispatchPrincipalSource::Internal("execution_controller"),
        )
        .await;
        assert!(result.is_err(), "receipt failure must fail dispatch");
        let state: (String, Option<String>, Option<String>, Option<String>) = sqlx::query_as(
            r#"SELECT t.state,t.owner_persona,t.checked_out_by,d.execution_backend
               FROM tasks t
               JOIN runtime_daemons d ON d.company_id=t.company_id AND d.device_id='device-a'
               WHERE t.id=$1 AND t.company_id=$2"#,
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled-back state");
        assert_eq!(
            state,
            (
                "open".to_owned(),
                Some("original-owner".to_owned()),
                None,
                Some("original-backend".to_owned())
            )
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mesh_dispatch_receipt_uses_authenticated_dispatcher_not_executor(pool: PgPool) {
        let (company_id, task_id) = seed_mesh_task(&pool, "mesh-dispatch-principal").await;
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'dispatch-owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed dispatcher principal");
        let token = "hsmp_mesh_dispatch_owner";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens(
                   company_id,principal,token_hash,created_by,principal_kind,principal_id
               ) VALUES($1,'dispatch-owner',$2,'test','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(principal_id)
        .execute(&pool)
        .await
        .expect("seed dispatcher token");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("principal token header"),
        );

        let refusal = dispatch_task_inner(
            &pool,
            company_id,
            task_id,
            "device-a",
            "executor-a",
            Some("principal-backend"),
            true,
            DispatchPrincipalSource::Request(&headers),
        )
        .await
        .expect_err("an unscoped bearer is not runtime-mesh mutation authority");
        assert_eq!(refusal.0, StatusCode::FORBIDDEN);

        sqlx::query(
            r#"INSERT INTO company_delegations(
                   company_id,grantor,grantee,action_scope,expires_at,
                   grantor_kind,grantor_id,grantee_kind,grantee_id
               ) VALUES($1,'dispatch-owner','dispatch-owner',$2,now()+interval '1 hour',
                        'company_agent',$3,'company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(SCOPE_TASKS)
        .bind(principal_id)
        .execute(&pool)
        .await
        .expect("seed task-scoped dispatch delegation");

        let result = dispatch_task_inner(
            &pool,
            company_id,
            task_id,
            "device-a",
            "executor-a",
            Some("principal-backend"),
            true,
            DispatchPrincipalSource::Request(&headers),
        )
        .await
        .expect("authenticated mesh dispatch");
        let receipt_id = result
            .get("receipt_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .expect("response receipt id");
        let (actor, payload, origin): (String, SqlxJson<Value>, String) = sqlx::query_as(
            r#"SELECT actor,payload,origin FROM governance_events
               WHERE id=$1 AND company_id=$2
                 AND action='authored_runtime_mesh_task_dispatched'"#,
        )
        .bind(receipt_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("load dispatch receipt");
        assert_eq!(actor, "dispatch-owner");
        assert_eq!(payload.0["dispatcher_actor"], "dispatch-owner");
        assert_eq!(payload.0["executor_agent_ref"], "executor-a");
        assert_eq!(payload.0["admission_kind"], "fresh");
        assert_eq!(
            payload.0["governance"]["authenticated_principal"],
            "dispatch-owner"
        );
        assert_eq!(origin, "system");
    }
}
