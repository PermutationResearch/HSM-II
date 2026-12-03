use super::*;

pub(super) async fn issue_reconciliation_offer_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &QueryEnvelope,
    work: &LockedWork,
    operation: &StoredOperationStatus,
    projection: &Projection,
    principal: &AuthenticatedCompanyAgent,
) -> Result<ActionOffer, ApiError> {
    let offer_token = mint_offer_token();
    let expires_at = Utc::now() + Duration::seconds(OFFER_TTL_SECONDS);
    let binding = OfferBinding {
        company_id: envelope.company_id,
        work_id: operation.task_id,
        run_id: operation.run_id,
        operation_id: Some(operation.id),
        operation: ControlOperation::RecoverOrReconcile,
    };
    let input = ActionInputContract::Reconciliation;
    sqlx::query(
        r#"INSERT INTO company_control_action_offers(
               company_id,token_hash,principal_token_id,principal_id,principal_snapshot,
               work_id,run_id,operation,operation_id,bead_id,terminal_generation,
               expected_versions,input_contract,issued_at,expires_at
           ) VALUES(
               $1,$2,$3,$4,$5,$6,$7,'recover_or_reconcile',$8,$9,$10,$11,$12,$13,$14
           )"#,
    )
    .bind(envelope.company_id)
    .bind(token_hash(&offer_token))
    .bind(principal.principal_token_id)
    .bind(principal.principal_id)
    .bind(&principal.actor)
    .bind(operation.task_id)
    .bind(operation.run_id)
    .bind(operation.id)
    .bind(&operation.bead_id)
    .bind(work.terminal_generation)
    .bind(SqlxJson(
        serde_json::to_value(&projection.versions).map_err(internal)?,
    ))
    .bind(SqlxJson(serde_json::to_value(&input).map_err(internal)?))
    .bind(projection.versions.evaluated_at)
    .bind(expires_at)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(ActionOffer {
        offer_token,
        binding,
        expected: projection.versions.clone(),
        expires_at,
        input,
    })
}

pub(super) async fn reconciliation_offers_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &QueryEnvelope,
    work: &LockedWork,
    operation: &StoredOperationStatus,
    projection: &Projection,
    principal: &AuthenticatedCompanyAgent,
) -> Result<Vec<ActionOffer>, ApiError> {
    if operation.status != "reconciliation_required" {
        return Ok(Vec::new());
    }
    Ok(vec![
        issue_reconciliation_offer_tx(tx, envelope, work, operation, projection, principal).await?,
    ])
}
