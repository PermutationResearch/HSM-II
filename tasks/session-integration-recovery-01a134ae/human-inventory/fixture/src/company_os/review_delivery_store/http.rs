use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewBody {
    review_map_id: Uuid,
    summary: String,
    findings: Vec<OutboundFinding>,
    destination: DeliveryDestination,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalBody {
    approval_key: Uuid,
    payload_digest: String,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptBody {
    attempt_key: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PromotionBody {
    finding_outcome_id: Uuid,
    promotion_key: Uuid,
    reason: String,
}

fn api_error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error":message.into()})))
}

fn principal_token_id(governance: &Value) -> Result<Uuid, (StatusCode, Json<Value>)> {
    governance
        .pointer("/identity/principal_token_id")
        .or_else(|| governance.get("principal_token_id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            api_error(
                StatusCode::UNAUTHORIZED,
                "authenticated principal token identity is required",
            )
        })
}

fn principal_token(headers: &HeaderMap) -> Result<&str, (StatusCode, Json<Value>)> {
    headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            api_error(
                StatusCode::UNAUTHORIZED,
                "authenticated principal bearer is required",
            )
        })
}

async fn admitted_artifact(
    state: &ConsoleState,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: (Uuid, Uuid, Uuid, Uuid),
) -> Result<ReviewArtifact, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admission.require_company(scope.0)?;
    authorize_artifact_read(pool, headers, scope.0, scope.1, scope.2, scope.3).await
}

pub fn router() -> Router<ConsoleState> {
    let base = "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/deliveries";
    Router::new()
        .route(base, post(post_preview))
        .route(&format!("{base}/:batch_id/approve"), post(post_approve))
        .route(&format!("{base}/:batch_id/send"), post(post_send))
        .route(
            &format!("{base}/:batch_id/synchronize"),
            post(post_synchronize),
        )
        .route(
            &format!("{base}/:batch_id/promote-task"),
            post(post_promote_task),
        )
}

async fn post_preview(
    State(state): State<ConsoleState>,
    Path(scope): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PreviewBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let artifact = admitted_artifact(&state, &headers, &admission, scope).await?;
    let pool = state.company_db.as_ref().unwrap();
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, scope.0, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let stored: Option<(Uuid, String, String, String, String, SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT projection_id,patch_digest,manifest_digest,map_digest,company_review_jsonb_digest(review_map),manifest,review_map FROM company_review_maps WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND id=$4 AND review_artifact_id=$5",
    )
    .bind(scope.0).bind(scope.1).bind(scope.2).bind(body.review_map_id).bind(scope.3)
    .fetch_optional(&mut *tx).await.map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let (
        projection_id,
        patch_digest,
        manifest_digest,
        map_digest,
        recomputed_map_digest,
        manifest,
        review_map,
    ) = stored.ok_or_else(|| {
        api_error(
            StatusCode::CONFLICT,
            "review map not found in exact artifact scope",
        )
    })?;
    let (manifest, review_map) = validate_stored_map(
        &artifact,
        body.review_map_id,
        projection_id,
        &patch_digest,
        &manifest_digest,
        &map_digest,
        &recomputed_map_digest,
        manifest.0,
        review_map.0,
    )
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    let connector = current_identity_tx(&mut tx, scope.0, &body.destination)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    let preview = build_delivery_preview(
        artifact.id,
        body.review_map_id,
        &patch_digest,
        &map_digest,
        &manifest,
        &review_map,
        &body.summary,
        body.findings,
        body.destination,
        connector,
    )
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    let id = persist_delivery_preview_tx(&mut tx, &artifact, &preview, &actor)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    record_governed_receipt_tx(
        &mut tx,
        scope.0,
        &actor,
        "review_delivery_preview_created",
        "review_delivery_batch",
        &id.to_string(),
        json!({"artifact_id":scope.3,"payload_digest":preview.payload_digest}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(json!({"delivery_batch_id":id,"preview":preview})))
}

async fn post_approve(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact, batch)): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ApprovalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admitted_artifact(&state, &headers, &admission, (company, task, run, artifact)).await?;
    let pool = state.company_db.as_ref().unwrap();
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    let scoped = batch_tx(&mut tx, company, batch)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    if scoped.task_id != task || scoped.run_id != run || scoped.review_artifact_id != artifact {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "delivery batch is outside the exact artifact scope",
        ));
    }
    let id = approve_delivery_tx(
        &mut tx,
        company,
        batch,
        body.approval_key,
        &body.payload_digest,
        token_id,
        token,
        &actor,
        &body.reason,
    )
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    record_governed_receipt_tx(
        &mut tx,
        company,
        &actor,
        "review_delivery_approved",
        "review_delivery_approval",
        &id.to_string(),
        json!({"artifact_id":artifact,"batch_id":batch,"payload_digest":body.payload_digest}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"approval_id":id,"external_effect_approved":true,"payload_digest":body.payload_digest,"approved_by":actor}),
    ))
}

async fn post_send(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact, batch)): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<AttemptBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admitted_artifact(&state, &headers, &admission, (company, task, run, artifact)).await?;
    let pool = state.company_db.as_ref().unwrap();
    let mut read = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut read, company, SCOPE_TASKS).await?;
    revalidate_mutation_admission_tx(&mut read, &headers, &admission, SCOPE_TASKS).await?;
    let batch_row = batch_tx(&mut read, company, batch)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    if batch_row.task_id != task
        || batch_row.run_id != run
        || batch_row.review_artifact_id != artifact
    {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "delivery batch is outside the exact artifact scope",
        ));
    }
    read.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let mut connector = configured_connector(
        pool,
        company,
        &batch_row.destination.0,
        &batch_row.connector.0,
    )
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    let mut claim = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut claim, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut claim, &headers, &admission, SCOPE_TASKS).await?;
    let (claimed_batch, attempt_id, durable) =
        claim_delivery_tx(&mut claim, company, batch, body.attempt_key)
            .await
            .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    claim
        .commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let receipt = match durable {
        Some(receipt) => receipt,
        None => deliver_claimed_batch(
            pool,
            company,
            batch,
            claimed_batch,
            attempt_id.expect("a new delivery claim has an attempt id"),
            &mut connector,
        )
        .await
        .map_err(|error| api_error(StatusCode::BAD_GATEWAY, error))?,
    };
    let mut receipt_record = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    record_governed_receipt_tx(
        &mut receipt_record,
        company,
        &actor,
        "review_delivery_sent",
        "review_delivery_batch",
        &batch.to_string(),
        json!({"artifact_id":artifact,"provider":receipt.provider,"remote_id":receipt.remote_id}),
        &governance,
    )
    .await?;
    receipt_record
        .commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"receipt":receipt,"connector_only":true,"browser_token_authority":false}),
    ))
}

async fn post_synchronize(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact, batch)): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admitted_artifact(&state, &headers, &admission, (company, task, run, artifact)).await?;
    let pool = state.company_db.as_ref().unwrap();
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let row = batch_tx(&mut tx, company, batch)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    if row.task_id != task || row.run_id != run || row.review_artifact_id != artifact {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "delivery batch is outside the exact artifact scope",
        ));
    }
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let mut connector = configured_connector(pool, company, &row.destination.0, &row.connector.0)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    let mut claim = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut claim, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut claim, &headers, &admission, SCOPE_TASKS).await?;
    let (claim_id, claimed_batch, receipt) = claim_sync_tx(&mut claim, company, batch, &actor)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    claim
        .commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let resolution = synchronize_claimed_delivery(
        pool,
        company,
        batch,
        claim_id,
        claimed_batch,
        receipt,
        &actor,
        &mut connector,
    )
    .await
    .map_err(|error| api_error(StatusCode::BAD_GATEWAY, error))?;
    let mut receipt_tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    record_governed_receipt_tx(&mut receipt_tx, company, &actor, "review_delivery_synchronized", "review_delivery_batch", &batch.to_string(), json!({"artifact_id":artifact,"acknowledged":resolution.acknowledged,"resolved":resolution.resolved}), &governance).await?;
    receipt_tx
        .commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"resolution":resolution,"task_mutation_authority":false}),
    ))
}

async fn post_promote_task(
    State(state): State<ConsoleState>,
    Path((company, task, run, artifact, batch)): Path<(Uuid, Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PromotionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admitted_artifact(&state, &headers, &admission, (company, task, run, artifact)).await?;
    let pool = state.company_db.as_ref().unwrap();
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    lock_mutation_authority_tx(&mut tx, company, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let token_id = principal_token_id(&governance)?;
    let token = principal_token(&headers)?;
    let scoped = batch_tx(&mut tx, company, batch)
        .await
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    if scoped.task_id != task || scoped.run_id != run || scoped.review_artifact_id != artifact {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "delivery batch is outside the exact artifact scope",
        ));
    }
    let created_task = promote_unresolved_finding_tx(
        &mut tx,
        company,
        batch,
        body.finding_outcome_id,
        body.promotion_key,
        token_id,
        token,
        &actor,
        &body.reason,
    )
    .await
    .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    record_governed_receipt_tx(&mut tx, company, &actor, "review_finding_promoted_to_task", "task", &created_task.to_string(), json!({"artifact_id":artifact,"batch_id":batch,"finding_outcome_id":body.finding_outcome_id}), &governance).await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"task_id":created_task,"explicit_human_promotion":true,"source_finding_outcome_id":body.finding_outcome_id}),
    ))
}
