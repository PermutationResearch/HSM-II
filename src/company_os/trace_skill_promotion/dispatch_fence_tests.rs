use super::*;

fn launch(started: Option<bool>, reused: Option<bool>, run_id: Option<&str>) -> Value {
    let mut value = json!({});
    if let Some(started) = started {
        value["started"] = json!(started);
    }
    if let Some(reused) = reused {
        value["reused"] = json!(reused);
    }
    if let Some(run_id) = run_id {
        value["run_id"] = json!(run_id);
    }
    value
}

#[test]
fn dispatch_validation_requires_a_new_non_reused_run() {
    let run_id = Uuid::new_v4();
    assert_eq!(
        validate_trace_rerun_dispatch(&launch(Some(true), Some(false), Some(&run_id.to_string()),)),
        Ok(run_id)
    );
    assert_eq!(
        validate_trace_rerun_dispatch(&launch(Some(false), Some(true), Some(&run_id.to_string()),)),
        Err(TraceRerunDispatchRefusal::Reused)
    );
    assert_eq!(
        validate_trace_rerun_dispatch(&launch(None, Some(false), Some(&run_id.to_string()))),
        Err(TraceRerunDispatchRefusal::NotStarted)
    );
    assert_eq!(
        validate_trace_rerun_dispatch(&launch(Some(true), None, Some(&run_id.to_string()))),
        Err(TraceRerunDispatchRefusal::ReuseNotDisclaimed)
    );
    assert_eq!(
        validate_trace_rerun_dispatch(&launch(Some(true), Some(false), Some("not-a-uuid"))),
        Err(TraceRerunDispatchRefusal::InvalidRunId)
    );
}

async fn seed_company_trace_task(
    pool: &sqlx::PgPool,
    slug: &str,
    outcome: &str,
) -> (Uuid, Uuid, Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'rerun task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let trace_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome) VALUES($1,'worker','dispatch-fence',$2) RETURNING id",
    )
    .bind(company_id)
    .bind(outcome)
    .fetch_one(pool)
    .await
    .unwrap();
    let promotion_id: Uuid = sqlx::query_scalar(
        "INSERT INTO trace_skill_promotions(company_id,trace_id,proposed_skill_slug,proposed_by) VALUES($1,$2,$3,'manual_test') RETURNING id",
    )
    .bind(company_id)
    .bind(trace_id)
    .bind(format!("skill-{slug}"))
    .fetch_one(pool)
    .await
    .unwrap();
    // Activation joins the promotion to an immutable authenticated proposer
    // receipt: a `trace_skill_proposed` governance event whose payload carries
    // the proposer's principal token id, keyed on `actor = proposed_by`. These
    // fixtures insert the promotion row directly, so without seeding that pair
    // every activation is refused with
    // `trace_skill_proposer_principal_id_required` before the dispatch-fence
    // rule under test is reached.
    let proposer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'manual_test','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let proposer_token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'manual_test',$2,'test','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::hash_principal_token(
        "hsm_dispatch_fence_proposer_token",
    ))
    .bind(proposer_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES($1,'manual_test','trace_skill_proposed','trace_skill_promotion',$2,
                  jsonb_build_object('governance',
                      jsonb_build_object('principal_token_id',$3::text)),
                  'medium','system')"#,
    )
    .bind(company_id)
    .bind(promotion_id.to_string())
    .bind(proposer_token_id)
    .execute(pool)
    .await
    .unwrap();

    (company_id, task_id, trace_id, promotion_id)
}

#[sqlx::test(migrations = "./migrations")]
async fn pending_source_trace_cannot_be_claimed_for_rerun(pool: sqlx::PgPool) {
    let (company_id, task_id, _, promotion_id) =
        seed_company_trace_task(&pool, "rerun-pending-source", "settlement_pending").await;
    let mut tx = pool.begin().await.unwrap();
    let claim = claim_trace_rerun_tx(&mut tx, company_id, promotion_id, task_id)
        .await
        .unwrap();
    assert_eq!(claim, TraceRerunClaim::SourceTracePending);
    tx.commit().await.unwrap();

    let stored: (Option<Uuid>, Option<chrono::DateTime<chrono::Utc>>, Option<Uuid>) =
        sqlx::query_as(
            "SELECT re_run_task_id,re_run_claimed_at,re_run_expected_run_id FROM trace_skill_promotions WHERE id=$1",
        )
        .bind(promotion_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, (None, None, None));
}

#[sqlx::test(migrations = "./migrations")]
async fn rejected_dispatch_releases_unbound_claim_with_receipt(pool: sqlx::PgPool) {
    let (company_id, task_id, _, promotion_id) =
        seed_company_trace_task(&pool, "rerun-rejected-release", "success").await;
    let mut claim_tx = pool.begin().await.unwrap();
    assert_eq!(
        claim_trace_rerun_tx(&mut claim_tx, company_id, promotion_id, task_id)
            .await
            .unwrap(),
        TraceRerunClaim::Claimed
    );
    claim_tx.commit().await.unwrap();

    let rejected = launch(Some(false), Some(true), Some(&Uuid::new_v4().to_string()));
    let mut release_tx = pool.begin().await.unwrap();
    release_unbound_trace_rerun_claim_tx(
        &mut release_tx,
        company_id,
        promotion_id,
        task_id,
        "operator",
        TraceRerunDispatchRefusal::Reused.code(),
        Some(&rejected),
        &json!({"auth_mode":"test"}),
    )
    .await
    .unwrap();
    release_tx.commit().await.unwrap();

    let stored: (
        Option<Uuid>,
        Option<Uuid>,
        Option<String>,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<Uuid>,
    ) = sqlx::query_as(
        r#"SELECT re_run_task_id,re_run_trace_id,re_run_outcome,
                  re_run_claimed_at,re_run_expected_run_id
           FROM trace_skill_promotions WHERE id=$1"#,
    )
    .bind(promotion_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored, (None, None, None, None, None));

    let receipt: (String, serde_json::Value) = sqlx::query_as(
        r#"SELECT action,payload FROM governance_events
           WHERE company_id=$1 AND subject_type='trace_skill_promotion'
             AND subject_id=$2 AND action='trace_skill_rerun_dispatch_rejected'"#,
    )
    .bind(company_id)
    .bind(promotion_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipt.0, "trace_skill_rerun_dispatch_rejected");
    assert_eq!(receipt.1["reason"], "dispatch_reused");
    assert_eq!(receipt.1["task_id"], task_id.to_string());
    assert_eq!(receipt.1["dispatch_started"], false);
    assert_eq!(receipt.1["dispatch_reused"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn promotion_list_hides_pending_and_cross_company_sources(pool: sqlx::PgPool) {
    let (company_id, _, pending_trace_id, pending_promotion_id) =
        seed_company_trace_task(&pool, "promotion-list-fence", "settlement_pending").await;
    let visible_trace_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome) VALUES($1,'worker','visible-control','success') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let visible_promotion_id: Uuid = sqlx::query_scalar(
        "INSERT INTO trace_skill_promotions(company_id,trace_id,proposed_skill_slug,proposed_by) VALUES($1,$2,'visible-control','manual_test') RETURNING id",
    )
    .bind(company_id)
    .bind(visible_trace_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let foreign_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('promotion-list-foreign','promotion-list-foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let cross_company_promotion_id: Uuid = sqlx::query_scalar(
        "INSERT INTO trace_skill_promotions(company_id,trace_id,proposed_skill_slug,proposed_by) VALUES($1,$2,'cross-company','manual_test') RETURNING id",
    )
    .bind(foreign_company_id)
    .bind(pending_trace_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let state = ConsoleState::new("/tmp/hsm-trace-promotion-list-fence".into(), Some(pool));
    let own = list_trace_skill_promotions(State(state.clone()), Path(company_id))
        .await
        .unwrap()
        .0;
    let own_rows = own["trace_skill_promotions"].as_array().unwrap();
    assert!(
        own_rows
            .iter()
            .any(|row| row["id"] == visible_promotion_id.to_string())
    );
    assert!(
        !own_rows
            .iter()
            .any(|row| row["id"] == pending_promotion_id.to_string())
    );
    let own_reflex = list_reflex_queue(
        State(state.clone()),
        Path(company_id),
        axum::extract::Query(ReflexQueueQuery {
            all: Some("true".into()),
        }),
    )
    .await
    .unwrap()
    .0;
    let own_reflex_rows = own_reflex["reflex_queue"].as_array().unwrap();
    assert!(
        own_reflex_rows
            .iter()
            .any(|row| row["id"] == visible_promotion_id.to_string())
    );
    assert!(
        !own_reflex_rows
            .iter()
            .any(|row| row["id"] == pending_promotion_id.to_string())
    );

    let foreign = list_trace_skill_promotions(State(state.clone()), Path(foreign_company_id))
        .await
        .unwrap()
        .0;
    let foreign_rows = foreign["trace_skill_promotions"].as_array().unwrap();
    assert!(
        !foreign_rows
            .iter()
            .any(|row| row["id"] == cross_company_promotion_id.to_string())
    );
    let foreign_reflex = list_reflex_queue(
        State(state),
        Path(foreign_company_id),
        axum::extract::Query(ReflexQueueQuery {
            all: Some("true".into()),
        }),
    )
    .await
    .unwrap()
    .0;
    assert!(
        !foreign_reflex["reflex_queue"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == cross_company_promotion_id.to_string())
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn pending_source_trace_cannot_be_verified_or_promoted(pool: sqlx::PgPool) {
    let (company_id, _, _, promotion_id) =
        seed_company_trace_task(&pool, "verify-pending-source", "settlement_pending").await;
    let principal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let token = "hsm_principal_verify_pending_source";
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,'owner',$2,'test','company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::hash_principal_token(token))
    .bind(principal_id)
    .execute(&pool)
    .await
    .unwrap();
    // tbh.1 fail-closed default: delegate the promotion scope so the domain
    // fence below (409) is what fires, not the authorization gate (403).
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES ($1,'owner','owner',$2,now()+interval '1 hour',
                   'company_agent',$3,'company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::SCOPE_TRACE_PROMOTION)
    .bind(principal_id)
    .execute(&pool)
    .await
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        token.parse().unwrap(),
    );
    let state = ConsoleState::new("/tmp/hsm-verify-pending-source".into(), Some(pool.clone()));
    let refusal = verify_trace_skill_promotion(
        State(state.clone()),
        Path((company_id, promotion_id)),
        headers.clone(),
        Json(VerifyTraceSkillPromotionBody {
            decision: "approve".into(),
            verifier: Some("owner".into()),
            notes: None,
            require_re_run_success: Some(false),
            regression_eval_run_id: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.0, StatusCode::CONFLICT);
    assert_eq!(refusal.1.0["code"], "trace_settlement_pending");
    let promoted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_skills WHERE company_id=$1 AND source='trace2skill'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(promoted, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn task_only_rerun_success_cannot_verify_a_different_exact_run(pool: sqlx::PgPool) {
    let (company_id, task_id, _, promotion_id) =
        seed_company_trace_task(&pool, "verify-exact-rerun-binding", "success").await;
    let principal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let token = "hsm_principal_verify_exact_rerun";
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,'owner',$2,'test','company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::hash_principal_token(token))
    .bind(principal_id)
    .execute(&pool)
    .await
    .unwrap();
    // tbh.1 fail-closed default: delegate the promotion scope so the domain
    // fence below (409) is what fires, not the authorization gate (403).
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES ($1,'owner','owner',$2,now()+interval '1 hour',
                   'company_agent',$3,'company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::SCOPE_TRACE_PROMOTION)
    .bind(principal_id)
    .execute(&pool)
    .await
    .unwrap();
    let expected_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,finished_at) VALUES($1,$2,'success',now()) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,finished_at) VALUES($1,$2,'success',now()) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_trace_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_run_traces(
               company_id,run_id,task_id,actor,prompt_hash,outcome
           ) VALUES($1,$2,$3,'worker','other-rerun','success') RETURNING id"#,
    )
    .bind(company_id)
    .bind(other_run_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"UPDATE trace_skill_promotions
           SET re_run_task_id=$2,re_run_expected_run_id=$3,re_run_trace_id=$4,
               re_run_outcome='success',re_run_at=now(),re_run_claimed_at=now()
           WHERE id=$1"#,
    )
    .bind(promotion_id)
    .bind(task_id)
    .bind(expected_run_id)
    .bind(other_trace_id)
    .execute(&pool)
    .await
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        token.parse().unwrap(),
    );
    let state = ConsoleState::new("/tmp/hsm-verify-exact-rerun".into(), Some(pool.clone()));
    let refusal = verify_trace_skill_promotion(
        State(state.clone()),
        Path((company_id, promotion_id)),
        headers.clone(),
        Json(VerifyTraceSkillPromotionBody {
            decision: "approve".into(),
            verifier: Some("owner".into()),
            notes: None,
            require_re_run_success: Some(true),
            regression_eval_run_id: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.0, StatusCode::CONFLICT);
    assert_eq!(refusal.1.0["code"], "trace_rerun_exact_binding_required");
    sqlx::query("UPDATE trace_skill_promotions SET re_run_expected_run_id=$2 WHERE id=$1")
        .bind(promotion_id)
        .bind(other_run_id)
        .execute(&pool)
        .await
        .unwrap();
    let next_gate = verify_trace_skill_promotion(
        State(state),
        Path((company_id, promotion_id)),
        headers,
        Json(VerifyTraceSkillPromotionBody {
            decision: "approve".into(),
            verifier: Some("owner".into()),
            notes: None,
            require_re_run_success: Some(true),
            regression_eval_run_id: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        next_gate.1.0["code"],
        "trace_skill_distinct_task_evidence_required"
    );
    let promoted_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_skills WHERE company_id=$1 AND source='trace2skill'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(promoted_count, 0);
}
