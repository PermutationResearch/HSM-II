//! Durable coordination for failures; model output is never settlement authority.
use super::super::task_state::{apply_change_tx, TaskChange};
use super::*;
use hsm_api_contract::world_repair::*;
mod claim;
mod dispatch;
mod gates;
pub(super) mod observability;
mod projection;
mod publication;
mod reconciliation;
pub(crate) mod verification;

pub(super) fn router() -> Router<ConsoleState> {
    let b = "/api/company/companies/:company_id/world";
    let router = Router::new()
        .route(&format!("{b}/repairs"), get(list))
        .route(&format!("{b}/repairs/metrics"), get(observability::metrics))
        .route(&format!("{b}/repairs/:episode_id"), get(detail))
        .route(
            &format!("{b}/repair-enrollment"),
            get(enrollment).post(enroll),
        )
        .route(&format!("{b}/repairs/intake"), get(list_intake))
        .route(
            &format!("{b}/repairs/intake/:source_event_id/triage"),
            post(triage_intake),
        )
        .route(&format!("{b}/repairs/:episode_id/retry"), post(retry))
        .route(&format!("{b}/repairs/:episode_id/triage"), post(triage))
        .route(&format!("{b}/repairs/:episode_id/context"), get(context))
        .route(
            &format!("{b}/repairs/:episode_id/candidate"),
            post(verification::candidate),
        )
        .route(
            &format!("{b}/repairs/:episode_id/verification"),
            post(verification::verify),
        )
        .route(&format!("{b}/projection"), get(projection::list));
    #[cfg(feature = "beads-bridge")]
    let router = router
        .route(&format!("{b}/repairs/intake"), post(intake))
        .route(
            &format!("{b}/repairs/:episode_id/claim"),
            post(claim::prepare),
        )
        .route(
            &format!("{b}/repairs/:episode_id/dispatch"),
            get(dispatch::dispatch),
        )
        .route(
            &format!("{b}/repairs/:episode_id/publication/begin"),
            post(publication::begin),
        )
        .route(
            &format!("{b}/repairs/:episode_id/publication/reconcile"),
            post(reconciliation::reconcile),
        )
        .route(
            &format!("{b}/repairs/:episode_id/publication/observe"),
            post(publication::observe),
        )
        .route(&format!("{b}/repairs/:episode_id/gates"), get(gates::get))
        .route(
            &format!("{b}/repairs/:episode_id/gates/observe"),
            post(gates::observe),
        );
    router
}

pub(super) async fn retain_failure_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    event_id: Uuid,
    heads: &[HeadRow],
    args: &[Value],
    state: &BTreeMap<String, Value>,
    now_ms: i64,
    outcome: &CallOutcome,
) -> Result<(), ApiError> {
    let head_snapshot:Vec<Value>=heads.iter().map(|h|json!({"name":h.name,"version_id":h.version_id,"source":h.source,"examples":h.examples})).collect();
    let identity = json!({"args":args,"state":state,"heads":head_snapshot,"error_kind":outcome.error.as_ref().map(|e|e.kind),"stack":outcome.error.as_ref().map(|e|&e.stack)});
    let fingerprint = sha256_hex(&serde_json::to_vec(&identity).map_err(db)?);
    let context = json!({"args":args,"state":state,"heads":head_snapshot,"now_ms":now_ms,"error":outcome.error});
    sqlx::query("INSERT INTO company_world_failure_context(company_id,source_event_id,context,fingerprint) VALUES($1,$2,$3,$4)").bind(company_id).bind(event_id).bind(context).bind(fingerprint).execute(&mut **tx).await.map_err(db)?;
    Ok(())
}
async fn episode_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    id: Uuid,
) -> Result<Value, ApiError> {
    sqlx::query_scalar("SELECT to_jsonb(e) FROM company_world_repair_episodes e WHERE company_id=$1 AND id=$2 FOR UPDATE").bind(company_id).bind(id).fetch_optional(&mut **tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::NOT_FOUND,"repair_not_found","repair episode not found"))
}
async fn enrollment(
    State(st): State<ConsoleState>,
    Path(c): Path<Uuid>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&st)?, c, &h).await?;
    let v: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(e) FROM company_world_repair_enrollment e WHERE company_id=$1",
    )
    .bind(c)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"enrollment":v})))
}
async fn enroll(
    State(st): State<ConsoleState>,
    Path(c): Path<Uuid>,
    h: HeaderMap,
    Extension(a): Extension<VerifiedMutationAdmission>,
    Json(b): Json<WorldRepairEnrollment>,
) -> Result<Json<Value>, ApiError> {
    if b.workspace_id.trim().is_empty()
        || b.ledger_path.trim().is_empty()
        || b.publish && !b.observe
        || b.unattended && b.builder_agent_id.is_none()
    {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "enrollment_invalid",
            "workspace, ledger, ordered observation/publishing policy and reviewed unattended builder required",
        ));
    }
    let (mut tx, d) = human_decision_tx(
        &st,
        pool(&st)?,
        c,
        &h,
        &a,
        ("world_repair_enrollment", c.to_string()),
    )
    .await?;
    if let Some(builder) = b.builder_agent_id {
        let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND id=$2 AND status='active' AND NULLIF(btrim(adapter_type),'') IS NOT NULL)")
            .bind(c).bind(builder).fetch_one(&mut *tx).await.map_err(db)?;
        if !active {
            return Err(refuse(
                StatusCode::CONFLICT,
                "repair_builder_invalid",
                "reviewed builder must be an active registered company agent",
            ));
        }
    }
    // Enrollment and settlement share this lock through commit, so a pause
    // cannot race proof admission or external-close reconciliation.
    world_lock_tx(&mut tx, c).await?;
    let previous: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(e) FROM company_world_repair_enrollment e WHERE company_id=$1 FOR UPDATE",
    )
    .bind(c)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    let same_binding = previous.as_ref().is_some_and(|e| {
        e["workspace_id"].as_str() == Some(b.workspace_id.as_str())
            && e["ledger_path"].as_str() == Some(b.ledger_path.as_str())
            && e["unattended"].as_bool() == Some(b.unattended)
            && e["builder_agent_id"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                == b.builder_agent_id
    });
    if previous.is_some() && !same_binding {
        let unresolved: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_episodes WHERE company_id=$1 AND stage NOT IN ('closed','disposition'))")
            .bind(c).fetch_one(&mut *tx).await.map_err(db)?;
        if unresolved {
            return Err(refuse(StatusCode::CONFLICT, "repair_policy_work_unresolved", "finish or explicitly disposition active repairs before changing workspace, ledger, or builder/unattended authority; observation/publication may be paused and resumed"));
        }
    }
    let retained_receipt = if same_binding {
        previous
            .as_ref()
            .and_then(|e| e["decision_receipt_id"].as_str())
            .and_then(|id| Uuid::parse_str(id).ok())
    } else {
        None
    };
    sqlx::query("INSERT INTO company_world_repair_enrollment(company_id,workspace_id,ledger_path,observe,publish,unattended,decided_by,builder_agent_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(company_id) DO UPDATE SET workspace_id=EXCLUDED.workspace_id,ledger_path=EXCLUDED.ledger_path,observe=EXCLUDED.observe,publish=EXCLUDED.publish,unattended=EXCLUDED.unattended,decided_by=EXCLUDED.decided_by,builder_agent_id=EXCLUDED.builder_agent_id,updated_at=now()")
 .bind(c).bind(&b.workspace_id).bind(&b.ledger_path).bind(b.observe).bind(b.publish).bind(b.unattended).bind(&d.actor).bind(b.builder_agent_id).execute(&mut *tx).await.map_err(db)?;
    let receipt = super::super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        c,
        &d.actor,
        "world_repair_enrollment_decided",
        "company",
        &c.to_string(),
        json!(b),
        &d.governance,
    )
    .await?;
    sqlx::query(
        "UPDATE company_world_repair_enrollment SET decision_receipt_id=$2 WHERE company_id=$1",
    )
    .bind(c)
    .bind(retained_receipt.unwrap_or(receipt))
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"enrollment":b,"decision_receipt_id":retained_receipt.unwrap_or(receipt),"review_receipt_id":receipt}),
    ))
}
#[derive(Deserialize)]
struct RepairListQuery {
    #[serde(default)]
    after: Option<Uuid>,
    #[serde(default = "batch_size")]
    limit: i64,
}
async fn list(
    State(st): State<ConsoleState>,
    Path(c): Path<Uuid>,
    h: HeaderMap,
    Query(q): Query<RepairListQuery>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&st)?, c, &h).await?;
    let limit = q.limit.clamp(1, 100);
    let mut repairs:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(e) FROM company_world_repair_episodes e WHERE company_id=$1 AND ($2::uuid IS NULL OR id>$2) ORDER BY id LIMIT $3").bind(c).bind(q.after).bind(limit+1).fetch_all(&mut *tx).await.map_err(db)?;
    let has_more = repairs.len() > limit as usize;
    repairs.truncate(limit as usize);
    let cursor = repairs
        .last()
        .and_then(|r| r["id"].as_str())
        .map(str::to_owned)
        .or_else(|| q.after.map(|id| id.to_string()));
    let enrollment: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(e) FROM company_world_repair_enrollment e WHERE company_id=$1",
    )
    .bind(c)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"repairs":repairs,"enrollment":enrollment,"cursor":cursor,"has_more":has_more}),
    ))
}
async fn list_intake(
    State(st): State<ConsoleState>,
    Path(c): Path<Uuid>,
    h: HeaderMap,
    Query(q): Query<RepairListQuery>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&st)?, c, &h).await?;
    let limit = q.limit.clamp(1, 100);
    let mut incidents:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('source_event_id',i.source_event_id,'disposition',i.disposition,'name',e.name,'failed_version_id',e.version_id,'created_at',i.created_at) FROM company_world_repair_intake i JOIN company_world_events e ON e.company_id=i.company_id AND e.id=i.source_event_id WHERE i.company_id=$1 AND i.episode_id IS NULL AND ($2::uuid IS NULL OR i.source_event_id>$2) ORDER BY i.source_event_id LIMIT $3").bind(c).bind(q.after).bind(limit+1).fetch_all(&mut *tx).await.map_err(db)?;
    let has_more = incidents.len() > limit as usize;
    incidents.truncate(limit as usize);
    let cursor = incidents
        .last()
        .and_then(|r| r["source_event_id"].as_str())
        .map(str::to_owned)
        .or_else(|| q.after.map(|id| id.to_string()));
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"incidents":incidents,"cursor":cursor,"has_more":has_more}),
    ))
}

async fn detail(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&st)?, c, &h).await?;
    let repair = episode_tx(&mut tx, c, id).await?;
    let occurrences:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('source_event_id',source_event_id,'disposition',disposition,'created_at',created_at) FROM company_world_repair_intake WHERE company_id=$1 AND episode_id=$2 ORDER BY created_at").bind(c).bind(id).fetch_all(&mut *tx).await.map_err(db)?;
    let verifications:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'candidate_version_id',candidate_version_id,'generation',generation,'passed',passed,'report_sha256',report_sha256,'created_at',created_at) FROM company_world_repair_verifications WHERE company_id=$1 AND episode_id=$2 ORDER BY created_at DESC").bind(c).bind(id).fetch_all(&mut *tx).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"repair":repair,"occurrences":occurrences,"verifications":verifications}),
    ))
}
async fn context(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&st)?, c, &h).await?;
    episode_tx(&mut tx, c, id).await?;
    let contexts:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('source_event_id',f.source_event_id,'context',f.context || jsonb_build_object('failed_version_id',e.failed_version_id)) FROM company_world_failure_context f JOIN company_world_repair_intake i USING(company_id,source_event_id) JOIN company_world_repair_episodes e ON e.company_id=i.company_id AND e.id=i.episode_id WHERE i.company_id=$1 AND i.episode_id=$2 ORDER BY i.created_at").bind(c).bind(id).fetch_all(&mut *tx).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"contexts":contexts})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Intake {
    #[serde(default = "batch_size")]
    limit: i64,
}
fn batch_size() -> i64 {
    100
}
async fn intake(
    State(st): State<ConsoleState>,
    Path(c): Path<Uuid>,
    h: HeaderMap,
    Json(b): Json<Intake>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(&st)?, c)
        .await
        .map_err(db)?;
    publication::authenticate_repair_executor_tx(&st, &mut tx, c, &h).await?;
    world_lock_tx(&mut tx, c).await?;
    let enrolled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_enrollment WHERE company_id=$1 AND observe)").bind(c).fetch_one(&mut *tx).await.map_err(db)?;
    let rows=sqlx::query("SELECT i.source_event_id,e.name,e.version_id,f.fingerprint,f.context FROM company_world_repair_intake i JOIN company_world_events e ON e.company_id=i.company_id AND e.id=i.source_event_id LEFT JOIN company_world_failure_context f ON f.company_id=i.company_id AND f.source_event_id=i.source_event_id WHERE i.company_id=$1 AND i.disposition IN ('pending','beads_not_enrolled') ORDER BY i.created_at FOR UPDATE OF i SKIP LOCKED LIMIT $2").bind(c).bind(b.limit.clamp(1,100)).fetch_all(&mut *tx).await.map_err(db)?;
    let mut handled = Vec::new();
    for row in rows {
        let event: Uuid = row.get("source_event_id");
        let version: Option<Uuid> = row.get("version_id");
        let ctx: Option<Value> = row.get("context");
        let mut episode = None;
        let disposition = if !enrolled {
            "beads_not_enrolled"
        } else if version.is_none() {
            "expression_triage"
        } else if ctx.is_none() {
            "context_unavailable"
        } else {
            let kind = ctx
                .as_ref()
                .and_then(|v| v.pointer("/error/kind"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            {
                let eligible = matches!(kind, "arithmetic" | "index" | "unbound");
                let name: String = row.get("name");
                let fp: String = row.get("fingerprint");
                // Fingerprint advisory lock serializes duplicate deliveries before selecting the active generation.
                sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,42))")
                    .bind(format!("{c}:{fp}"))
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
                let existing:Option<Uuid>=sqlx::query_scalar("SELECT id FROM company_world_repair_episodes WHERE company_id=$1 AND name=$2 AND failed_version_id=$3 AND fingerprint=$4 AND stage NOT IN ('closed','disposition') FOR UPDATE").bind(c).bind(&name).bind(version).bind(&fp).fetch_optional(&mut *tx).await.map_err(db)?;
                episode = Some(if let Some(id) = existing {
                    sqlx::query("UPDATE company_world_repair_episodes SET occurrence_count=occurrence_count+1,generation=generation+1,verification_id=NULL,verifier_run_id=NULL,stage=CASE WHEN EXISTS(SELECT 1 FROM tasks t WHERE t.company_id=$1 AND t.id=company_world_repair_episodes.task_id AND t.state IN ('close_pending','done','closed')) THEN 'reconciliation_required' WHEN stage='verified' THEN 'accepted' ELSE stage END,updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).execute(&mut *tx).await.map_err(db)?;
                    id
                } else {
                    sqlx::query_scalar("INSERT INTO company_world_repair_episodes(company_id,name,failed_version_id,fingerprint,stage) VALUES($1,$2,$3,$4,$5) RETURNING id").bind(c).bind(name).bind(version).bind(fp).bind(if eligible { "queued" } else { "reconciliation_required" }).fetch_one(&mut *tx).await.map_err(db)?
                });
                if eligible {
                    "eligible"
                } else {
                    "needs_triage"
                }
            }
        };
        sqlx::query("UPDATE company_world_repair_intake SET disposition=$3,episode_id=$4,handled_at=now() WHERE company_id=$1 AND source_event_id=$2").bind(c).bind(event).bind(disposition).bind(episode).execute(&mut *tx).await.map_err(db)?;
        if let Some(id) = episode {
            let ep = episode_tx(&mut tx, c, id).await?;
            lifecycle_tx(
                &mut tx,
                c,
                "repair_queued",
                &ep,
                "world-repair-intake",
                PrincipalKind::Agent,
                json!({"source_event_id":event,"disposition":disposition}),
            )
            .await?;
        }
        handled
            .push(json!({"source_event_id":event,"disposition":disposition,"episode_id":episode}));
    }
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"handled":handled})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Triage {
    disposition: String,
    note: String,
    #[serde(default)]
    depends_on_episode_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    rebase_dependencies: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retry {
    note: String,
    #[serde(default)]
    rebase_dependencies: bool,
}
async fn lock_episode_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    id: Uuid,
) -> Result<Option<Uuid>, ApiError> {
    let task: Option<Uuid> = sqlx::query_scalar(
        "SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2",
    )
    .bind(c)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db)?
    .flatten();
    if let Some(task) = task {
        let state: String =
            sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
                .bind(c)
                .bind(task)
                .fetch_one(&mut **tx)
                .await
                .map_err(db)?;
        if matches!(state.as_str(), "close_pending" | "done" | "closed") {
            return Err(refuse(
                StatusCode::CONFLICT,
                "repair_settlement_in_progress",
                "canonical close reconciliation is required before retry or disposition",
            ));
        }
        let running:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND status='running')").bind(c).bind(task).fetch_one(&mut **tx).await.map_err(db)?;
        if running {
            return Err(refuse(
                StatusCode::CONFLICT,
                "repair_running",
                "cancel or await the active builder before changing its repair disposition",
            ));
        }
    }
    world_lock_tx(tx, c).await?;
    Ok(task)
}
async fn retry(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Extension(a): Extension<VerifiedMutationAdmission>,
    Json(b): Json<Retry>,
) -> Result<Json<Value>, ApiError> {
    let note = bounded_text("note", Some(b.note.clone()))?;
    if note.trim().is_empty() {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "retry_note_required",
            "reviewed retry needs a reason",
        ));
    }
    // Resolve without locks, then acquire task admission before authority/world locks.
    let mut lookup = company_os_core::database::begin_tenant_transaction(pool(&st)?, c)
        .await
        .map_err(db)?;
    let task_hint: Option<Uuid> = sqlx::query_scalar(
        "SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2",
    )
    .bind(c)
    .bind(id)
    .fetch_optional(&mut *lookup)
    .await
    .map_err(db)?
    .flatten();
    lookup.commit().await.map_err(db)?;
    let (mut tx, d) = human_decision_tx_for_task(
        &st,
        pool(&st)?,
        c,
        &h,
        &a,
        ("world_repair", id.to_string()),
        task_hint,
    )
    .await?;
    let task = lock_episode_task_tx(&mut tx, c, id).await?;
    if task != task_hint {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_task_changed",
            "repair task changed during review; retry against current state",
        ));
    }
    let ep = episode_tx(&mut tx, c, id).await?;
    if matches!(ep["stage"].as_str(), Some("closed" | "disposition")) {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_terminal",
            "terminal history cannot be retried",
        ));
    }
    let changed=sqlx::query("UPDATE company_world_repair_episodes SET builder_attempt_limit=builder_attempt_limit+3,generation=generation+1,verification_id=NULL,verifier_run_id=NULL,candidate_version_id=NULL,regression_index=NULL,stage=CASE WHEN bead_id IS NULL THEN 'queued' ELSE 'published' END,last_error=$3,updated_at=now() WHERE company_id=$1 AND id=$2 AND builder_attempt_limit<=27").bind(c).bind(id).bind(&note).execute(&mut *tx).await.map_err(db)?.rows_affected();
    if changed != 1 {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_retry_limit",
            "reviewed episode retry budget exhausted",
        ));
    }
    if b.rebase_dependencies {
        review_repair_reproduction_tx(&mut tx, c, id, &d.actor, &note, &d.governance).await?;
    }
    if let Some(task) = task {
        apply_change_tx(
            &mut tx,
            task,
            c,
            TaskChange::RetryRepair,
            &d.actor,
            "world_repair_retry_reviewed",
        )
        .await
        .map_err(db)?;
    }
    let ep = episode_tx(&mut tx, c, id).await?;
    lifecycle_tx(
        &mut tx,
        c,
        "repair_queued",
        &ep,
        &d.actor,
        PrincipalKind::Human,
        json!({"reason":"reviewed_retry","note":note}),
    )
    .await?;
    super::super::tool_catalog::record_governed_receipt_tx(&mut tx,c,&d.actor,"world_repair_retry_reviewed","world_repair",&id.to_string(),json!({"note":note,"builder_attempt_limit":ep["builder_attempt_limit"],"generation":ep["generation"]}),&d.governance).await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"repair":ep})))
}
async fn triage_intake(
    State(st): State<ConsoleState>,
    Path((c, event)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Extension(a): Extension<VerifiedMutationAdmission>,
    Json(b): Json<Triage>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(
        b.disposition.as_str(),
        "intended_rejection" | "cancelled" | "needs_triage"
    ) || b.note.trim().is_empty()
        || b.depends_on_episode_ids.is_some()
    {
        return Err(refuse(StatusCode::BAD_REQUEST,"intake_triage_invalid","unretained or expression failures require reviewed diagnosis or non-repair disposition"));
    }
    let note = bounded_text("note", Some(b.note.clone()))?;
    let (mut tx, d) = human_decision_tx(
        &st,
        pool(&st)?,
        c,
        &h,
        &a,
        ("world_failure", event.to_string()),
    )
    .await?;
    world_lock_tx(&mut tx, c).await?;
    let count=sqlx::query("UPDATE company_world_repair_intake SET disposition=$3,handled_at=now() WHERE company_id=$1 AND source_event_id=$2 AND episode_id IS NULL").bind(c).bind(event).bind(&b.disposition).execute(&mut *tx).await.map_err(db)?.rows_affected();
    if count != 1 {
        return Err(refuse(
            StatusCode::CONFLICT,
            "intake_has_episode",
            "triage this incident through its repair episode",
        ));
    }
    super::super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        c,
        &d.actor,
        "world_failure_triaged",
        "world_failure",
        &event.to_string(),
        json!({"disposition":b.disposition,"note":note}),
        &d.governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"source_event_id":event,"disposition":b.disposition}),
    ))
}

async fn triage(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Extension(a): Extension<VerifiedMutationAdmission>,
    Json(b): Json<Triage>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(
        b.disposition.as_str(),
        "eligible" | "intended_rejection" | "cancelled" | "needs_triage"
    ) || b.note.trim().is_empty()
    {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "triage_invalid",
            "attributable disposition and note required",
        ));
    }
    // Resolve without locks, then acquire task admission before authority/world locks.
    let mut lookup = company_os_core::database::begin_tenant_transaction(pool(&st)?, c)
        .await
        .map_err(db)?;
    let task_hint: Option<Uuid> = sqlx::query_scalar(
        "SELECT task_id FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2",
    )
    .bind(c)
    .bind(id)
    .fetch_optional(&mut *lookup)
    .await
    .map_err(db)?
    .flatten();
    lookup.commit().await.map_err(db)?;
    let (mut tx, d) = human_decision_tx_for_task(
        &st,
        pool(&st)?,
        c,
        &h,
        &a,
        ("world_repair", id.to_string()),
        task_hint,
    )
    .await?;
    let task = lock_episode_task_tx(&mut tx, c, id).await?;
    if task != task_hint {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_task_changed",
            "repair task changed during review; retry against current state",
        ));
    }
    let ep = episode_tx(&mut tx, c, id).await?;
    if ep["stage"] == "closed" {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_closed",
            "closed history cannot be rewritten",
        ));
    }
    let note = bounded_text("note", Some(b.note.clone()))?;
    if let Some(dependencies) = &b.depends_on_episode_ids {
        let published:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_publications WHERE company_id=$1 AND episode_id=$2)").bind(c).bind(id).fetch_one(&mut *tx).await.map_err(db)?;
        if published {
            return Err(refuse(StatusCode::CONFLICT,"repair_publication_immutable","review work prerequisites before publication; published dependency changes require explicit reconciliation"));
        }
        if dependencies.len() > 20 || dependencies.contains(&id) {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                "repair_dependencies_invalid",
                "at most twenty distinct external prerequisite episodes",
            ));
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_world_repair_episodes WHERE company_id=$1 AND id=ANY($2)",
        )
        .bind(c)
        .bind(dependencies)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        if count != dependencies.len() as i64 {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                "repair_dependency_missing",
                "every distinct prerequisite must belong to this company",
            ));
        }
        sqlx::query(
            "DELETE FROM company_world_repair_dependencies WHERE company_id=$1 AND episode_id=$2",
        )
        .bind(c)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        for dependency in dependencies {
            let cycle:bool=sqlx::query_scalar("WITH RECURSIVE chain(id) AS (SELECT $3::uuid UNION SELECT d.depends_on_episode_id FROM company_world_repair_dependencies d JOIN chain ON d.episode_id=chain.id WHERE d.company_id=$1) SELECT EXISTS(SELECT 1 FROM chain WHERE id=$2)").bind(c).bind(id).bind(dependency).fetch_one(&mut *tx).await.map_err(db)?;
            if cycle {
                return Err(refuse(
                    StatusCode::CONFLICT,
                    "repair_dependency_cycle",
                    "reviewed prerequisites would create a cycle",
                ));
            }
            sqlx::query("INSERT INTO company_world_repair_dependencies(company_id,episode_id,depends_on_episode_id,decided_by,note) VALUES($1,$2,$3,$4,$5)").bind(c).bind(id).bind(dependency).bind(&d.actor).bind(&note).execute(&mut *tx).await.map_err(db)?;
        }
    }
    let stage = if b.disposition == "eligible" {
        "queued"
    } else if b.disposition == "needs_triage" {
        "reconciliation_required"
    } else {
        "disposition"
    };
    sqlx::query("UPDATE company_world_repair_episodes SET stage=$3,last_error=$4,generation=generation+1,verification_id=NULL,verifier_run_id=NULL,updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).bind(stage).bind(&note).execute(&mut *tx).await.map_err(db)?;
    if b.rebase_dependencies {
        if b.disposition != "eligible" {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                "repair_rebase_disposition",
                "dependency reproduction review requires eligible disposition",
            ));
        }
        review_repair_reproduction_tx(&mut tx, c, id, &d.actor, &note, &d.governance).await?;
    }
    if b.disposition == "eligible" {
        sqlx::query("UPDATE company_world_repair_intake SET disposition='eligible' WHERE company_id=$1 AND episode_id=$2").bind(c).bind(id).execute(&mut *tx).await.map_err(db)?;
    }
    if let Some(task) = task {
        sqlx::query("UPDATE tasks SET requires_human=$3,state=CASE WHEN $3 THEN 'blocked' ELSE 'open' END,checked_out_by=NULL,checked_out_until=NULL,updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(task).bind(b.disposition!="eligible").execute(&mut *tx).await.map_err(db)?;
    }
    let ep = episode_tx(&mut tx, c, id).await?;
    lifecycle_tx(
        &mut tx,
        c,
        if stage == "disposition" {
            "repair_disposition"
        } else {
            "repair_queued"
        },
        &ep,
        &d.actor,
        PrincipalKind::Human,
        json!({"disposition":b.disposition}),
    )
    .await?;
    super::super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        c,
        &d.actor,
        "world_repair_triaged",
        "world_repair",
        &id.to_string(),
        json!({"disposition":b.disposition,"note":b.note}),
        &d.governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"stage":stage})))
}

async fn lifecycle_tx(
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    kind: &str,
    ep: &Value,
    actor: &str,
    actor_kind: PrincipalKind,
    extra: Value,
) -> Result<Uuid, ApiError> {
    let mut payload = json!({"episode_id":ep["id"],"bead_id":ep["bead_id"],"task_id":ep["task_id"],"candidate_version_id":ep["candidate_version_id"],"verification_id":ep["verification_id"],"generation":ep["generation"],"stage":ep["stage"]});
    if let (Some(p), Some(e)) = (payload.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    insert_event_tx(
        tx,
        c,
        kind,
        ep["name"].as_str().unwrap_or("repair"),
        ep["failed_version_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok()),
        (actor, actor_kind),
        payload,
    )
    .await
}
