//! Prepare only the selected builder's governed claim; never impersonate an agent.
use super::*;

pub(super) async fn prepare(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Json(b): Json<WorldRepairPublicationBegin>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let result = prepare_inner(&st, c, id, &h, b).await;
    if let Err(refusal) = &result {
        if let Ok(p) = pool(&st) {
            if let Ok(mut tx) = company_os_core::database::begin_tenant_transaction(p, c).await {
                let task: Option<Uuid> = sqlx::query_scalar("SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2")
                    .bind(c).bind(id).fetch_optional(&mut *tx).await.ok().flatten().flatten();
                drop(tx);
                if let Some(task) = task {
                    super::super::super::http_worker::record_dispatch_refusal(
                        &st,
                        c,
                        task,
                        None,
                        hsm_agent_runtime::RuntimeSurface::Console,
                        refusal.0,
                        &refusal.1 .0,
                        Some(json!({"episode_id":id,"boundary":"world_repair_claim"})),
                    )
                    .await;
                }
            }
        }
    }
    result
}

async fn prepare_inner(
    st: &ConsoleState,
    c: Uuid,
    id: Uuid,
    h: &HeaderMap,
    b: WorldRepairPublicationBegin,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(st)?, c)
        .await
        .map_err(db)?;
    publication::precheck_repair_executor_tx(st, &mut tx, c, h).await?;
    let task: Uuid = sqlx::query_scalar("SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2 AND task_id IS NOT NULL AND bead_id IS NOT NULL")
        .bind(c).bind(id).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::CONFLICT,"repair_publication_required","published task and Bead required"))?;
    super::super::super::task_admission::lock_task_admission_scope_tx(&mut tx, c, task)
        .await
        .map_err(db)?;
    // Pre-lock the same capacity scope that canonical claim eligibility uses,
    // before identity/world locks. Eligibility itself remains authoritative.
    super::super::super::company_capacity::lock_company_capacity_tx(&mut tx, c, task)
        .await
        .map_err(db)?;
    let actor = publication::authenticate_repair_executor_tx(st, &mut tx, c, h).await?;
    world_lock_tx(&mut tx, c).await?;
    let ep = episode_tx(&mut tx, c, id).await?;
    let eligible: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_enrollment e JOIN tasks t ON t.company_id=e.company_id AND t.id=$2 WHERE e.company_id=$1 AND e.observe AND e.publish AND e.unattended AND e.builder_agent_id=$3 AND e.decision_receipt_id IS NOT NULL AND e.workspace_id=$4 AND e.ledger_path=$5 AND t.owner_persona=e.builder_agent_id::text AND company_world_repair_policy_current(e.company_id,$6))")
        .bind(c).bind(task).bind(actor.principal_id).bind(&b.workspace_id).bind(&b.ledger_path).bind(id).fetch_one(&mut *tx).await.map_err(db)?;
    if !eligible || ep["task_id"].as_str() != Some(task.to_string().as_str()) {
        return Err(refuse(StatusCode::FORBIDDEN,"repair_builder_policy_required","exact reviewed builder principal, task assignment and current unattended publishing policy required"));
    }
    let bead = ep["bead_id"]
        .as_str()
        .ok_or_else(|| db("repair Bead absent"))?;
    let generation = ep["generation"]
        .as_i64()
        .ok_or_else(|| db("repair generation absent"))?;
    let key = format!("world-repair-claim:{id}:{generation}");
    // A transient missing sync/capacity gate must not consume the durable
    // generation key. Exact existing operations still replay normally.
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_bead_outbox_operations WHERE company_id=$1 AND idempotency_key=$2)")
        .bind(c).bind(&key).fetch_one(&mut *tx).await.map_err(db)?;
    if !exists {
        let eligibility = super::super::super::claim_preparation::ClaimEligibilityRequest {
            company_id: c,
            task_id: task,
            bead_id: bead,
            actor: &actor.actor,
            principal_token_id: actor.principal_token_id,
            principal_id: actor.principal_id,
            selection_decision_id: None,
        };
        if let Err(error) = super::super::super::claim_preparation::evaluate_claim_eligibility_tx(
            &mut tx,
            eligibility,
        )
        .await
        {
            // The outer handler appends a task refusal after rollback, while
            // a later tick can re-evaluate fresh evidence using this same key.
            let _ = tx.rollback().await;
            return Err(super::super::super::flywheel_selector::claim_preparation_error(error));
        }
    }
    let outcome = super::super::super::claim_preparation::prepare_claim_tx(
        &mut tx,
        super::super::super::claim_preparation::ClaimPreparationRequest {
            company_id: c,
            task_id: task,
            bead_id: bead,
            idempotency_key: &key,
            actor: &actor.actor,
            principal_token_id: actor.principal_token_id,
            principal_id: actor.principal_id,
            principal_token: Some(&actor.principal_token),
            selection_decision_id: None,
            not_after: None,
        },
    )
    .await;
    if let Err(error) = outcome {
        // Wall-clock authority/evidence can expire after preflight despite
        // retained database locks. Never commit a keyed refusal that would
        // prevent this generation from recovering on a later worker tick.
        // The outer handler records the durable task refusal after rollback.
        let _ = tx.rollback().await;
        return Err(super::super::super::flywheel_selector::claim_preparation_error(error));
    }
    if let Ok(prepared) = &outcome {
        sqlx::query("INSERT INTO company_world_repair_claim_bindings(company_id,operation_id,episode_id,generation,builder_agent_id,enrollment_snapshot) VALUES($1,$2,$3,$4,$5,company_world_repair_policy($1)) ON CONFLICT DO NOTHING")
            .bind(c).bind(prepared.operation.id).bind(id).bind(generation).bind(actor.principal_id).execute(&mut *tx).await.map_err(db)?;
        let current: bool = sqlx::query_scalar("SELECT company_world_repair_claim_current($1,$2)")
            .bind(c)
            .bind(prepared.operation.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        if !current {
            return Err(refuse(
                StatusCode::CONFLICT,
                "repair_claim_stale",
                "claim is bound to another repair policy or generation",
            ));
        }
    }
    let (status, Json(mut response)) =
        super::super::super::flywheel_selector::finish_claim_preparation(tx, outcome).await?;
    response["builder_agent_id"] = json!(actor.principal_id);
    response["builder_actor"] = json!(actor.actor);
    response["generation"] = json!(generation);
    response["external_ref"] = json!(format!("companyos-world-repair:{c}:{id}"));
    Ok((status, Json(response)))
}
