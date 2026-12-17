//! Separate, authenticated trace-skill release transitions. Observation never grants authority.
use super::*;

#[derive(Deserialize)]
pub(super) struct ActivateBody {
    pub expected_skill_content_digest: String,
    pub expected_generation: i64,
    pub regression_eval_run_id: Uuid,
    pub held_out_eval_run_id: Uuid,
    pub canary_eval_run_id: Uuid,
    pub rollback_reason: String,
}

#[derive(Deserialize)]
pub(super) struct TransitionBody {
    expected_skill_content_digest: String,
    expected_generation: i64,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    trace_ids: Vec<Uuid>,
}

pub(super) async fn refusal(
    st: &ConsoleState,
    company: Uuid,
    id: Uuid,
    result: &Result<Json<Value>, (StatusCode, Json<Value>)>,
) {
    if let Err((status, Json(error))) = result {
        if status.is_client_error() {
            super::super::http_worker::record_governance_refusal(
                st,
                company,
                "company-os-admission",
                "trace_skill_promotion_refused",
                "trace_skill_promotion",
                id.to_string(),
                *status,
                error,
            )
            .await;
        }
    }
}

pub(super) async fn review_trace_skill_promotion(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<TransitionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let result = trace_skill_lifecycle_transition(&st, company, id, &headers, body, "review").await;
    refusal(&st, company, id, &result).await;
    result
}
pub(super) async fn monitor_trace_skill_promotion(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<TransitionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let result =
        trace_skill_lifecycle_transition(&st, company, id, &headers, body, "monitor").await;
    refusal(&st, company, id, &result).await;
    result
}
pub(super) async fn rollback_trace_skill_promotion(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<TransitionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let result =
        trace_skill_lifecycle_transition(&st, company, id, &headers, body, "rollback").await;
    refusal(&st, company, id, &result).await;
    result
}

fn conflict(code: &str, error: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::CONFLICT,
        Json(json!({"code":code,"error":error})),
    )
}

pub(super) async fn activation_gate_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company: Uuid,
    slug: &str,
    digest: &str,
    verifier: Option<Uuid>,
    reviewer: Option<Uuid>,
    generation: i64,
    activator: Uuid,
    proposer: Uuid,
    body: &ActivateBody,
) -> Result<(), (StatusCode, Json<Value>)> {
    if digest != body.expected_skill_content_digest || generation != body.expected_generation {
        return Err(conflict(
            "trace_skill_stale_generation",
            "candidate digest or activation generation changed",
        ));
    }
    let (Some(verifier), Some(reviewer)) = (verifier, reviewer) else {
        return Err(conflict(
            "trace_skill_review_required",
            "separate verification and review must precede activation",
        ));
    };
    if activator == verifier || activator == reviewer || activator == proposer {
        return Err(conflict(
            "trace_skill_separate_activator_required",
            "activation requires a distinct authenticated human identity",
        ));
    }
    if body.rollback_reason.trim().is_empty()
        || body.held_out_eval_run_id == body.canary_eval_run_id
        || body.held_out_eval_run_id == body.regression_eval_run_id
        || body.canary_eval_run_id == body.regression_eval_run_id
    {
        return Err(conflict("trace_skill_rollout_plan_required", "distinct regression, held-out and bounded-canary runs and a rollback plan are required"));
    }
    let current_dataset: String =
        sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
            .bind(company)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;
    for (id, kind) in [
        (body.held_out_eval_run_id, "held_out"),
        (body.canary_eval_run_id, "bounded_canary"),
    ] {
        let evidence: Option<(bool, i32, Option<String>, Option<String>, Option<String>, Option<String>, SqlxJson<Value>)> = sqlx::query_as("SELECT passed,n_tasks,skill_slug,skill_version,scorer_version,dataset_content_hash,summary FROM company_eval_runs WHERE company_id=$1 AND id=$2 FOR SHARE")
            .bind(company).bind(id).fetch_optional(&mut **tx).await.map_err(db_err)?;
        let Some((passed, count, skill, version, scorer, dataset, summary)) = evidence else {
            return Err(conflict(
                "trace_skill_rollout_evidence_required",
                "rollout evaluation is absent in this company",
            ));
        };
        let summary = summary.0;
        let common = passed
            && count > 0
            && skill.as_deref() == Some(slug)
            && version.as_deref() == Some(digest)
            && scorer.as_deref().is_some_and(|s| !s.trim().is_empty())
            && dataset.as_deref() == Some(current_dataset.as_str())
            && summary.get("promotion_domain").and_then(Value::as_str) == Some("trace_skill")
            && summary.get("evaluation_kind").and_then(Value::as_str) == Some(kind)
            && summary.get("candidate_digest").and_then(Value::as_str) == Some(digest)
            && summary.get("baseline_digest").and_then(Value::as_str) == Some("absent");
        let bounded = kind != "bounded_canary"
            || (summary.get("bounded").and_then(Value::as_bool) == Some(true)
                && summary.get("rollback_ready").and_then(Value::as_bool) == Some(true)
                && summary
                    .get("rollback_target_digest")
                    .and_then(Value::as_str)
                    == Some("absent")
                && summary
                    .get("max_runs")
                    .and_then(Value::as_i64)
                    .is_some_and(|limit| (1..=100).contains(&limit) && i64::from(count) <= limit));
        if !common || !bounded {
            return Err(conflict("trace_skill_rollout_evidence_not_attributable", "held-out/canary evidence does not bind this exact candidate, current dataset, absent baseline and bounded rollback contract"));
        }
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct LifecycleRow {
    status: String,
    skill_content_digest: String,
    proposed_body: String,
    proposed_skill_slug: String,
    activated_skill_content_sha256: Option<String>,
    proposed_memory_title: Option<String>,
    proposed_memory_body: Option<String>,
    proposed_by: String,
    verifier_identity_id: Option<Uuid>,
    reviewer_identity_id: Option<Uuid>,
    activation_generation: i64,
    promoted_skill_id: Option<Uuid>,
    promoted_memory_id: Option<Uuid>,
    activated_at: Option<chrono::DateTime<chrono::Utc>>,
}

async fn trace_skill_lifecycle_transition(
    st: &ConsoleState,
    company: Uuid,
    id: Uuid,
    headers: &HeaderMap,
    body: TransitionBody,
    action: &str,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = &st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(db_err)?;
    let (actor, auth, governance) =
        trace_human_approval_guard_tx(&mut tx, company, headers, "").await?;
    let authority = super::super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company,
        &actor,
        auth.as_ref()
            .ok_or_else(super::super::tool_call_approvals::human_membership_required)?,
    )
    .await
    .map_err(db_err)?
    .ok_or_else(super::super::tool_call_approvals::human_membership_required)?;
    if !matches!(authority.role.as_str(), "owner" | "admin")
        && governance
            .pointer("/delegation/mode")
            .and_then(Value::as_str)
            != Some("delegated")
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"code":"trace_skill_human_authority_required","error":"owner/admin or delegated human approval authority required"}),
            ),
        ));
    }
    let row: LifecycleRow = sqlx::query_as("SELECT status,skill_content_digest,proposed_body,proposed_skill_slug,activated_skill_content_sha256,proposed_memory_title,proposed_memory_body,proposed_by,verifier_identity_id,reviewer_identity_id,activation_generation,promoted_skill_id,promoted_memory_id,activated_at FROM trace_skill_promotions WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(company).bind(id).fetch_optional(&mut *tx).await.map_err(db_err)?
        .ok_or_else(|| (StatusCode::NOT_FOUND, Json(json!({"error":"trace skill promotion not found"}))))?;
    if row.skill_content_digest != body.expected_skill_content_digest
        || row.activation_generation != body.expected_generation
        || skill_body_digest(&row.proposed_body) != row.skill_content_digest
    {
        return Err(conflict(
            "trace_skill_stale_generation",
            "candidate digest or activation generation changed",
        ));
    }
    let payload;
    if action == "review" {
        if row.status != "verified"
            || row.reviewer_identity_id.is_some()
            || row.verifier_identity_id == Some(authority.human_identity_id)
            || row.proposed_by == actor
            || body.reason.trim().is_empty()
        {
            return Err(conflict(
                "trace_skill_separate_reviewer_required",
                "verified candidate requires a distinct human review with a reason",
            ));
        }
        // Identity comparison, not an actor label: different memberships/tokens of the same human are still one reviewer.
        let proposer: Option<Uuid> = sqlx::query_scalar("SELECT COALESCE(m.human_identity_id,t.principal_id) FROM governance_events e JOIN company_principal_tokens t ON t.company_id=e.company_id AND t.id=(e.payload #>> '{governance,principal_token_id}')::uuid LEFT JOIN company_human_memberships m ON t.principal_kind='human_membership' AND m.company_id=t.company_id AND m.id=t.principal_id WHERE e.company_id=$1 AND e.subject_id=$2 AND e.action='trace_skill_proposed' AND e.origin='system' ORDER BY e.created_at LIMIT 1")
            .bind(company).bind(id.to_string()).fetch_optional(&mut *tx).await.map_err(db_err)?;
        if proposer.is_none() || proposer == Some(authority.human_identity_id) {
            return Err(conflict(
                "trace_skill_separate_reviewer_required",
                "reviewer must differ from the immutable proposer identity",
            ));
        }
        sqlx::query("UPDATE trace_skill_promotions SET reviewer_identity_id=$3,reviewed_at=now(),updated_at=now() WHERE company_id=$1 AND id=$2")
            .bind(company).bind(id).bind(authority.human_identity_id).execute(&mut *tx).await.map_err(db_err)?;
        payload = json!({"status":"verified","reviewer_identity_id":authority.human_identity_id,"reason":redact_secret_text(&body.reason),"runtime_changed":false});
    } else {
        if row.status != "promoted" {
            return Err(conflict(
                "trace_skill_not_active",
                "only the exact activated generation can be observed or rolled back",
            ));
        }
        let skill_id = row.promoted_skill_id.ok_or_else(|| {
            conflict(
                "trace_skill_activation_missing",
                "activated skill is missing",
            )
        })?;
        let skill: Option<(String, String, String, String, SqlxJson<Value>)> = sqlx::query_as("SELECT body,source,lifecycle,content_sha256,metadata FROM company_skills WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company).bind(skill_id).fetch_optional(&mut *tx).await.map_err(db_err)?;
        if !skill
            .as_ref()
            .is_some_and(|(content, source, lifecycle, content_sha256, metadata)| {
                skill_body_digest(content) == row.skill_content_digest
                    && source == "trace2skill"
                    && row.activated_skill_content_sha256.as_deref()
                        == Some(content_sha256.as_str())
                    && lifecycle == "promoted"
                    && metadata
                        .0
                        .pointer("/provenance/trace_skill_promotion_id")
                        .and_then(Value::as_str)
                        == Some(id.to_string().as_str())
                    && metadata
                        .0
                        .pointer("/provenance/activation_generation")
                        .and_then(Value::as_i64)
                        == Some(row.activation_generation)
            })
        {
            return Err(conflict(
                "trace_skill_activation_changed",
                "activated catalog skill no longer matches the promotion generation",
            ));
        }
        if action == "monitor" {
            if body.trace_ids.is_empty() || body.trace_ids.len() > 100 {
                return Err(conflict(
                    "trace_skill_observation_required",
                    "one to 100 exact server-observed traces are required",
                ));
            }
            let mut distinct = std::collections::HashSet::new();
            let mut outcomes = Vec::new();
            for trace_id in body.trace_ids {
                if !distinct.insert(trace_id) {
                    return Err(conflict(
                        "trace_skill_duplicate_observation",
                        "duplicate trace observations are refused",
                    ));
                }
                let observed: Option<(String,)> = sqlx::query_as("SELECT outcome FROM agent_run_traces WHERE company_id=$1 AND id=$2 AND skill_snapshot_body_hash=$3 AND created_at >= $4 AND skill_snapshot_slug=$5 AND outcome IN ('success','error','cancelled') FOR SHARE")
                    .bind(company).bind(trace_id).bind(&row.skill_content_digest).bind(row.activated_at).bind(&row.proposed_skill_slug).fetch_optional(&mut *tx).await.map_err(db_err)?;
                let Some((outcome,)) = observed else {
                    return Err(conflict(
                        "trace_skill_observation_not_attributable",
                        "trace does not bind the activated candidate and rollout period",
                    ));
                };
                outcomes.push(json!({"trace_id":trace_id,"outcome":outcome}));
            }
            payload = json!({"activation_generation":row.activation_generation,"observed_traces":outcomes,"automatic_rollback":false});
            sqlx::query("UPDATE trace_skill_promotions SET rollout_observations=rollout_observations || jsonb_build_array($3::jsonb),updated_at=now() WHERE company_id=$1 AND id=$2")
                .bind(company).bind(id).bind(SqlxJson(payload.clone())).execute(&mut *tx).await.map_err(db_err)?;
        } else {
            if body.reason.trim().is_empty() {
                return Err(conflict(
                    "trace_skill_rollback_reason_required",
                    "manual rollback requires an attributable reason",
                ));
            }
            if let Some(memory_id) = row.promoted_memory_id {
                let changed = sqlx::query("UPDATE company_memory_entries SET valid_to=now(),is_latest=false WHERE company_id=$1 AND id=$2 AND source='trace2skill' AND source_uri=$3 AND title=$4 AND body=$5 AND NOT EXISTS(SELECT 1 FROM memory_revs r WHERE r.company_id=$1 AND r.memory_id=$2)")
                    .bind(company).bind(memory_id).bind(format!("trace-skill-promotion://{id}"))
                    .bind(&row.proposed_memory_title).bind(&row.proposed_memory_body).execute(&mut *tx).await.map_err(db_err)?;
                if changed.rows_affected() != 1 {
                    return Err(conflict(
                        "trace_skill_memory_ownership_changed",
                        "promoted memory changed or is not exclusively owned by this promotion",
                    ));
                }
            }
            sqlx::query("UPDATE company_skills SET lifecycle='retired',metadata=jsonb_set(jsonb_set(metadata,'{enabled}','false'),'{lifecycle}','\"retired\"'),updated_at=now() WHERE company_id=$1 AND id=$2")
                .bind(company).bind(skill_id).execute(&mut *tx).await.map_err(db_err)?;
            sqlx::query("UPDATE trace_skill_promotions SET status='rolled_back',rolled_back_at=now(),rollback_reason=$3,rollback_identity_id=$4,updated_at=now() WHERE company_id=$1 AND id=$2")
                .bind(company).bind(id).bind(redact_secret_text(&body.reason)).bind(authority.human_identity_id).execute(&mut *tx).await.map_err(db_err)?;
            payload = json!({"status":"rolled_back","skill_id":skill_id,"memory_id":row.promoted_memory_id,"activation_generation":row.activation_generation,"reason":redact_secret_text(&body.reason)});
        }
    }
    record_trace_promotion_event(
        &mut tx,
        company,
        &actor,
        id,
        &format!("trace_skill_{action}"),
        payload.clone(),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(payload))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }
    fn transition_body(digest: &str, generation: i64) -> TransitionBody {
        TransitionBody {
            expected_skill_content_digest: digest.into(),
            expected_generation: generation,
            reason: "Reviewed exact candidate and prepared manual retirement".into(),
            trace_ids: vec![],
        }
    }
    async fn refused_receipt(pool: &sqlx::PgPool, company: Uuid, id: Uuid, code: &str) {
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='trace_skill_promotion_refused' AND payload->'detail'->>'code'=$3")
            .bind(company).bind(id.to_string()).bind(code).fetch_one(pool).await.unwrap();
        assert!(count > 0, "refusal {code} requires a durable receipt");
    }
    pub(crate) async fn release_verified_candidate(
        state: &ConsoleState,
        pool: &sqlx::PgPool,
        company: Uuid,
        id: Uuid,
        task: Uuid,
        regression: Uuid,
        digest: &str,
        verifier_headers: HeaderMap,
    ) {
        let refused = review_trace_skill_promotion(
            State(state.clone()),
            Path((company, id)),
            verifier_headers.clone(),
            Json(transition_body(digest, 0)),
        )
        .await
        .unwrap_err();
        assert_eq!(
            refused.1 .0["code"],
            "trace_skill_separate_reviewer_required"
        );
        refused_receipt(pool, company, id, "trace_skill_separate_reviewer_required").await;
        let reviewer =
            super::super::super::tool_call_approvals::seed_test_human_decision_authority(
                pool, company, "reviewer", "owner",
            )
            .await;
        let Json(reviewed) = review_trace_skill_promotion(
            State(state.clone()),
            Path((company, id)),
            headers(&reviewer.principal_token),
            Json(transition_body(digest, 0)),
        )
        .await
        .unwrap();
        assert_eq!(reviewed["runtime_changed"], false);
        let dataset: String = sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
            .bind(company)
            .fetch_one(pool)
            .await
            .unwrap();
        let mut evals = vec![];
        for kind in ["held_out", "bounded_canary"] {
            let summary = json!({"promotion_domain":"trace_skill","evaluation_kind":kind,"candidate_digest":digest,"baseline_digest":"absent","bounded":true,"rollback_ready":true,"rollback_target_digest":"absent","max_runs":3});
            let eval: Uuid = sqlx::query_scalar("INSERT INTO company_eval_runs(company_id,candidate,n_tasks,passed,skill_slug,skill_version,scorer_version,dataset_content_hash,summary) VALUES($1,'trace-skill-release',3,true,'repeatable-skill',$2,'harness-v1',$3,$4) RETURNING id")
                .bind(company).bind(digest).bind(&dataset).bind(SqlxJson(summary)).fetch_one(pool).await.unwrap();
            evals.push(eval);
        }
        let activation = || ActivateBody {
            expected_skill_content_digest: digest.into(),
            expected_generation: 0,
            regression_eval_run_id: regression,
            held_out_eval_run_id: evals[0],
            canary_eval_run_id: evals[1],
            rollback_reason: "Retire this exact generation and preserve history".into(),
        };
        let refused = activate_trace_skill_promotion(
            State(state.clone()),
            Path((company, id)),
            headers(&reviewer.principal_token),
            Json(activation()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            refused.1 .0["code"],
            "trace_skill_separate_activator_required"
        );
        refused_receipt(pool, company, id, "trace_skill_separate_activator_required").await;
        let activator =
            super::super::super::tool_call_approvals::seed_test_human_decision_authority(
                pool,
                company,
                "activator",
                "owner",
            )
            .await;
        // Merely passing a dataset revision is not held-out classification.
        sqlx::query("UPDATE company_eval_runs SET summary=summary-'evaluation_kind' WHERE id=$1")
            .bind(evals[0])
            .execute(pool)
            .await
            .unwrap();
        let refused = activate_trace_skill_promotion(
            State(state.clone()),
            Path((company, id)),
            headers(&activator.principal_token),
            Json(activation()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            refused.1 .0["code"],
            "trace_skill_rollout_evidence_not_attributable"
        );
        refused_receipt(
            pool,
            company,
            id,
            "trace_skill_rollout_evidence_not_attributable",
        )
        .await;
        sqlx::query("UPDATE company_eval_runs SET summary=jsonb_set(summary,'{evaluation_kind}','\"held_out\"') WHERE id=$1").bind(evals[0]).execute(pool).await.unwrap();
        let Json(active) = activate_trace_skill_promotion(
            State(state.clone()),
            Path((company, id)),
            headers(&activator.principal_token),
            Json(activation()),
        )
        .await
        .unwrap();
        assert_eq!(active["status"], "promoted");
        assert_eq!(active["activation_generation"], 1);
        let model: Option<String> = sqlx::query_scalar("SELECT promotion_evidence->>'validated_on_model' FROM company_skills WHERE company_id=$1 AND slug='repeatable-skill'").bind(company).fetch_one(pool).await.unwrap();
        assert_eq!(model.as_deref(), Some("probe-model-1"));
        let observed: Uuid = sqlx::query_scalar("INSERT INTO agent_run_traces(company_id,task_id,actor,prompt_hash,outcome,skill_snapshot_slug,skill_snapshot_body_hash,created_at) VALUES($1,$2,'worker','post-activation','error','repeatable-skill',$3,clock_timestamp()) RETURNING id")
            .bind(company).bind(task).bind(digest).fetch_one(pool).await.unwrap();
        let mut body = transition_body(digest, 1);
        body.trace_ids = vec![observed];
        let Json(monitored) = monitor_trace_skill_promotion(
            State(state.clone()),
            Path((company, id)),
            headers(&activator.principal_token),
            Json(body),
        )
        .await
        .unwrap();
        assert_eq!(monitored["observed_traces"][0]["outcome"], "error");
        let still_active: String = sqlx::query_scalar(
            "SELECT status FROM trace_skill_promotions WHERE company_id=$1 AND id=$2",
        )
        .bind(company)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            still_active, "promoted",
            "a failing observation must never automatically retire a skill"
        );
        let refused = rollback_trace_skill_promotion(
            State(state.clone()),
            Path((company, id)),
            headers(&activator.principal_token),
            Json(transition_body(digest, 0)),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.1 .0["code"], "trace_skill_stale_generation");
        refused_receipt(pool, company, id, "trace_skill_stale_generation").await;
        let foreign: Uuid = sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES('trace-foreign-release','Foreign release') RETURNING id").fetch_one(pool).await.unwrap();
        let refused = rollback_trace_skill_promotion(
            State(state.clone()),
            Path((foreign, id)),
            headers(&activator.principal_token),
            Json(transition_body(digest, 1)),
        )
        .await
        .unwrap_err();
        assert!(
            refused.0.is_client_error(),
            "foreign company cannot retire this generation"
        );
        let foreign_receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='trace_skill_promotion_refused'").bind(foreign).bind(id.to_string()).fetch_one(pool).await.unwrap();
        assert_eq!(
            foreign_receipts, 1,
            "foreign tenant refusal must be ledgered"
        );
        let Json(retired) = rollback_trace_skill_promotion(
            State(state.clone()),
            Path((company, id)),
            headers(&activator.principal_token),
            Json(transition_body(digest, 1)),
        )
        .await
        .unwrap();
        assert_eq!(retired["status"], "rolled_back");
        let projected: (String,bool) = sqlx::query_as("SELECT lifecycle,(metadata->>'enabled')::bool FROM company_skills WHERE company_id=$1 AND slug='repeatable-skill'").bind(company).fetch_one(pool).await.unwrap();
        assert_eq!(projected, ("retired".into(), false));
        let retained: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action IN ('trace_skill_verified','trace_skill_review','trace_skill_promoted','trace_skill_monitor','trace_skill_rollback')").bind(company).bind(id.to_string()).fetch_one(pool).await.unwrap();
        assert_eq!(
            retained, 5,
            "each separated lifecycle transition must retain its audit event"
        );
    }
}
