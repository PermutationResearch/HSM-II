//! External effects are recoverable intents, authenticated separately from tools.
use super::*;

fn canonical(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let sorted: BTreeMap<_, _> = m.iter().map(|(k, v)| (k.clone(), canonical(v))).collect();
            json!(sorted)
        }
        Value::Array(a) => Value::Array(a.iter().map(canonical).collect()),
        _ => v.clone(),
    }
}
fn digest(v: &Value) -> String {
    sha256_hex(&serde_json::to_vec(&canonical(v)).expect("JSON value"))
}
pub(super) async fn authenticate_repair_executor_tx(
    st: &ConsoleState,
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    h: &HeaderMap,
) -> Result<super::super::super::work_package_governance::AuthenticatedCompanyAgent, ApiError> {
    match super::super::super::bead_outbox::authenticate_executor_tx(tx, c, h).await {
        Ok(actor) => Ok(actor),
        Err(refusal) => {
            super::super::super::http_worker::record_governance_refusal(
                st,
                c,
                "world-repair-executor",
                "world_repair_executor_refused",
                "company",
                c.to_string(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            Err(refusal)
        }
    }
}
pub(super) async fn precheck_repair_executor_tx(
    st: &ConsoleState,
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    h: &HeaderMap,
) -> Result<(), ApiError> {
    match super::super::super::bead_outbox::precheck_executor_tx(tx, c, h).await {
        Ok(()) => Ok(()),
        Err(refusal) => {
            super::super::super::http_worker::record_governance_refusal(
                st,
                c,
                "world-repair-executor",
                "world_repair_executor_refused",
                "company",
                c.to_string(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            Err(refusal)
        }
    }
}
/// Append only after the handler's rollback-prone transaction has left scope.
/// Evidence is best effort and must never replace the original refusal.
pub(super) async fn record_boundary_refusal(
    st: &ConsoleState,
    c: Uuid,
    id: Uuid,
    boundary: &str,
    refusal: &ApiError,
) {
    let task = async {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool(st)?, c)
            .await
            .map_err(db)?;
        let task: Option<Uuid> = sqlx::query_scalar(
            "SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2",
        )
        .bind(c)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?
        .flatten();
        tx.rollback().await.map_err(db)?;
        Ok::<_, ApiError>(task)
    }
    .await;
    if let Ok(Some(task)) = task {
        super::super::super::http_worker::record_dispatch_refusal(
            st,
            c,
            task,
            None,
            hsm_agent_runtime::RuntimeSurface::Console,
            refusal.0,
            &refusal.1 .0,
            Some(json!({"episode_id":id,"boundary":boundary})),
        )
        .await;
    } else {
        if task.is_err() {
            tracing::warn!(%c, %id, boundary, "repair refusal task lookup failed; recording governance evidence");
        }
        super::super::super::http_worker::record_governance_refusal(
            st,
            c,
            "world-repair-executor",
            &format!("{boundary}_refused"),
            "episode",
            id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
    }
}

async fn executor_tx<'a>(
    st: &'a ConsoleState,
    c: Uuid,
    h: &HeaderMap,
) -> Result<(Transaction<'a, Postgres>, String), ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(st)?, c)
        .await
        .map_err(db)?;
    let actor = super::super::super::bead_outbox::authenticate_executor_tx(&mut tx, c, h)
        .await?
        .actor;
    Ok((tx, actor))
}
pub(super) async fn begin(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Json(b): Json<WorldRepairPublicationBegin>,
) -> Result<Json<Value>, ApiError> {
    let result = begin_inner(State(st.clone()), Path((c, id)), h, Json(b)).await;
    if let Err(refusal) = &result {
        super::publication::record_boundary_refusal(
            &st,
            c,
            id,
            "world_repair_publication_begin",
            refusal,
        )
        .await;
    }
    result
}

async fn begin_inner(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Json(b): Json<WorldRepairPublicationBegin>,
) -> Result<Json<Value>, ApiError> {
    if !cfg!(feature = "beads-bridge") {
        return Err(refuse(
            StatusCode::CONFLICT,
            "capability_unavailable",
            "beads-bridge is required",
        ));
    }
    let (mut tx, _actor) = executor_tx(&st, c, &h).await?;
    projection_lock_tx(&mut tx, c).await?;
    let enrollment:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(e) FROM company_world_repair_enrollment e WHERE company_id=$1 AND observe AND publish AND workspace_id=$2 AND ledger_path=$3 FOR UPDATE").bind(c).bind(&b.workspace_id).bind(&b.ledger_path).fetch_optional(&mut *tx).await.map_err(db)?;
    let enrollment = enrollment.ok_or_else(|| {
        refuse(
            StatusCode::FORBIDDEN,
            "beads_not_enrolled",
            "exact current ledger/workspace policy required",
        )
    })?;
    let unattended = enrollment["unattended"].as_bool().unwrap_or(false);
    let decision = enrollment["decision_receipt_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok());
    if unattended && decision.is_none() {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_policy_receipt_required",
            "unattended policy requires a human decision receipt",
        ));
    }
    world_lock_tx(&mut tx, c).await?;
    let builder = enrollment["builder_agent_id"]
        .as_str()
        .and_then(|v| Uuid::parse_str(v).ok());
    if unattended {
        validate_unattended_builder_tx(&mut tx, c, builder).await?;
    }
    let ep = episode_tx(&mut tx, c, id).await?;
    let eligible:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_intake WHERE company_id=$1 AND episode_id=$2 AND disposition='eligible') AND NOT EXISTS(SELECT 1 FROM company_world_repair_intake WHERE company_id=$1 AND episode_id=$2 AND disposition NOT IN ('eligible'))").bind(c).bind(id).fetch_one(&mut *tx).await.map_err(db)?;
    if !eligible {
        return Err(refuse(StatusCode::CONFLICT,"repair_triage_required","all attached occurrences require deterministic eligibility or reviewed human triage before publication"));
    }

    if matches!(ep["stage"].as_str(), Some("closed" | "disposition")) {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_terminal",
            "episode is terminal",
        ));
    }
    let existing:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('intent_id',id,'lease_id',lease_id,'payload',payload,'payload_sha256',payload_sha256,'external_ref',external_ref,'status',status) FROM company_world_repair_publications WHERE company_id=$1 AND episode_id=$2 FOR UPDATE").bind(c).bind(id).fetch_optional(&mut *tx).await.map_err(db)?;
    let intent = if let Some(mut intent) = existing {
        let current: bool = sqlx::query_scalar("SELECT company_world_repair_policy_current($1,$2)")
            .bind(c)
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        if !current {
            return Err(refuse(StatusCode::CONFLICT,"repair_policy_changed","publication is bound to a prior human enrollment decision; explicit reconciliation required"));
        }
        // Replay keeps the effect identity and payload; an expired lease rotates only the observation nonce.
        let rotated:Option<Uuid>=sqlx::query_scalar("UPDATE company_world_repair_publications SET lease_id=gen_random_uuid(),lease_until=now()+interval '2 minutes' WHERE company_id=$1 AND episode_id=$2 AND status<>'observed' AND lease_until<now() RETURNING lease_id").bind(c).bind(id).fetch_optional(&mut *tx).await.map_err(db)?;
        if let Some(lease) = rotated {
            intent["lease_id"] = json!(lease);
        }
        intent
    } else {
        let recent:i64=sqlx::query_scalar("SELECT count(*) FROM company_world_repair_publications WHERE company_id=$1 AND created_at>now()-interval '1 hour'").bind(c).fetch_one(&mut *tx).await.map_err(db)?;
        if recent >= 20 {
            return Err(refuse(
                StatusCode::TOO_MANY_REQUESTS,
                "repair_rate_limited",
                "hourly publication budget exhausted; intake remains durable",
            ));
        }
        let events:Vec<Uuid>=sqlx::query_scalar("SELECT source_event_id FROM company_world_repair_intake WHERE company_id=$1 AND episode_id=$2 ORDER BY source_event_id").bind(c).bind(id).fetch_all(&mut *tx).await.map_err(db)?;
        let dependencies:Vec<Uuid>=sqlx::query_scalar("SELECT depends_on_episode_id FROM company_world_repair_dependencies WHERE company_id=$1 AND episode_id=$2 ORDER BY depends_on_episode_id").bind(c).bind(id).fetch_all(&mut *tx).await.map_err(db)?;
        let dependency_refs: Vec<String> = dependencies
            .iter()
            .map(|d| format!("companyos-world-repair:{c}:{d}"))
            .collect();
        let external_ref = format!("companyos-world-repair:{c}:{id}");
        let payload = json!({"schema":"hsm.company_os.world_repair_publication.v1","companyId":c,"episodeId":id,"externalRef":external_ref,"title":format!("Repair world definition {}",ep["name"].as_str().unwrap_or("unknown")),"type":"bug","priority":2,"labels":if unattended {vec!["living-world","world-repair","company-os-auto"]}else{vec!["living-world","world-repair"]},"description":"Inspect retained company-private failure context through Company OS. Propose a regression-bearing definition; human acceptance and canonical verification are mandatory.","acceptanceCriteria":"Original regression fails on pinned old source and passes on human-accepted active candidate; dependent examples pass; canonical verification run and external close receipts settle the task.","sourceEventIds":events,"context":{"artifactId":events.first()},"dependencyExternalRefs":dependency_refs,"executionPolicy":{"unattended":unattended,"decisionReceiptId":decision,"builderAgentId":builder}});
        let hash = digest(&payload);
        sqlx::query_scalar("INSERT INTO company_world_repair_publications(company_id,episode_id,external_ref,payload,payload_sha256) VALUES($1,$2,$3,$4,$5) RETURNING jsonb_build_object('intent_id',id,'lease_id',lease_id,'payload',payload,'payload_sha256',payload_sha256,'external_ref',external_ref,'status',status)").bind(c).bind(id).bind(external_ref).bind(payload).bind(hash).fetch_one(&mut *tx).await.map_err(db)?
    };
    sqlx::query("UPDATE company_world_repair_episodes SET stage=CASE WHEN bead_id IS NULL THEN 'publishing' ELSE stage END,updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).execute(&mut *tx).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"publication":intent,"episode":ep})))
}
pub(super) async fn observe(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Json(b): Json<WorldRepairPublicationObservation>,
) -> Result<Json<Value>, ApiError> {
    let result = observe_inner(State(st.clone()), Path((c, id)), h, Json(b)).await;
    if let Err(refusal) = &result {
        super::publication::record_boundary_refusal(
            &st,
            c,
            id,
            "world_repair_publication_observe",
            refusal,
        )
        .await;
    }
    result
}

async fn observe_inner(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Json(b): Json<WorldRepairPublicationObservation>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(&st)?, c)
        .await
        .map_err(db)?;
    super::super::super::bead_outbox::precheck_executor_tx(&mut tx, c, &h).await?;
    // Resolve the child and reviewed prerequisite bindings without row locks,
    // then acquire their canonical admission scopes in one global order.
    let bindings_sql="SELECT e.id,e.task_id FROM company_world_repair_episodes e WHERE e.company_id=$1 AND (e.id=$2 OR e.id IN(SELECT depends_on_episode_id FROM company_world_repair_dependencies WHERE company_id=$1 AND episode_id=$2)) ORDER BY e.id";
    let bindings: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(bindings_sql)
        .bind(c)
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
    let roots: Vec<Uuid> = bindings.iter().filter_map(|(_, task)| *task).collect();
    super::super::super::task_admission::lock_task_admission_scopes_tx(&mut tx, c, &roots)
        .await
        .map_err(db)?;
    let actor = super::super::super::bead_outbox::authenticate_executor_tx(&mut tx, c, &h)
        .await?
        .actor;
    projection_lock_tx(&mut tx, c).await?;
    let enrolled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_enrollment WHERE company_id=$1 AND publish)").bind(c).fetch_one(&mut *tx).await.map_err(db)?;
    if !enrolled {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "beads_not_enrolled",
            "publishing authority was revoked",
        ));
    }
    world_lock_tx(&mut tx, c).await?;
    let current_bindings: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(bindings_sql)
        .bind(c)
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
    if bindings != current_bindings {
        return Err(refuse(StatusCode::CONFLICT,"repair_publication_binding_changed","child or reviewed prerequisite task binding changed during admission; retry with fresh bindings"));
    }

    let ep = episode_tx(&mut tx, c, id).await?;
    let row=sqlx::query("SELECT * FROM company_world_repair_publications WHERE company_id=$1 AND episode_id=$2 AND id=$3 FOR UPDATE").bind(c).bind(id).bind(b.intent_id).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::NOT_FOUND,"publication_not_found","publication intent not found"))?;
    if row.get::<Uuid, _>("lease_id") != b.lease_id
        || row.get::<String, _>("payload_sha256") != b.payload_sha256
        || row.get::<String, _>("external_ref") != b.external_ref
    {
        return Err(refuse(
            StatusCode::CONFLICT,
            "publication_identity_mismatch",
            "exact leased immutable publication required",
        ));
    }
    if !matches!(b.status.as_str(), "observed" | "ambiguous") {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "observation_invalid",
            "observed or ambiguous required",
        ));
    }
    let current: bool = sqlx::query_scalar("SELECT company_world_repair_policy_current($1,$2)")
        .bind(c)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    if !current {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_policy_changed",
            "publication enrollment binding changed",
        ));
    }
    let prior: String = row.get("status");
    if prior == "observed" {
        if row.get::<Option<String>, _>("bead_id") != b.bead_id || b.status != "observed" {
            return Err(refuse(
                StatusCode::CONFLICT,
                "publication_replay_conflict",
                "observed publication cannot change",
            ));
        }
        tx.commit().await.map_err(db)?;
        return Ok(Json(json!({"repair":ep,"recorded":false})));
    }
    let mut task_id = ep["task_id"].as_str().and_then(|v| Uuid::parse_str(v).ok());
    if b.status == "observed" {
        let bead = b
            .bead_id
            .as_deref()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
            })
            .ok_or_else(|| {
                refuse(
                    StatusCode::BAD_REQUEST,
                    "bead_id_invalid",
                    "exact observed Beads ID required",
                )
            })?;
        let publication_payload: Value = row.get("payload");
        let unattended =
            publication_payload.pointer("/executionPolicy/unattended") == Some(&json!(true));
        let builder = publication_payload
            .pointer("/executionPolicy/builderAgentId")
            .and_then(Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok());
        if unattended {
            validate_unattended_builder_tx(&mut tx, c, builder).await?;
        }
        if task_id.is_none() {
            let body=super::super::super::http_tasks::CreateTaskBody{title:format!("Repair world {}",ep["name"].as_str().unwrap_or("definition")),specification:Some(format!("Repair episode {id}. Read authenticated world/repairs/{id}/context. Preserve exact args, state and now_ms in regression. Propose with repairs_version_id {}. Bind candidate to this admitted task/run; finish awaiting human review. Never accept or close the repair yourself.",ep["failed_version_id"])),capability_refs:Some(WORLD_BUILDER_TOOLS.iter().map(|t|json!({"kind":"tool","ref":t,"role":"optional"})).collect()),source:Some("world_repair".into()),owner_persona:if unattended {builder.map(|id|id.to_string())}else{None},tags:Some(if row.get::<Value,_>("payload").pointer("/executionPolicy/unattended")==Some(&json!(true)){vec!["living-world".into(),"world-repair".into(),"company-os-auto".into()]}else{vec!["living-world".into(),"world-repair".into()]}),..Default::default()};
            let governance = json!({"origin":"world_repair_executor","actor":actor});
            let created = super::super::super::http_tasks::create_task_tx(
                &mut tx,
                c,
                &actor,
                &governance,
                body,
            )
            .await?;
            task_id = Some(created.task.id);
            sqlx::query(
                "UPDATE tasks SET step_policy=step_policy || $3 WHERE company_id=$1 AND id=$2",
            )
            .bind(c)
            .bind(task_id)
            .bind(world_builder_step_policy())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        }
        let payload: Value = row.get("payload");
        for dependency in payload["dependencyExternalRefs"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let external = dependency
                .as_str()
                .ok_or_else(|| db("invalid dependency reference"))?;
            let parent: Uuid = external
                .rsplit(':')
                .next()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| db("invalid dependency episode"))?;
            let parent_task:Uuid=sqlx::query_scalar("SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2 AND task_id IS NOT NULL").bind(c).bind(parent).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::CONFLICT,"repair_dependency_unpublished","repair prerequisite is not yet published"))?;
            sqlx::query("INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING").bind(c).bind(task_id).bind(parent_task).bind(&actor).execute(&mut *tx).await.map_err(db)?;
        }
        super::super::super::bead_correlation::link_bead_to_task_tx(
            &mut tx,
            c,
            bead,
            task_id.unwrap(),
            "world_repair",
            &actor,
        )
        .await
        .map_err(db)?;
    }
    sqlx::query("UPDATE company_world_repair_publications SET status=$3,bead_id=$4,observation=$5 WHERE company_id=$1 AND id=$2").bind(c).bind(b.intent_id).bind(&b.status).bind(&b.bead_id).bind(json!(b)).execute(&mut *tx).await.map_err(db)?;
    let stage = if b.status == "observed" {
        "published"
    } else {
        "reconciliation_required"
    };
    sqlx::query("UPDATE company_world_repair_episodes SET stage=$3,bead_id=$4,task_id=$5,last_error=$6,updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).bind(stage).bind(&b.bead_id).bind(task_id).bind(&b.error).execute(&mut *tx).await.map_err(db)?;
    let repair = episode_tx(&mut tx, c, id).await?;
    lifecycle_tx(
        &mut tx,
        c,
        if b.status == "observed" {
            "repair_published"
        } else {
            "repair_reconciliation"
        },
        &repair,
        &actor,
        PrincipalKind::Agent,
        json!({"intent_id":b.intent_id}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"repair":repair,"recorded":true})))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_payload_digest_ignores_object_order() {
        assert_eq!(
            digest(&json!({"z":[{"b":1,"a":2}],"a":1})),
            digest(&json!({"a":1,"z":[{"a":2,"b":1}]}))
        );
    }
}

/// Eligibility is checked again at observation; actual execution revalidates
/// the active canonical agent under its task-first admission lock.
async fn validate_unattended_builder_tx(
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    builder: Option<Uuid>,
) -> Result<(), ApiError> {
    let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND id=$2 AND status='active' AND NULLIF(btrim(adapter_type),'') IS NOT NULL)").bind(c).bind(builder).fetch_one(&mut **tx).await.map_err(db)?;
    if !valid {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_builder_required",
            "unattended repair requires a reviewed active registered builder identity",
        ));
    }
    Ok(())
}
