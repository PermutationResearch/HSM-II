//! Task-to-human relevance binding. The initiating human is captured from the
//! verified principal on create; an existing task can be explicitly bound by
//! its human subject or a human company owner/admin.

use super::super::work_package_governance::SCOPE_TASKS;
use super::*;
use axum::routing::post;

pub(super) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/tasks/:task_id/human-preference-subject",
        post(bind_existing_task),
    )
}

#[derive(Deserialize)]
struct BindTaskBody {
    membership_id: Uuid,
}

async fn bind_existing_task(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<BindTaskBody>,
) -> Result<Json<Value>, ApiError> {
    admission.require_company(company_id)?;
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("human subject bind begin", e))?;
    bind_tenant(&mut tx, company_id).await?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = governance["principal_token_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"human principal token required"})),
            )
        })?;
    if !human_reviewer_tx(&mut tx, company_id, body.membership_id, token_id).await? {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"human subject binding denied"})),
        ));
    }
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE company_id=$1 AND id=$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("human subject task", e))?;
    if !exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"task not found"})),
        ));
    }
    let current: Option<Uuid> = sqlx::query_scalar(
        "SELECT membership_id FROM company_task_human_subjects WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("human subject current", e))?;
    if let Some(current) = current {
        if current != body.membership_id {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"task already bound to another human"})),
            ));
        }
        return Ok(Json(json!({"task_id":task_id,"membership_id":current})));
    }
    sqlx::query("INSERT INTO company_task_human_subjects(task_id,company_id,membership_id) VALUES($1,$2,$3)")
        .bind(task_id).bind(company_id).bind(body.membership_id).execute(&mut *tx).await
        .map_err(|e| db_err("human subject bind", e))?;
    record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "human_preference_subject_bound",
        "task",
        &task_id.to_string(),
        json!({"membership_id":body.membership_id}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("human subject bind commit", e))?;
    Ok(Json(
        json!({"task_id":task_id,"membership_id":body.membership_id}),
    ))
}

/// Bind a new task to the authenticated human who created it, or inherit its
/// parent's human subject. The caller owns the task transaction and receipt.
pub(crate) async fn bind_task_subject_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    parent_task_id: Option<Uuid>,
    governance: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    let inherited = inherited_subject_tx(tx, company_id, parent_task_id).await?;
    let own: Option<Uuid> = if inherited.is_none() {
        if let Some(token_id) = governance["principal_token_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            sqlx::query_scalar("SELECT m.id FROM company_principal_tokens t JOIN company_human_memberships m ON m.id=t.principal_id AND m.company_id=t.company_id WHERE t.company_id=$1 AND t.id=$2 AND t.principal_kind='human_membership' AND t.status='active' AND m.status='active'")
                .bind(company_id).bind(token_id).fetch_optional(&mut **tx).await?
        } else {
            None
        }
    } else {
        None
    };
    if let Some(membership_id) = inherited.or(own) {
        sqlx::query("INSERT INTO company_task_human_subjects(task_id,company_id,membership_id) VALUES($1,$2,$3)")
            .bind(task_id).bind(company_id).bind(membership_id).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn inherited_subject_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_task_id: Option<Uuid>,
) -> Result<Option<Uuid>, sqlx::Error> {
    let Some(parent_id) = parent_task_id else {
        return Ok(None);
    };
    sqlx::query_scalar(
        "SELECT membership_id FROM company_task_human_subjects WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(parent_id)
    .fetch_optional(&mut **tx)
    .await
}

/// Direct child-task writers use this in the same transaction as their task
/// insert. The parent is the only source of the human subject.
pub(crate) async fn inherit_task_subject_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    parent_task_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    if let Some(membership_id) = inherited_subject_tx(tx, company_id, Some(parent_task_id)).await? {
        sqlx::query("INSERT INTO company_task_human_subjects(task_id,company_id,membership_id) VALUES($1,$2,$3)")
            .bind(task_id).bind(company_id).bind(membership_id).execute(&mut **tx).await?;
    }
    Ok(())
}
