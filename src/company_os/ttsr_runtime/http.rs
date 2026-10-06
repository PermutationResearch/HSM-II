use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{
    digest_json, validate_prompt_binding, GovernedTtsrInvocation, TtsrDatasetSplitEvidence,
    TtsrPromptBinding, TtsrTrainerAllowlist,
};
use crate::company_os::http_api::VerifiedMutationAdmission;
use crate::company_os::work_package_governance::SCOPE_POLICY;

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/ttsr/sessions",
            post(enqueue_session),
        )
        .route(
            "/api/company/companies/:company_id/ttsr/sessions/:session_id",
            get(get_session),
        )
        .route(
            "/api/company/companies/:company_id/ttsr/sessions/:session_id/cancel",
            post(cancel_session),
        )
}

async fn cancel_session(
    State(state): State<ConsoleState>,
    Path((company_id, session_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(crate::company_os::no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db| crate::company_os::db_err("TTSR cancellation begin", db))?;
    crate::company_os::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY)
        .await?;
    let (actor, governance) = crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_POLICY,
    )
    .await?;
    let workspace_slug: Option<String> = sqlx::query_scalar(
        "SELECT workspace_slug FROM company_ttsr_sessions WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| crate::company_os::db_err("TTSR cancellation lookup", db))?;
    let workspace_slug =
        workspace_slug.ok_or_else(|| error(StatusCode::NOT_FOUND, "TTSR session not found"))?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!(
            "company-os:ttsr-workspace:{company_id}:{workspace_slug}"
        ))
        .execute(&mut *tx)
        .await
        .map_err(|db| crate::company_os::db_err("TTSR cancellation workspace lock", db))?;
    let cancellation: Option<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT effect,resulting_status,cleanup_state,event_type FROM company_request_ttsr_cancellation($1,$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| crate::company_os::db_err("settle TTSR cancellation request", db))?;
    let (effect, resulting_status, cleanup_state, event_type) =
        cancellation.ok_or_else(|| error(StatusCode::NOT_FOUND, "TTSR session not found"))?;
    if let Some(event_type) = event_type.as_deref() {
        sqlx::query(
            r#"INSERT INTO company_ttsr_session_events(
                   company_id,session_id,event_type,authenticated_actor,evidence)
               VALUES($1,$2,$3,$4,$5)"#,
        )
        .bind(company_id)
        .bind(session_id)
        .bind(event_type)
        .bind(&actor)
        .bind(SqlxJson(json!({
            "schema":"company_os.ttsr.session_event.v1",
            "effect":&effect,
            "cleanup_state":&cleanup_state
        })))
        .execute(&mut *tx)
        .await
        .map_err(|db| crate::company_os::db_err("record TTSR cancellation event", db))?;
        crate::company_os::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "company_ttsr_cancellation_requested",
            "company_ttsr_session",
            &session_id.to_string(),
            json!({
                "schema":"company_os.ttsr.cancellation.v1",
                "effect":&effect,
                "status":&resulting_status,
                "cleanup_state":&cleanup_state
            }),
            &governance,
        )
        .await?;
    }
    tx.commit()
        .await
        .map_err(|db| crate::company_os::db_err("TTSR cancellation commit", db))?;
    Ok(Json(json!({
        "session_id":session_id,
        "status":resulting_status,
        "cleanup_state":cleanup_state,
        "effect":effect
    })))
}

#[derive(Deserialize)]
struct EnqueueTtsrBody {
    run_id: Uuid,
    workspace_slug: String,
    trainer_key: String,
    trainer_revision: u64,
    student_prompt_receipt_digest: String,
    teacher_prompt_receipt_digest: String,
    dataset_evidence: TtsrDatasetSplitEvidence,
    idempotency_key: String,
}

fn error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error":message.into()})))
}

async fn enqueue_session(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<EnqueueTtsrBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(crate::company_os::no_db());
    };
    admission.require_company(company_id)?;
    // Governed workspace slugs are minted by
    // workspace_lease::subagent_workspace_slug as "workspace-" followed by a
    // 32-char lowercase-hex UUID (Uuid::simple()): 10 + 32 = 42.
    const GOVERNED_WORKSPACE_SLUG_LEN: usize = 42;
    if body.idempotency_key.trim().is_empty()
        || body.idempotency_key != body.idempotency_key.trim()
        || body.idempotency_key.len() > 200
        || body.idempotency_key.chars().any(char::is_control)
        || body.workspace_slug.len() != GOVERNED_WORKSPACE_SLUG_LEN
        || !body.workspace_slug.starts_with("workspace-")
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid TTSR request identity",
        ));
    }
    let dataset_receipt = body
        .dataset_evidence
        .validate()
        .map_err(|_| {
            error(
                StatusCode::BAD_REQUEST,
                "dataset split is invalid or overlapping",
            )
        })?
        .receipt;
    let allowlist = TtsrTrainerAllowlist::from_environment().map_err(|_| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "no valid governed TTSR trainer allowlist is active",
        )
    })?;
    let resolved = allowlist
        .resolve_identity(&body.trainer_key, body.trainer_revision)
        .map_err(|_| error(StatusCode::BAD_REQUEST, "trainer policy is not allowlisted"))?;
    if body.student_prompt_receipt_digest != resolved.policy.student_prompt_receipt_digest
        || body.teacher_prompt_receipt_digest != resolved.policy.teacher_prompt_receipt_digest
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Student and Teacher prompts are not pinned by the trainer policy",
        ));
    }
    let prompt_binding = TtsrPromptBinding {
        student_prompt_receipt_digest: body.student_prompt_receipt_digest,
        teacher_prompt_receipt_digest: body.teacher_prompt_receipt_digest,
        student_prompt: resolved.policy.student_prompt.clone(),
        teacher_prompt: resolved.policy.teacher_prompt.clone(),
    };
    validate_prompt_binding(&prompt_binding).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "invalid or non-distinct prompt artifacts",
        )
    })?;

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db| crate::company_os::db_err("TTSR enqueue begin", db))?;
    crate::company_os::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY)
        .await?;
    let (actor, governance) = crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_POLICY,
    )
    .await?;
    let run_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_runs_stored WHERE company_id=$1 AND id=$2)",
    )
    .bind(company_id)
    .bind(body.run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| crate::company_os::db_err("TTSR run lookup", db))?;
    if !run_exists {
        return Err(error(
            StatusCode::NOT_FOUND,
            "TTSR run is outside this company",
        ));
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!(
            "company-os:ttsr-workspace:{company_id}:{}",
            body.workspace_slug
        ))
        .execute(&mut *tx)
        .await
        .map_err(|db| crate::company_os::db_err("TTSR workspace ownership lock", db))?;
    let workspace_bound: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
              SELECT 1 FROM company_vcs_broker_workspace_clones
               WHERE company_id=$1 AND run_id=$2 AND clone_workspace_slug=$3
                 AND state='created')"#,
    )
    .bind(company_id)
    .bind(body.run_id)
    .bind(&body.workspace_slug)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| crate::company_os::db_err("TTSR workspace lookup", db))?;
    if !workspace_bound {
        return Err(error(
            StatusCode::CONFLICT,
            "TTSR requires a live broker-managed workspace bound to the run",
        ));
    }

    let request_digest = digest_json(&(
        "company_os.ttsr.enqueue.v1",
        company_id,
        body.run_id,
        &body.workspace_slug,
        &resolved.policy_digest,
        &prompt_binding,
        &dataset_receipt,
        &actor,
        &body.idempotency_key,
    ))
    .map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "TTSR request could not be digested",
        )
    })?;
    let replay: Option<(Uuid, String, String)> = sqlx::query_as(
        r#"SELECT id,status,request_digest
             FROM company_ttsr_sessions
            WHERE company_id=$1 AND idempotency_key=$2
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(&body.idempotency_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| crate::company_os::db_err("TTSR idempotency lookup", db))?;
    if let Some((existing_id, existing_status, existing_digest)) = replay {
        if existing_digest != request_digest {
            return Err(error(
                StatusCode::CONFLICT,
                "TTSR idempotency key was already used for a different request",
            ));
        }
        tx.commit()
            .await
            .map_err(|db| crate::company_os::db_err("TTSR replay commit", db))?;
        return Ok((
            StatusCode::OK,
            Json(json!({
                "session_id":existing_id,
                "status":existing_status,
                "created":false,
                "request_digest":request_digest,
                "trainer_policy_digest":resolved.policy_digest,
                "dataset_split_receipt":dataset_receipt
            })),
        ));
    }
    let outstanding: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id
             FROM company_ttsr_sessions
            WHERE company_id=$1 AND workspace_slug=$2
              AND workspace_release_state='pending'
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(&body.workspace_slug)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| crate::company_os::db_err("TTSR workspace owner lookup", db))?;
    if outstanding.is_some() {
        return Err(error(
            StatusCode::CONFLICT,
            "TTSR workspace already has an outstanding governed session",
        ));
    }
    let session_id = Uuid::new_v4();
    let invocation = GovernedTtsrInvocation {
        schema: "company_os.ttsr.invocation.v1".to_owned(),
        session_id,
        company_id,
        run_id: body.run_id,
        workspace_slug: body.workspace_slug,
        trainer_key: resolved.policy.key.clone(),
        trainer_revision: resolved.policy.revision,
        trainer_policy_digest: resolved.policy_digest.clone(),
        trainer_policy: resolved.policy.clone(),
        prompt_binding,
        dataset_evidence: body.dataset_evidence,
        authenticated_actor: actor.clone(),
    };
    let invocation_json = serde_json::to_value(&invocation).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "TTSR invocation is not serializable",
        )
    })?;
    let trainer_revision_i64 = i64::try_from(invocation.trainer_revision).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "trainer revision exceeds supported range",
        )
    })?;
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_ttsr_sessions(
               id,company_id,run_id,workspace_slug,trainer_key,trainer_revision,
               trainer_policy_digest,student_prompt_receipt_digest,
               teacher_prompt_receipt_digest,dataset_evidence_digest,invocation,
               request_digest,idempotency_key,authenticated_actor)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
           ON CONFLICT(company_id,idempotency_key) DO NOTHING RETURNING id"#,
    )
    .bind(session_id)
    .bind(company_id)
    .bind(invocation.run_id)
    .bind(&invocation.workspace_slug)
    .bind(&invocation.trainer_key)
    .bind(trainer_revision_i64)
    .bind(&invocation.trainer_policy_digest)
    .bind(&invocation.prompt_binding.student_prompt_receipt_digest)
    .bind(&invocation.prompt_binding.teacher_prompt_receipt_digest)
    .bind(&dataset_receipt.evidence_digest)
    .bind(SqlxJson(invocation_json))
    .bind(&request_digest)
    .bind(&body.idempotency_key)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| crate::company_os::db_err("enqueue TTSR session", db))?;
    let (session_id, session_status, created) = match inserted {
        Some(id) => (id, "queued".to_owned(), true),
        None => {
            let (id, status, existing_digest): (Uuid, String, String) = sqlx::query_as(
                "SELECT id,status,request_digest FROM company_ttsr_sessions WHERE company_id=$1 AND idempotency_key=$2",
            )
            .bind(company_id)
            .bind(&body.idempotency_key)
            .fetch_one(&mut *tx)
            .await
            .map_err(|db| crate::company_os::db_err("read replayed TTSR session", db))?;
            if existing_digest != request_digest {
                return Err(error(
                    StatusCode::CONFLICT,
                    "TTSR idempotency key was already used for a different request",
                ));
            }
            (id, status, false)
        }
    };
    if created {
        sqlx::query(
            r#"INSERT INTO company_ttsr_session_events(
                   company_id,session_id,event_type,authenticated_actor,evidence)
               VALUES($1,$2,'queued',$3,$4)"#,
        )
        .bind(company_id)
        .bind(session_id)
        .bind(&actor)
        .bind(SqlxJson(json!({
            "schema":"company_os.ttsr.session_event.v1",
            "request_digest":request_digest,
            "trainer_policy_digest":resolved.policy_digest,
            "dataset_evidence_digest":dataset_receipt.evidence_digest,
            "student_prompt_receipt_digest":invocation.prompt_binding.student_prompt_receipt_digest,
            "teacher_prompt_receipt_digest":invocation.prompt_binding.teacher_prompt_receipt_digest
        })))
        .execute(&mut *tx)
        .await
        .map_err(|db| crate::company_os::db_err("record TTSR queue event", db))?;
        crate::company_os::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "company_ttsr_session_queued",
            "company_ttsr_session",
            &session_id.to_string(),
            json!({
                "schema":"company_os.ttsr.session_queued.v1",
                "run_id":invocation.run_id,
                "request_digest":request_digest,
                "trainer_policy_digest":resolved.policy_digest,
                "dataset_evidence_digest":dataset_receipt.evidence_digest
            }),
            &governance,
        )
        .await?;
    }
    tx.commit()
        .await
        .map_err(|db| crate::company_os::db_err("TTSR enqueue commit", db))?;
    Ok((
        if created {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(json!({
            "session_id":session_id,
            "status":session_status,
            "created":created,
            "request_digest":request_digest,
            "trainer_policy_digest":resolved.policy_digest,
            "dataset_split_receipt":dataset_receipt
        })),
    ))
}

async fn get_session(
    State(state): State<ConsoleState>,
    Path((company_id, session_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db_read_only else {
        return Err(crate::company_os::no_db());
    };
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db| crate::company_os::db_err("TTSR session read begin", db))?;
    crate::company_os::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers)
        .await?;
    let session: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
               'id',id,'company_id',company_id,'run_id',run_id,
               'workspace_slug',workspace_slug,'trainer_key',trainer_key,
               'trainer_revision',trainer_revision,'trainer_policy_digest',trainer_policy_digest,
               'student_prompt_receipt_digest',student_prompt_receipt_digest,
               'teacher_prompt_receipt_digest',teacher_prompt_receipt_digest,
               'dataset_evidence_digest',dataset_evidence_digest,'request_digest',request_digest,
               'authenticated_actor',authenticated_actor,'status',status,
               'cleanup_state',cleanup_state,'outcome',outcome,
               'cancel_requested_at',cancel_requested_at,
               'workspace_release_state',workspace_release_state,
               'workspace_released_at',workspace_released_at,
               'destruction_receipt',destruction_receipt,'terminal_error',terminal_error,
               'created_at',created_at,'started_at',started_at,'finished_at',finished_at)
             FROM company_ttsr_sessions WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| crate::company_os::db_err("read TTSR session", db))?;
    tx.commit()
        .await
        .map_err(|db| crate::company_os::db_err("TTSR session read commit", db))?;
    session
        .map(|value| Json(json!({"session":value.0})))
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "TTSR session not found"))
}
