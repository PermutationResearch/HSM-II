//! Exact, tenant-bound stale-close reconciliation. No old close receipt is rewritten.
use super::*;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Body {
    workspace_id: String,
    ledger_path: String,
    #[serde(default)]
    observation: Option<Observation>,
}
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    intent_id: Uuid,
    lease_id: Uuid,
    generation: i64,
    bead_id: String,
    external_ref: String,
    status: String,
    external_status: String,
    result_digest: String,
}
pub(super) async fn reconcile(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Json(b): Json<Body>,
) -> Result<Json<Value>, ApiError> {
    let result = reconcile_inner(State(st.clone()), Path((c, id)), h, Json(b)).await;
    if let Err(refusal) = &result {
        super::publication::record_boundary_refusal(&st, c, id, "world_repair_reconcile", refusal)
            .await;
    }
    result
}

async fn reconcile_inner(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Json(b): Json<Body>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(&st)?, c)
        .await
        .map_err(db)?;
    super::super::super::bead_outbox::precheck_executor_tx(&mut tx, c, &h).await?;
    let task:Uuid=sqlx::query_scalar("SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2 AND task_id IS NOT NULL AND bead_id IS NOT NULL").bind(c).bind(id).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::CONFLICT,"repair_publication_required","published task and Bead required"))?;
    super::super::super::task_admission::lock_task_admission_scope_tx(&mut tx, c, task)
        .await
        .map_err(db)?;
    let executor =
        super::super::super::bead_outbox::authenticate_executor_tx(&mut tx, c, &h).await?;
    projection_lock_tx(&mut tx, c).await?;
    world_lock_tx(&mut tx, c).await?;
    let ep = episode_tx(&mut tx, c, id).await?;
    if let Some(observation) = &b.observation {
        let current:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_reconciliations WHERE company_id=$1 AND episode_id=$2 AND id=$3 AND enrollment_snapshot=company_world_repair_policy(company_id))").bind(c).bind(id).bind(observation.intent_id).fetch_one(&mut *tx).await.map_err(db)?;
        if !current {
            return Err(refuse(
                StatusCode::CONFLICT,
                "repair_policy_changed",
                "reconciliation enrollment binding changed",
            ));
        }
    }
    let enrolled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_enrollment WHERE company_id=$1 AND publish AND workspace_id=$2 AND ledger_path=$3)").bind(c).bind(&b.workspace_id).bind(&b.ledger_path).fetch_one(&mut *tx).await.map_err(db)?;
    if !enrolled {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "beads_not_enrolled",
            "exact current publishing enrollment required",
        ));
    }
    let (state, terminal_run, generation): (String, Option<Uuid>, i64) = sqlx::query_as(
        "SELECT state,terminal_run_id,terminal_generation FROM tasks WHERE company_id=$1 AND id=$2",
    )
    .bind(c)
    .bind(task)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    let current = ep["generation"]
        .as_i64()
        .ok_or_else(|| db("episode generation absent"))?;
    if let Some(o) = b.observation {
        let intent=sqlx::query("SELECT * FROM company_world_repair_reconciliations WHERE company_id=$1 AND episode_id=$2 AND id=$3 FOR UPDATE").bind(c).bind(id).bind(o.intent_id).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::NOT_FOUND,"reconciliation_not_found","reconciliation intent absent"))?;
        if intent.get::<Uuid, _>("lease_id") != o.lease_id
            || intent.get::<i64, _>("generation") != current
            || o.generation != current
            || intent.get::<String, _>("bead_id") != o.bead_id
            || intent.get::<String, _>("external_ref") != o.external_ref
            || !matches!(o.status.as_str(), "observed" | "ambiguous")
            || o.result_digest.len() != 64
            || !o.result_digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(refuse(
                StatusCode::CONFLICT,
                "reconciliation_identity_mismatch",
                "exact current reconciliation identity and readback digest required",
            ));
        }
        if intent.get::<String, _>("status") == "observed" {
            tx.commit().await.map_err(db)?;
            return Ok(Json(json!({"recorded":false,"status":"observed"})));
        }
        if intent.get::<i64, _>("task_terminal_generation") != generation
            || intent.get::<Option<Uuid>, _>("terminal_run_id") != terminal_run
        {
            return Err(refuse(
                StatusCode::CONFLICT,
                "reconciliation_task_changed",
                "task terminal identity changed",
            ));
        }
        if o.status == "observed" {
            if o.external_status != "open" {
                return Err(refuse(
                    StatusCode::CONFLICT,
                    "reconciliation_readback_required",
                    "governed reopen requires exact open external readback",
                ));
            }
            let live:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND status='running')").bind(c).bind(task).fetch_one(&mut *tx).await.map_err(db)?;
            if live {
                return Err(refuse(
                    StatusCode::CONFLICT,
                    "repair_run_live",
                    "cannot reconcile a live execution",
                ));
            }
            let receipt = super::super::super::tool_catalog::record_governed_receipt_returning_id_tx(
                &mut tx, c, &executor.actor, "authored_world_repair_stale_proof_cancelled",
                "task", &task.to_string(),
                json!({"episode_id":id,"reconciliation_id":o.intent_id,"run_id":terminal_run,"passed":false,"reason":"stale verification proof; governed external reopen observed"}),
                &json!({"origin":"world_repair_executor","actor":executor.actor}),
            ).await?;
            let mut observation = json!(o);
            observation["receipt_id"] = json!(receipt);
            sqlx::query("UPDATE company_world_repair_reconciliations SET status='observed',observation=$3 WHERE company_id=$1 AND id=$2").bind(c).bind(o.intent_id).bind(observation).execute(&mut *tx).await.map_err(db)?;
            sqlx::query("SELECT company_world_repair_apply_reconciliation($1,$2)")
                .bind(c)
                .bind(o.intent_id)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        if o.status != "observed" {
            sqlx::query("UPDATE company_world_repair_reconciliations SET status=$3,observation=$4 WHERE company_id=$1 AND id=$2").bind(c).bind(o.intent_id).bind(&o.status).bind(json!(o)).execute(&mut *tx).await.map_err(db)?;
        }
        let updated = episode_tx(&mut tx, c, id).await?;
        lifecycle_tx(&mut tx,c,"repair_reconciliation",&updated,&executor.actor,PrincipalKind::Agent,json!({"reconciliation_id":o.intent_id,"result_digest":o.result_digest,"external_status":o.external_status})).await?;
        tx.commit().await.map_err(db)?;
        return Ok(Json(
            json!({"recorded":true,"status":o.status,"repair":updated}),
        ));
    }
    let observed:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('intent_id',id,'lease_id',lease_id,'generation',generation,'bead_id',bead_id,'external_ref',external_ref,'status',status) FROM company_world_repair_reconciliations WHERE company_id=$1 AND episode_id=$2 AND generation=$3 AND status='observed' ORDER BY created_at DESC LIMIT 1").bind(c).bind(id).bind(current).fetch_optional(&mut *tx).await.map_err(db)?;
    if state == "blocked" {
        if let Some(reconciliation) = observed {
            tx.commit().await.map_err(db)?;
            return Ok(Json(json!({"reconciliation":reconciliation})));
        }
    }
    let valid: bool = sqlx::query_scalar("SELECT company_world_repair_closeable($1,$2,$3)")
        .bind(c)
        .bind(task)
        .bind(terminal_run)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    if valid || !matches!(state.as_str(), "close_pending" | "done" | "closed") {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_reconciliation_unnecessary",
            "only stale terminal repair work can request governed reopen",
        ));
    }
    let external_ref = format!("companyos-world-repair:{c}:{id}");
    let reconciliation:Value=sqlx::query_scalar("INSERT INTO company_world_repair_reconciliations(company_id,episode_id,generation,task_terminal_generation,terminal_run_id,bead_id,external_ref) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(company_id,episode_id,generation,task_terminal_generation) DO UPDATE SET external_ref=company_world_repair_reconciliations.external_ref RETURNING jsonb_build_object('intent_id',id,'lease_id',lease_id,'generation',generation,'bead_id',bead_id,'external_ref',external_ref,'status',status)").bind(c).bind(id).bind(current).bind(generation).bind(terminal_run).bind(ep["bead_id"].as_str()).bind(external_ref).fetch_one(&mut *tx).await.map_err(db)?;
    sqlx::query("UPDATE company_world_repair_episodes SET stage='reconciliation_required',updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).execute(&mut *tx).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"reconciliation":reconciliation})))
}
