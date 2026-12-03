use super::*;

pub(super) async fn issue_complete_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &QueryEnvelope,
    work: &LockedWork,
    projection: &Projection,
    principal: &AuthenticatedCompanyAgent,
    bead_id: &str,
    run_id: Uuid,
) -> Result<ActionOffer, ApiError> {
    let offer_token = mint_offer_token();
    let expires_at = Utc::now() + Duration::seconds(OFFER_TTL_SECONDS);
    let binding = OfferBinding {
        company_id: envelope.company_id,
        work_id: match envelope.query {
            ControlQuery::GetOperatingContext { work_id } => work_id,
            _ => unreachable!("settlement offers are issued only for operating context"),
        },
        run_id: Some(run_id),
        operation_id: None,
        operation: ControlOperation::SettleWork,
    };
    let input = ActionInputContract::Settlement;
    sqlx::query(
        r#"INSERT INTO company_control_action_offers(
               company_id,token_hash,principal_token_id,principal_id,principal_snapshot,
               work_id,run_id,operation,bead_id,terminal_generation,
               expected_versions,input_contract,issued_at,expires_at
           ) VALUES($1,$2,$3,$4,$5,$6,$7,'settle_work',$8,$9,$10,$11,$12,$13)"#,
    )
    .bind(envelope.company_id)
    .bind(token_hash(&offer_token))
    .bind(principal.principal_token_id)
    .bind(principal.principal_id)
    .bind(&principal.actor)
    .bind(binding.work_id)
    .bind(run_id)
    .bind(bead_id)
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
