//! Verification reads pinned sources/state/clock and buffers all evaluator writes.
use super::super::super::run_status::RunStatus;
use super::*;

pub(super) async fn candidate(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Extension(a): Extension<VerifiedMutationAdmission>,
    bound: Option<Extension<super::super::super::run_capability_actions::VerifiedBoundMcpContext>>,
    Json(b): Json<WorldRepairCandidate>,
) -> Result<Json<Value>, ApiError> {
    let context = bound
        .ok_or_else(|| {
            refuse(
                StatusCode::FORBIDDEN,
                "repair_run_required",
                "an admitted builder task/run must bind the candidate",
            )
        })?
        .0;
    let (mut tx, p, governance) =
        tools_mutation_tx_for_task(&st, c, &h, &a, context.task_id).await?;
    let ep = episode_tx(&mut tx, c, id).await?;
    let task = ep["task_id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
    if context.company_id != c || context.task_id != task || task.is_none() {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "repair_run_mismatch",
            "candidate must come from this repair task",
        ));
    }
    let live:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2 AND task_id=$3 AND status='running')").bind(c).bind(context.run_id).bind(task).fetch_one(&mut *tx).await.map_err(db)?;
    if !live {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_run_not_live",
            "builder run is no longer running",
        ));
    }
    let row = fetch_version_tx(&mut tx, c, b.version_id, false).await?;
    if row.get::<String, _>("name") != ep["name"].as_str().unwrap_or("")
        || row
            .get::<Option<Uuid>, _>("repairs_version_id")
            .map(|v| v.to_string())
            .as_deref()
            != ep["failed_version_id"].as_str()
        || row.get::<String, _>("proposed_by") != p.actor
        || row.get::<String, _>("status") != "pending_review"
    {
        return Err(refuse(StatusCode::CONFLICT,"repair_candidate_mismatch","pending checked proposal must repair the exact failure version and come from the builder"));
    }
    let examples: Vec<Example> = serde_json::from_value(row.get("examples")).map_err(db)?;
    let regression = examples.get(b.regression_index).ok_or_else(|| {
        refuse(
            StatusCode::BAD_REQUEST,
            "regression_missing",
            "candidate regression index is absent",
        )
    })?;
    let original = load_context(&mut tx, c, id).await?;
    if regression.expect.is_none()
        || regression.expect_error.is_some()
        || json!(regression.args) != original["args"]
        || json!(regression.state) != original["state"]
        || regression.now_ms != original["now_ms"].as_i64()
    {
        return Err(refuse(
            StatusCode::CONFLICT,
            "regression_context_mismatch",
            "regression must use retained exact args/state/clock and successful expected result",
        ));
    }
    sqlx::query("UPDATE company_world_repair_episodes SET candidate_version_id=$3,regression_index=$4,verification_id=NULL,verifier_run_id=NULL,stage='awaiting_human',updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).bind(b.version_id).bind(b.regression_index as i32).execute(&mut *tx).await.map_err(db)?;
    let repair = episode_tx(&mut tx, c, id).await?;
    super::super::super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        c,
        &p.actor,
        "world_repair_candidate_bound",
        "world_repair",
        &id.to_string(),
        json!({"version_id":b.version_id,"regression_index":b.regression_index,"task_id":task,"run_id":context.run_id}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"repair":repair})))
}
async fn load_context(
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    id: Uuid,
) -> Result<Value, ApiError> {
    sqlx::query_scalar("SELECT f.context FROM company_world_failure_context f JOIN company_world_repair_intake i USING(company_id,source_event_id) WHERE i.company_id=$1 AND i.episode_id=$2 ORDER BY i.created_at LIMIT 1").bind(c).bind(id).fetch_optional(&mut **tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::CONFLICT,"context_unavailable","retained reproduction is unavailable"))
}
pub(super) fn pinned_heads(context: &Value) -> Result<Vec<HeadRow>, ApiError> {
    context["heads"]
        .as_array()
        .ok_or_else(|| db("retained heads missing"))?
        .iter()
        .map(|v| {
            Ok(HeadRow {
                name: v["name"]
                    .as_str()
                    .ok_or_else(|| db("head name missing"))?
                    .into(),
                version_id: serde_json::from_value(v["version_id"].clone()).map_err(db)?,
                version: 0,
                source: v["source"]
                    .as_str()
                    .ok_or_else(|| db("head source missing"))?
                    .into(),
                examples: serde_json::from_value(v["examples"].clone()).map_err(db)?,
            })
        })
        .collect()
}
/// No database effects occur in this evaluator. Caller persists report and canonical run evidence.
fn evaluate(
    context: &Value,
    name: &str,
    source: &str,
    examples: &[Example],
    index: usize,
) -> Result<Value, ApiError> {
    let heads = pinned_heads(context)?;
    let original = build_world(&heads, None)?;
    let regression = examples
        .get(index)
        .ok_or_else(|| db("retained regression absent"))?;
    let old = original.run_example(name, index, regression);
    let check = original.check(source, examples);
    let mut replacement: Vec<(String, Vec<Example>)> = heads
        .iter()
        .filter(|h| h.name != name)
        .map(|h| (h.source.clone(), h.examples.clone()))
        .collect();
    replacement.push((source.into(), examples.to_vec()));
    let candidate_world = World::load(replacement).map_err(db)?;
    let new = candidate_world.run_example(name, index, regression);
    let preserved: Vec<_> = original
        .examples_of(name)
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(|(i, e)| candidate_world.run_example(name, i, e))
        .collect();
    let passed = !old.ok
        && new.ok
        && check.ok
        && regression.expect.is_some()
        && regression.expect_error.is_none()
        && preserved.iter().all(|e| e.ok);
    Ok(
        json!({"schema":"company_os.world_repair_verification.v1","passed":passed,"old_regression":old,"candidate_regression":new,"dependent_checks":check,"preserved_original_examples":preserved,"buffered_writes_only":true}),
    )
}
pub(super) async fn verify(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Extension(a): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let result = verify_inner(State(st.clone()), Path((c, id)), h, Extension(a)).await;
    if let Err(refusal) = &result {
        if let Ok(pool) = pool(&st) {
            if let Ok(mut tx) = company_os_core::database::begin_tenant_transaction(pool, c).await {
                let task:Option<Uuid>=sqlx::query_scalar("SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2").bind(c).bind(id).fetch_optional(&mut *tx).await.ok().flatten().flatten();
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
                        Some(json!({"episode_id":id,"execution_backend":"world_verifier"})),
                    )
                    .await;
                } else {
                    super::super::super::http_worker::record_governance_refusal(
                        &st,
                        c,
                        "world-repair-verifier",
                        "world_repair_verification_refused",
                        "episode",
                        id.to_string(),
                        refusal.0,
                        &refusal.1 .0,
                    )
                    .await;
                }
            }
        }
    }
    result
}

async fn verify_inner(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Extension(a): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    if !cfg!(feature = "execution-lanes") {
        return Err(refuse(
            StatusCode::CONFLICT,
            "capability_unavailable",
            "execution-lanes is required for canonical verification",
        ));
    }

    let mut lookup = read_tx(pool(&st)?, c, &h).await?;
    // Resolve the join without locking the episode, then follow canonical task -> policy -> world order.
    let task:Uuid=sqlx::query_scalar("SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2 AND task_id IS NOT NULL").bind(c).bind(id).fetch_optional(&mut *lookup).await.map_err(db)?.ok_or_else(||refuse(StatusCode::CONFLICT,"repair_task_required","published canonical task required"))?;
    lookup.commit().await.map_err(db)?;
    let (mut tx, p, g) = tools_mutation_tx_for_task(&st, c, &h, &a, Some(task)).await?;
    if !super::super::super::task_admission::lock_task_admission_scope_tx(&mut tx, c, task)
        .await
        .map_err(db)?
    {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            "repair_task_missing",
            "task no longer exists",
        ));
    }
    let capacity =
        super::super::super::company_capacity::lock_company_capacity_tx(&mut tx, c, task)
            .await
            .map_err(db)?;
    if let Some(reason) = super::super::super::company_capacity::admission_refusal(capacity) {
        let refusal = refuse(
            StatusCode::CONFLICT,
            reason,
            "company policy, budget or capacity refuses verification",
        );
        drop(tx);

        return Err(refusal);
    }
    world_lock_tx(&mut tx, c).await?;
    let enrolled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_enrollment WHERE company_id=$1 AND observe AND publish) AND company_world_repair_policy_current($1,$2)").bind(c).bind(id).fetch_one(&mut *tx).await.map_err(db)?;
    if !enrolled {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "beads_not_enrolled",
            "current exact observed/publishing repair policy is required before verification",
        ));
    }
    let replay:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('verification_id',e.verification_id,'run_id',e.verifier_run_id,'passed',v.passed,'report_sha256',v.report_sha256,'report',v.report,'replayed',true) FROM company_world_repair_episodes e JOIN company_world_repair_verifications v ON v.company_id=e.company_id AND v.id=e.verification_id JOIN agent_runs r ON r.company_id=e.company_id AND r.id=e.verifier_run_id WHERE e.company_id=$1 AND e.id=$2 AND v.generation=e.generation AND r.status IN ('settlement_pending','success') AND company_world_repair_closeable(e.company_id,e.task_id,e.verifier_run_id)").bind(c).bind(id).fetch_optional(&mut *tx).await.map_err(db)?;
    if let Some(result) = replay {
        tx.commit().await.map_err(db)?;
        return Ok(Json(result));
    }
    // Human review may race the builder's completion callback. Its live run
    // must finish through ordinary settlement before verifier admission.
    let running: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND status='running')")
        .bind(c).bind(task).fetch_one(&mut *tx).await.map_err(db)?;
    if running {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_builder_running",
            "finish the active repair builder before admitting verification",
        ));
    }
    let accepted:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_episodes e JOIN company_world_versions v ON v.company_id=e.company_id AND v.id=e.candidate_version_id JOIN company_world_heads h ON h.company_id=e.company_id AND h.name=e.name WHERE e.company_id=$1 AND e.id=$2 AND e.stage NOT IN ('closed','disposition') AND v.status='accepted' AND h.status='active' AND h.version_id=v.id)").bind(c).bind(id).fetch_one(&mut *tx).await.map_err(db)?;
    if !accepted {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_human_acceptance_required",
            "human-accepted active candidate required",
        ));
    }
    let agent:Option<(Uuid,String)>=sqlx::query_as("SELECT a.id,a.name FROM agent_runs r JOIN company_agents a ON a.company_id=r.company_id AND a.id=r.company_agent_id WHERE r.company_id=$1 AND r.task_id=$2 AND a.status='active' AND COALESCE(r.meta->>'execution_backend','')<>'world_verifier' ORDER BY r.started_at DESC LIMIT 1").bind(c).bind(task).fetch_optional(&mut *tx).await.map_err(db)?;
    let (agent_id, agent_name) = agent.ok_or_else(|| {
        refuse(
            StatusCode::CONFLICT,
            "repair_accountable_agent_required",
            "active accountable builder agent required",
        )
    })?;
    // Exact human acceptance is the authority to release this repair's human wait, not an old builder token.
    apply_change_tx(
        &mut tx,
        task,
        c,
        TaskChange::AcceptRepair,
        &p.actor,
        "world_repair_candidate_accepted",
    )
    .await
    .map_err(db)?;
    if let Err(reason) = super::super::super::task_admission::check_checkout_admission_tx(
        &mut tx,
        c,
        task,
        &agent_name,
    )
    .await
    .map_err(db)?
    {
        let refusal = refuse(
            StatusCode::CONFLICT,
            reason.code(),
            "fresh deterministic verification admission refused",
        );
        drop(tx);

        return Err(refusal);
    }
    let run = Uuid::new_v4();
    apply_change_tx(
        &mut tx,
        task,
        c,
        TaskChange::ClaimVerifier(&agent_name),
        &p.actor,
        "world_repair_verification_admitted",
    )
    .await
    .map_err(db)?;
    use crate::company_os::runtime_composition;
    sqlx::query(
        "INSERT INTO agent_runs(id,company_id,task_id,company_agent_id,external_system,status,meta)
         VALUES($1,$2,$3,$4,'hsm_auto','running',$5)",
    )
    .bind(run)
    .bind(c)
    .bind(task)
    .bind(agent_id)
    .bind(json!({
        "execution_backend": "world_verifier",
        "task_lifecycle_authority": "canonical",
        "zero_model": true,
        "episode_id": id,
        "actor": p.actor,
        "runtime_composition_schema": runtime_composition::SCHEMA,
        "runtime_composition_digest": runtime_composition::current().digest,
    }))
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    sqlx::query("INSERT INTO task_run_snapshots(task_id,company_id,run_id,run_status,tool_calls,log_tail) VALUES($1,$2,$3,'running',0,'Deterministic pinned world verification') ON CONFLICT(task_id) DO UPDATE SET run_id=EXCLUDED.run_id,run_status='running',finished_at=NULL,tool_calls=0,log_tail=EXCLUDED.log_tail,dispatch_generation=NULL").bind(task).bind(c).bind(run).execute(&mut *tx).await.map_err(db)?;
    super::super::super::tool_catalog::record_governed_receipt_tx(&mut tx,c,&p.actor,"authored_world_repair_verification_admitted","task",&task.to_string(),json!({"run_id":run,"episode_id":id,"accountable_agent_id":agent_id,"zero_model":true,"capacity_checked":true,"task_admission_checked":true}),&g).await?;
    let mut result = match verify_tx(&mut tx, c, id).await {
        Ok(result) => result,
        Err(refusal) => {
            drop(tx);

            return Err(refusal);
        }
    };
    let passed = result["passed"].as_bool().unwrap_or(false);
    sqlx::query(
        "UPDATE company_world_repair_episodes SET verifier_run_id=$3 WHERE company_id=$1 AND id=$2",
    )
    .bind(c)
    .bind(id)
    .bind(run)
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    let status = if passed {
        RunStatus::SettlementPending
    } else {
        RunStatus::Error
    };
    sqlx::query(
        "UPDATE agent_runs SET status=$3, summary='Deterministic pinned world verification completed', \
         finished_at=CASE WHEN $5 THEN now() ELSE NULL END, meta=meta || $4 \
         WHERE company_id=$1 AND id=$2 AND status='running'",
    )
    .bind(c)
    .bind(run)
    .bind(status.as_str())
    .bind(json!({"verification_id":result["verification_id"],"report_sha256":result["report_sha256"]}))
    .bind(status.is_finished())
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    super::super::super::tool_catalog::record_governed_receipt_tx(&mut tx,c,&p.actor,"authored_world_repair_verification_completed","task",&task.to_string(),json!({"run_id":run,"episode_id":id,"verification_id":result["verification_id"],"report_sha256":result["report_sha256"],"passed":passed,"zero_model":true}),&g).await?;
    if passed {
        super::super::super::task_terminal_settlement::stage_settlement_pending_snapshot_tx(
            &mut tx, c, task, run, None,
        )
        .await
        .map_err(db)?;
        super::super::super::bead_correlation::stamp_linked_successes_tx(
            &mut tx, c, task, run, &p.actor,
        )
        .await
        .map_err(db)?;
        apply_change_tx(
            &mut tx,
            task,
            c,
            TaskChange::StageVerification(run),
            &p.actor,
            "world_repair_verification_passed",
        )
        .await
        .map_err(db)?;
    } else {
        sqlx::query("UPDATE task_run_snapshots SET run_status=$4, finished_at=CASE WHEN $5 THEN now() ELSE NULL END WHERE company_id=$1 AND task_id=$2 AND run_id=$3")
            .bind(c).bind(task).bind(run).bind(status.as_str()).bind(status.is_finished())
            .execute(&mut *tx).await.map_err(db)?;
        apply_change_tx(
            &mut tx,
            task,
            c,
            TaskChange::BlockVerification,
            &p.actor,
            "world_repair_verification_failed",
        )
        .await
        .map_err(db)?;
    }

    let ep = episode_tx(&mut tx, c, id).await?;
    lifecycle_tx(
        &mut tx,
        c,
        "repair_verified",
        &ep,
        &p.actor,
        p.kind,
        json!({"run_id":run,"passed":passed,"report_sha256":result["report_sha256"]}),
    )
    .await?;
    result["run_id"] = json!(run);
    result["canonical_run_required"] = json!(false);
    tx.commit().await.map_err(db)?;
    Ok(Json(result))
}
pub(crate) async fn verify_tx(
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    id: Uuid,
) -> Result<Value, ApiError> {
    let ep = episode_tx(tx, c, id).await?;
    let candidate: Uuid =
        serde_json::from_value(ep["candidate_version_id"].clone()).map_err(|_| {
            refuse(
                StatusCode::CONFLICT,
                "repair_candidate_required",
                "bind a candidate first",
            )
        })?;
    let row = fetch_version_tx(tx, c, candidate, false).await?;
    if row.get::<String, _>("status") != "accepted" {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_human_acceptance_required",
            "candidate requires exact human acceptance",
        ));
    }
    let name = row.get::<String, _>("name");
    let (head_count, head_bytes):(i64,i64)=sqlx::query_as("SELECT count(*),COALESCE(sum(octet_length(v.source)+octet_length(v.examples::text)),0)::bigint FROM company_world_heads h JOIN company_world_versions v ON v.company_id=h.company_id AND v.id=h.version_id WHERE h.company_id=$1 AND h.status='active'").bind(c).fetch_one(&mut **tx).await.map_err(db)?;
    if head_count > 1000 || head_bytes > 64 * 1024 * 1024 {
        return Err(refuse(
            StatusCode::CONFLICT,
            "verification_capacity_refused",
            "complete active world exceeds bounded verification capacity; human review required",
        ));
    }
    let heads = load_heads_tx(tx, c).await?;
    if !heads
        .iter()
        .any(|h| h.name == name && h.version_id == candidate)
    {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_stale_head",
            "accepted candidate must remain active head",
        ));
    }
    let context = load_context(tx, c, id).await?;
    let review:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'heads',heads,'receipt_id',receipt_id) FROM company_world_repair_reproduction_reviews WHERE company_id=$1 AND episode_id=$2 AND generation=$3").bind(c).bind(id).bind(ep["generation"].as_i64()).fetch_optional(&mut **tx).await.map_err(db)?;
    let mut baseline = context.clone();
    if let Some(review) = &review {
        baseline["heads"] = review["heads"].clone();
    }
    let pinned = pinned_heads(&baseline)?;
    if pinned.iter().filter(|h| h.name != name).any(|h| {
        !heads
            .iter()
            .any(|active| active.name == h.name && active.version_id == h.version_id)
    }) || heads.iter().filter(|h| h.name != name).any(|h| {
        !pinned
            .iter()
            .any(|old| old.name == h.name && old.version_id == h.version_id)
    }) {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_dependency_changed",
            "approved dependency snapshot changed; explicit human reproduction review required",
        ));
    }
    let examples: Vec<Example> = serde_json::from_value(row.get("examples")).map_err(db)?;
    let index = ep["regression_index"]
        .as_u64()
        .ok_or_else(|| db("regression missing"))? as usize;
    let (occurrences, context_bytes):(i64,i64)=sqlx::query_as("SELECT count(*),COALESCE(sum(octet_length(f.context::text)),0)::bigint FROM company_world_failure_context f JOIN company_world_repair_intake i USING(company_id,source_event_id) WHERE i.company_id=$1 AND i.episode_id=$2").bind(c).bind(id).fetch_one(&mut **tx).await.map_err(db)?;
    if occurrences > 1000 || context_bytes > 64 * 1024 * 1024 {
        return Err(refuse(StatusCode::CONFLICT,"verification_capacity_refused","all retained occurrences must fit the reviewed verification limit of 1000 occurrences and 64 MiB; human review is required"));
    }
    let contexts:Vec<Value>=sqlx::query_scalar("SELECT f.context FROM company_world_failure_context f JOIN company_world_repair_intake i USING(company_id,source_event_id) WHERE i.company_id=$1 AND i.episode_id=$2 ORDER BY i.created_at").bind(c).bind(id).fetch_all(&mut **tx).await.map_err(db)?;
    let expectation = examples
        .get(index)
        .ok_or_else(|| db("regression absent"))?
        .clone();
    let source: String = row.get("source");
    let mut occurrence_reports = Vec::new();
    for occurrence in contexts {
        let mut regression = expectation.clone();
        regression.args = serde_json::from_value(occurrence["args"].clone()).map_err(db)?;
        regression.state = serde_json::from_value(occurrence["state"].clone()).map_err(db)?;
        regression.now_ms = occurrence["now_ms"].as_i64();
        let original_heads = pinned_heads(&occurrence)?;
        let original = build_world(&original_heads, None)?.run_example(&name, index, &regression);
        let mut approved = occurrence.clone();
        if let Some(review) = &review {
            let mut approved_heads = review["heads"]
                .as_array()
                .ok_or_else(|| db("review heads absent"))?
                .clone();
            approved_heads.retain(|h| h["name"].as_str() != Some(name.as_str()));
            let original_target = occurrence["heads"]
                .as_array()
                .and_then(|a| a.iter().find(|h| h["name"].as_str() == Some(name.as_str())))
                .ok_or_else(|| db("original definition missing"))?;
            approved_heads.push(original_target.clone());
            approved["heads"] = json!(approved_heads);
        }
        let mut occurrence_examples = examples.clone();
        occurrence_examples[index] = regression;
        let mut evaluated = evaluate(&approved, &name, &source, &occurrence_examples, index)?;
        evaluated["original_snapshot_regression"] = json!(original);
        evaluated["passed"] = json!(evaluated["passed"] == true && !original.ok);
        occurrence_reports.push(evaluated);
    }
    let passed =
        !occurrence_reports.is_empty() && occurrence_reports.iter().all(|r| r["passed"] == true);
    let mut report = occurrence_reports.first().cloned().ok_or_else(|| {
        refuse(
            StatusCode::CONFLICT,
            "context_unavailable",
            "no retained occurrence",
        )
    })?;
    report["occurrences"] = json!(occurrence_reports);
    report["passed"] = json!(passed);
    report["reproduction_review_id"] = review
        .as_ref()
        .map(|r| r["id"].clone())
        .unwrap_or(Value::Null);
    let hash = sha256_hex(&serde_json::to_vec(&report).map_err(db)?);
    let head_snapshot = json!(heads
        .iter()
        .map(|h| json!({"name":h.name,"version_id":h.version_id}))
        .collect::<Vec<_>>());
    let verification:Uuid=sqlx::query_scalar("INSERT INTO company_world_repair_verifications(company_id,episode_id,candidate_version_id,generation,report,report_sha256,passed,head_snapshot) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id").bind(c).bind(id).bind(candidate).bind(ep["generation"].as_i64().unwrap_or(0)).bind(&report).bind(&hash).bind(passed).bind(head_snapshot).fetch_one(&mut **tx).await.map_err(db)?;
    sqlx::query("UPDATE company_world_repair_episodes SET verification_id=$3,stage=$4,updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).bind(verification).bind(if passed{"verified"}else{"verification_failed"}).execute(&mut **tx).await.map_err(db)?;
    Ok(
        json!({"verification_id":verification,"report_sha256":hash,"report":report,"passed":passed,"canonical_run_required":true}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_regression_distinguishes_old_and_new_without_live_writes() {
        let context = json!({"heads":[{"name":"invoice-total","version_id":Uuid::new_v4(),"source":"(defn invoice-total [x] (/ x 0))","examples":[]}],"args":[13],"state":{},"now_ms":123});
        let e = Example {
            args: vec![json!(13)],
            expect: Some(json!(13)),
            expect_error: None,
            state: BTreeMap::new(),
            expect_writes: None,
            now_ms: Some(123),
        };
        let report = evaluate(
            &context,
            "invoice-total",
            "(defn invoice-total [x] x)",
            &[e],
            0,
        )
        .unwrap();
        assert_eq!(report["passed"], true);
        assert_eq!(report["old_regression"]["ok"], false);
        assert_eq!(report["candidate_regression"]["ok"], true);
    }
}

/// Existing propose/repair tool automatically binds an exact regression for its admitted task.
pub(crate) async fn bind_proposal_tx(
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    version: Uuid,
    principal: &WorldPrincipal,
    bound: Option<&super::super::super::run_capability_actions::VerifiedBoundMcpContext>,
) -> Result<(), ApiError> {
    let actor = principal.actor.as_str();
    let (task, run_id) = if let Some(bound) = bound {
        if bound.company_id != c {
            return Err(refuse(
                StatusCode::FORBIDDEN,
                "repair_run_mismatch",
                "bound company differs",
            ));
        }
        let Some(task) = bound.task_id else {
            return Ok(());
        };
        (task, bound.run_id)
    } else {
        if principal.kind != PrincipalKind::Agent {
            return Ok(());
        };
        let Some(agent_id) = principal.principal_id else {
            return Ok(());
        };
        let runs:Vec<(Uuid,Uuid)>=sqlx::query_as("SELECT r.task_id,r.id FROM agent_runs r JOIN tasks t ON t.company_id=r.company_id AND t.id=r.task_id JOIN company_world_repair_episodes e ON e.company_id=r.company_id AND e.task_id=r.task_id WHERE r.company_id=$1 AND r.company_agent_id=$2 AND r.status='running' AND r.external_system IN ('hsm','hsm_auto','external_adapter') AND COALESCE(r.meta->>'task_lifecycle_authority','canonical')<>'none' AND COALESCE(r.meta->>'execution_backend','')<>'world_verifier' AND t.state='in_progress' AND t.checked_out_by=$3 AND t.checked_out_until>now() AND e.stage NOT IN ('closed','disposition')").bind(c).bind(agent_id).bind(actor).fetch_all(&mut **tx).await.map_err(db)?;
        if runs.is_empty() {
            return Ok(());
        };
        if runs.len() != 1 {
            return Err(refuse(
                StatusCode::CONFLICT,
                "repair_run_ambiguous",
                "unique authenticated active builder required",
            ));
        }
        runs[0]
    };
    let episode:Option<Uuid>=sqlx::query_scalar("SELECT id FROM company_world_repair_episodes WHERE company_id=$1 AND task_id=$2 AND stage NOT IN ('closed','disposition') FOR UPDATE").bind(c).bind(task).fetch_optional(&mut **tx).await.map_err(db)?;
    let Some(id) = episode else { return Ok(()) };
    let live:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2 AND task_id=$3 AND status='running')").bind(c).bind(run_id).bind(task).fetch_one(&mut **tx).await.map_err(db)?;
    if !live {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_run_not_live",
            "repair proposal needs a running builder",
        ));
    }
    let ep = episode_tx(tx, c, id).await?;
    let row = fetch_version_tx(tx, c, version, false).await?;
    if row
        .get::<Option<Uuid>, _>("repairs_version_id")
        .map(|v| v.to_string())
        .as_deref()
        != ep["failed_version_id"].as_str()
        || row.get::<String, _>("name") != ep["name"].as_str().unwrap_or("")
        || row.get::<String, _>("proposed_by") != actor
    {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_candidate_mismatch",
            "builder proposal must repair this exact version under its own identity",
        ));
    }
    let context = load_context(tx, c, id).await?;
    let examples: Vec<Example> = serde_json::from_value(row.get("examples")).map_err(db)?;
    let index = examples
        .iter()
        .position(|e| {
            e.expect.is_some()
                && e.expect_error.is_none()
                && json!(e.args) == context["args"]
                && json!(e.state) == context["state"]
                && e.now_ms == context["now_ms"].as_i64()
        })
        .ok_or_else(|| {
            refuse(
                StatusCode::CONFLICT,
                "regression_context_mismatch",
                "repair needs successful expectation with exact retained args/state/clock",
            )
        })?;
    sqlx::query("UPDATE company_world_repair_episodes SET candidate_version_id=$3,regression_index=$4,verification_id=NULL,verifier_run_id=NULL,stage='awaiting_human',updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).bind(version).bind(index as i32).execute(&mut **tx).await.map_err(db)?;
    Ok(())
}
