//! A safe dispatch plan. The ordinary execution route owns paid admission.
use super::*;

pub(super) async fn dispatch(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let result = dispatch_inner(&st, c, id, &h).await;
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
                        Some(json!({"episode_id":id,"boundary":"world_repair_dispatch"})),
                    )
                    .await;
                }
            }
        }
    }
    result
}

async fn dispatch_inner(
    st: &ConsoleState,
    c: Uuid,
    id: Uuid,
    h: &HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(st)?, c)
        .await
        .map_err(db)?;
    super::publication::precheck_repair_executor_tx(st, &mut tx, c, h).await?;
    let task:Uuid=sqlx::query_scalar("SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2 AND task_id IS NOT NULL").bind(c).bind(id).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::CONFLICT,"repair_publication_required","published canonical task required"))?;
    super::super::super::task_admission::lock_task_admission_scope_tx(&mut tx, c, task)
        .await
        .map_err(db)?;
    let actor = super::publication::authenticate_repair_executor_tx(st, &mut tx, c, h).await?;
    world_lock_tx(&mut tx, c).await?;
    let row=sqlx::query("SELECT e.generation,p.builder_agent_id,a.adapter_type,t.owner_persona,t.state,t.requires_human FROM company_world_repair_episodes e JOIN company_world_repair_enrollment p ON p.company_id=e.company_id JOIN tasks t ON t.company_id=e.company_id AND t.id=e.task_id JOIN company_agents a ON a.company_id=p.company_id AND a.id=p.builder_agent_id AND a.status='active' WHERE e.company_id=$1 AND e.id=$2 AND e.task_id=$3 AND p.observe AND p.publish AND p.unattended AND company_world_repair_policy_current(e.company_id,e.id)").bind(c).bind(id).bind(task).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::FORBIDDEN,"repair_dispatch_policy_required","exact active reviewed unattended builder policy required"))?;
    let builder: Uuid = row.get("builder_agent_id");
    if actor.principal_id != builder
        || row.get::<Option<String>, _>("owner_persona").as_deref()
            != Some(builder.to_string().as_str())
    {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "repair_builder_identity_required",
            "actual authenticated selected builder and canonical assignment required",
        ));
    }
    let generation: i64 = row.get("generation");
    let run:Option<Uuid>=sqlx::query_scalar("SELECT id FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND status IN ('running','deferred') AND company_agent_id=$3 ORDER BY started_at DESC,id DESC LIMIT 1").bind(c).bind(task).bind(builder).fetch_optional(&mut *tx).await.map_err(db)?;
    if let Some(run) = run {
        tx.commit().await.map_err(db)?;
        return Ok(Json(
            json!({"kind":"already_started","task_id":task,"builder_agent_id":builder,"generation":generation,"run_id":run}),
        ));
    }
    if row.get::<String, _>("state") != "open" || row.get::<bool, _>("requires_human") {
        tx.commit().await.map_err(db)?;
        return Ok(Json(
            json!({"kind":"not_runnable","task_id":task,"builder_agent_id":builder,"generation":generation,"reason":"canonical task awaits review or settlement"}),
        ));
    }
    if let Err(reason) = super::super::super::task_admission::check_checkout_admission_tx(
        &mut tx,
        c,
        task,
        &actor.actor,
    )
    .await
    .map_err(db)?
    {
        return Err(refuse(StatusCode::CONFLICT,reason.code(),"canonical task readiness refuses dispatch; ordinary execution admission remains mandatory"));
    }
    let adapter: String = row
        .get::<Option<String>, _>("adapter_type")
        .unwrap_or_default();
    let (kind, path, body) = if adapter.eq_ignore_ascii_case("external") {
        if !cfg!(feature = "external-adapters") {
            return Err(refuse(
                StatusCode::CONFLICT,
                "capability_unavailable",
                "external-adapters is required",
            ));
        }
        let attempt:i64=sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND COALESCE(meta->>'execution_backend','')<>'world_verifier'").bind(c).bind(task).fetch_one(&mut *tx).await.map_err(db)?;
        (
            "external",
            format!("/api/company/companies/{c}/external-adapter/wake"),
            json!({"taskId":task,"companyAgentId":builder,"externalRunId":format!("world-repair:{id}:{generation}:attempt:{}",attempt+1)}),
        )
    } else {
        if !cfg!(feature = "execution-lanes") {
            return Err(refuse(
                StatusCode::CONFLICT,
                "capability_unavailable",
                "execution-lanes is required",
            ));
        }
        (
            "native",
            format!("/api/company/tasks/{task}/execute-worker"),
            json!({"risk_level":"high","ralph_iterations":1}),
        )
    };
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"kind":kind,"method":"POST","path":path,"body":body,"task_id":task,"builder_agent_id":builder,"generation":generation}),
    ))
}
