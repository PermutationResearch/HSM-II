//! Publish server-authored evidence into the governed external gate policy.
use super::*;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Observation {
    generation: i64,
    evidence_digest: String,
    intent_id: Uuid,
    lease_id: Uuid,
    status: String,
}
pub(super) async fn get(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let result = get_inner(State(st.clone()), Path((c, id)), h).await;
    if let Err(refusal) = &result {
        super::publication::record_boundary_refusal(&st, c, id, "world_repair_gate_get", refusal)
            .await;
    }
    result
}

async fn get_inner(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(&st)?, c)
        .await
        .map_err(db)?;
    super::super::super::bead_outbox::authenticate_executor_tx(&mut tx, c, &h).await?;
    world_lock_tx(&mut tx, c).await?;
    let ep = episode_tx(&mut tx, c, id).await?;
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
            "gate publication enrollment binding changed",
        ));
    }
    let enrolled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_enrollment WHERE company_id=$1 AND publish)").bind(c).fetch_one(&mut *tx).await.map_err(db)?;
    if !enrolled {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "beads_not_enrolled",
            "current publishing enrollment required",
        ));
    }
    let row=sqlx::query("SELECT v.*,e.verifier_run_id FROM company_world_repair_verifications v JOIN company_world_repair_episodes e ON e.company_id=v.company_id AND e.verification_id=v.id WHERE e.company_id=$1 AND e.id=$2 AND v.generation=e.generation").bind(c).bind(id).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||refuse(StatusCode::CONFLICT,"verification_required","current deterministic verification report required"))?;
    let generation: i64 = row.get("generation");
    let verification: Uuid = row.get("id");
    let report_hash: String = row.get("report_sha256");
    let run: Option<Uuid> = row.get("verifier_run_id");
    let report: Value = row.get("report");
    let passed: bool = row.get("passed");
    let bound:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM bead_task_correlations WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND phase='completed' AND outcome='success' AND receipt_id IS NOT NULL)").bind(c).bind(ep["task_id"].as_str().and_then(|s|Uuid::parse_str(s).ok())).bind(run).fetch_one(&mut *tx).await.map_err(db)?;
    let identity = json!({"generation":generation,"verification_id":verification,"report_sha256":report_hash,"run_id":run});
    let digest = sha256_hex(&serde_json::to_vec(&identity).map_err(db)?);
    let evidence=format!("companyos-world-repair:{id}:generation:{generation}:verification:{verification}:digest:{digest}");
    let candidate_accepted:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_versions v JOIN company_world_heads h ON h.company_id=v.company_id AND h.version_id=v.id AND h.status='active' WHERE v.company_id=$1 AND v.id=$2 AND v.status='accepted' AND v.decided_by IS NOT NULL)").bind(c).bind(ep["candidate_version_id"].as_str().and_then(|s|Uuid::parse_str(s).ok())).fetch_one(&mut *tx).await.map_err(db)?;
    let gate = |name: &str, ok: bool| json!({"gate":name,"status":if ok{"pass"}else{"fail"},"evidence":evidence,"provider":"company-os-world-verifier"});
    let payload = json!({"generation":generation,"evidence_digest":digest,"bead_id":ep["bead_id"],"gates":[gate("world_candidate_accepted",candidate_accepted),gate("world_regression_verified",passed),gate("world_dependencies_verified",report.pointer("/dependent_checks/ok").and_then(Value::as_bool).unwrap_or(false)),gate("world_completion_bound",passed&&bound)],"verification_id":verification,"run_id":run});
    let intent=sqlx::query("INSERT INTO company_world_repair_gate_publications(company_id,episode_id,generation,evidence_digest,verification_id,payload) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(company_id,episode_id,generation,evidence_digest) DO UPDATE SET payload=company_world_repair_gate_publications.payload RETURNING id,lease_id,status").bind(c).bind(id).bind(generation).bind(&digest).bind(verification).bind(&payload).fetch_one(&mut *tx).await.map_err(db)?;
    let mut result = payload;
    result["intent_id"] = json!(intent.get::<Uuid, _>("id"));
    result["lease_id"] = json!(intent.get::<Uuid, _>("lease_id"));
    result["status"] = json!(intent.get::<String, _>("status"));
    tx.commit().await.map_err(db)?;
    Ok(Json(result))
}
pub(super) async fn observe(
    State(st): State<ConsoleState>,
    Path((c, id)): Path<(Uuid, Uuid)>,
    h: HeaderMap,
    Json(b): Json<Observation>,
) -> Result<Json<Value>, ApiError> {
    let result = observe_inner(State(st.clone()), Path((c, id)), h, Json(b)).await;
    if let Err(refusal) = &result {
        super::publication::record_boundary_refusal(
            &st,
            c,
            id,
            "world_repair_gate_observe",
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
    Json(b): Json<Observation>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(&st)?, c)
        .await
        .map_err(db)?;
    super::super::super::bead_outbox::authenticate_executor_tx(&mut tx, c, &h).await?;
    let enrolled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_enrollment WHERE company_id=$1 AND publish)").bind(c).fetch_one(&mut *tx).await.map_err(db)?;
    if !enrolled {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "beads_not_enrolled",
            "gate observation publishing authority revoked",
        ));
    }
    world_lock_tx(&mut tx, c).await?;
    let ep = episode_tx(&mut tx, c, id).await?;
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
            "gate publication enrollment binding changed",
        ));
    }
    if !matches!(b.status.as_str(), "observed" | "ambiguous")
        || ep["generation"].as_i64() != Some(b.generation)
    {
        return Err(refuse(
            StatusCode::CONFLICT,
            "gate_generation_stale",
            "matching current generation and observation required",
        ));
    }
    let observed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_gate_publications WHERE company_id=$1 AND episode_id=$2 AND id=$3 AND lease_id=$4 AND generation=$5 AND evidence_digest=$6 AND verification_id=$7 AND status='observed' AND enrollment_snapshot=company_world_repair_policy(company_id))").bind(c).bind(id).bind(b.intent_id).bind(b.lease_id).bind(b.generation).bind(&b.evidence_digest).bind(ep["verification_id"].as_str().and_then(|s|Uuid::parse_str(s).ok())).fetch_one(&mut *tx).await.map_err(db)?;
    if observed {
        tx.commit().await.map_err(db)?;
        return Ok(Json(json!({"recorded":false,"status":"observed"})));
    }
    let count=sqlx::query("UPDATE company_world_repair_gate_publications SET status=$7,observed_at=now() WHERE company_id=$1 AND episode_id=$2 AND id=$3 AND lease_id=$4 AND generation=$5 AND evidence_digest=$6 AND verification_id=$8 AND enrollment_snapshot=company_world_repair_policy(company_id)").bind(c).bind(id).bind(b.intent_id).bind(b.lease_id).bind(b.generation).bind(&b.evidence_digest).bind(&b.status).bind(ep["verification_id"].as_str().and_then(|s|Uuid::parse_str(s).ok())).execute(&mut *tx).await.map_err(db)?.rows_affected();
    if count != 1 {
        return Err(refuse(
            StatusCode::CONFLICT,
            "gate_identity_mismatch",
            "exact gate publication intent required",
        ));
    }
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"recorded":true,"status":b.status})))
}
