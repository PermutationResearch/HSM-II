use super::tests::{bead_evidence_request, claim_request, selection_request};
use super::*;

async fn seed_selection_identity(
    pool: &PgPool,
    slug: &str,
    agent_name: &str,
    bead_id: &str,
) -> (Uuid, Uuid, Uuid, ConsoleState) {
    use crate::company_os::bead_correlation::link_bead_to_task;

    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed decision identity company");
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,100)",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("seed decision identity policy");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,$2,'active',10000) RETURNING id",
    )
    .bind(company_id)
    .bind(agent_name)
    .fetch_one(pool)
    .await
    .expect("seed decision identity agent");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Identity task','open',1,$2) RETURNING id",
    )
    .bind(company_id)
    .bind(agent_name)
    .fetch_one(pool)
    .await
    .expect("seed decision identity task");
    link_bead_to_task(pool, company_id, bead_id, task_id, "test", "owner")
        .await
        .expect("link decision identity bead");
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-decision-identity"),
        Some(pool.clone()),
    );
    let now = Utc::now();
    let (status, evidence) = bead_evidence_request(
        state.clone(),
        company_id,
        json!({
            "bead_id":bead_id,
            "task_id":task_id,
            "captured_at":now,
            "expires_at":now + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0},
            "capacity_summary":{"agents":1},
            "source_revision":format!("identity:{bead_id}"),
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{evidence}");
    (company_id, agent_id, task_id, state)
}

async fn seed_agent_token(
    pool: &PgPool,
    company_id: Uuid,
    agent_id: Uuid,
    name: &str,
    token: &str,
) {
    use crate::company_os::work_package_governance::hash_principal_token;

    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
    )
    .bind(company_id)
    .bind(name)
    .bind(hash_principal_token(token))
    .bind(agent_id)
    .execute(pool)
    .await
    .expect("seed decision identity token");
}

#[sqlx::test(migrations = "./migrations")]
async fn case_variant_selection_binds_canonical_company_agent_id(pool: PgPool) {
    let (company_id, agent_id, task_id, state) = seed_selection_identity(
        &pool,
        "decision-case-canonical",
        "worker",
        "hsm-decision-case-canonical",
    )
    .await;
    let token = "hsmp_decision_case_canonical";
    seed_agent_token(&pool, company_id, agent_id, "worker", token).await;

    let (selection_status, selection) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"WORKER",
            "idempotency_key":"decision-case-canonical",
        }),
    )
    .await;
    assert_eq!(selection_status, StatusCode::OK, "{selection}");
    let decision_id: Uuid = serde_json::from_value(selection["decision_id"].clone()).unwrap();
    let persisted: (Option<String>, Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT agent_ref,company_agent_id,requested_agent_ref FROM company_flywheel_selection_decisions WHERE id=$1",
    )
    .bind(decision_id)
    .fetch_one(&pool)
    .await
    .expect("load immutable decision principal");
    assert_eq!(
        persisted,
        (Some("worker".into()), Some(agent_id), Some("WORKER".into()))
    );

    sqlx::query(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'WORKER','active',10000)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed exact case-colliding agent after decision");
    let (collision_status, collision) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-case-canonical",
        }),
    )
    .await;
    assert_eq!(collision_status, StatusCode::CONFLICT, "{collision}");
    assert_eq!(
        collision["error"],
        "idempotency_key is bound to a different selection request"
    );

    let (claim_status, claim) = claim_request(
        state.clone(),
        company_id,
        decision_id,
        "decision-case-canonical-claim",
        Some(token),
    )
    .await;
    assert_eq!(claim_status, StatusCode::CREATED, "{claim}");

    sqlx::query("UPDATE company_agents SET name='retired-worker' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("rename selected agent after decision");
    let (replay_status, replay) = selection_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"WORKER",
            "idempotency_key":"decision-case-canonical",
        }),
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["decision_id"], json!(decision_id));
}

#[sqlx::test(migrations = "./migrations")]
async fn renamed_agent_decision_cannot_be_claimed_by_reused_display_name(pool: PgPool) {
    let (company_id, original_agent_id, task_id, state) = seed_selection_identity(
        &pool,
        "decision-name-reuse",
        "worker",
        "hsm-decision-name-reuse",
    )
    .await;
    let (selection_status, selection) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-name-reuse",
        }),
    )
    .await;
    assert_eq!(selection_status, StatusCode::OK, "{selection}");
    let decision_id: Uuid = serde_json::from_value(selection["decision_id"].clone()).unwrap();

    sqlx::query("UPDATE company_agents SET name='retired-worker' WHERE id=$1")
        .bind(original_agent_id)
        .execute(&pool)
        .await
        .expect("rename original decision principal");
    let replacement_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'worker','active',10000) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed replacement display name");
    let replacement_token = "hsmp_decision_name_replacement";
    seed_agent_token(
        &pool,
        company_id,
        replacement_id,
        "worker",
        replacement_token,
    )
    .await;

    let (claim_status, claim) = claim_request(
        state,
        company_id,
        decision_id,
        "decision-name-reuse-claim",
        Some(replacement_token),
    )
    .await;
    assert_eq!(claim_status, StatusCode::FORBIDDEN, "{claim}");
    assert_eq!(
        claim["error"],
        "selection decision belongs to another principal"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn ambiguous_case_folded_agent_reference_fails_closed(pool: PgPool) {
    let (company_id, _, task_id, state) = seed_selection_identity(
        &pool,
        "decision-case-ambiguous",
        "worker",
        "hsm-decision-case-ambiguous",
    )
    .await;
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'WORKER','active',10000)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed case-fold collision");

    let (status, body) = selection_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"WoRkEr",
            "idempotency_key":"decision-case-ambiguous",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "active agent not found or ambiguous");
}

#[sqlx::test(migrations = "./migrations")]
async fn exact_case_colliding_agents_cannot_share_selection_idempotency_key(pool: PgPool) {
    let (company_id, _, task_id, state) = seed_selection_identity(
        &pool,
        "decision-exact-case-idempotency",
        "worker",
        "hsm-decision-exact-case-idempotency",
    )
    .await;
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'WORKER','active',10000)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed exact case-colliding agent");

    let (first_status, first) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-exact-case-idempotency",
        }),
    )
    .await;
    assert_eq!(first_status, StatusCode::OK, "{first}");

    let (collision_status, collision) = selection_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"WORKER",
            "idempotency_key":"decision-exact-case-idempotency",
        }),
    )
    .await;
    assert_eq!(collision_status, StatusCode::CONFLICT, "{collision}");
    assert_eq!(
        collision["error"],
        "idempotency_key is bound to a different selection request"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn owner_identity_prefers_exact_case_and_excludes_ambiguous_fallback(pool: PgPool) {
    let (company_id, _, task_id, _) = seed_selection_identity(
        &pool,
        "decision-owner-case-resolution",
        "worker",
        "hsm-decision-owner-case-resolution",
    )
    .await;
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'WORKER','active',10000)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed case-colliding task owner");

    let exact_lower = rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank exact lower-case owner");
    assert_eq!(exact_lower.len(), 1);
    assert_eq!(exact_lower[0].agent_ref.as_deref(), Some("worker"));

    sqlx::query("UPDATE tasks SET owner_persona='WoRkEr' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("make owner reference case-fold ambiguous");
    assert!(rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank ambiguous owner")
        .is_empty());

    sqlx::query("UPDATE tasks SET owner_persona='WORKER' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("select exact upper-case owner");
    let exact_upper = rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank exact upper-case owner");
    assert_eq!(exact_upper.len(), 1);
    assert_eq!(exact_upper[0].agent_ref.as_deref(), Some("WORKER"));
}

#[sqlx::test(migrations = "./migrations")]
async fn owner_identity_ignores_expired_checkout_for_load_and_spend(pool: PgPool) {
    let (company_id, agent_id, task_id, _) = seed_selection_identity(
        &pool,
        "decision-owner-expired-checkout",
        "worker",
        "hsm-decision-owner-expired-checkout",
    )
    .await;
    let stale_agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'stale-worker','active',10000) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed expired checkout principal");
    sqlx::query(
        "UPDATE tasks SET checked_out_by='stale-worker',checked_out_until=now()-interval '1 minute' WHERE id=$1",
    )
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("seed expired checkout");
    sqlx::query(
        "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Active owner work','in_progress',2,'worker')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed active owner work");
    sqlx::query(
        "INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'worker','llm',0.50),($1,$3,'stale-worker','llm',0.25)",
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(stale_agent_id)
    .execute(&pool)
    .await
    .expect("seed owner and expired-checkout spend");

    let ranked = rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank task with expired checkout");
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].agent_ref.as_deref(), Some("worker"));
    let load = ranked[0]
        .score_components
        .iter()
        .find(|component| component.name == "agent_load")
        .expect("agent load component");
    assert_eq!(load.value, 1);
    let spend = ranked[0]
        .score_components
        .iter()
        .find(|component| component.name == "agent_monthly_budget_cents")
        .expect("agent monthly budget component");
    assert_eq!(spend.value, 50);
}

#[sqlx::test(migrations = "./migrations")]
async fn owner_load_resolves_unique_case_variants_for_owner_and_active_checkout(pool: PgPool) {
    let (company_id, _, _, _) = seed_selection_identity(
        &pool,
        "decision-owner-case-load",
        "worker",
        "hsm-decision-owner-case-load",
    )
    .await;
    sqlx::query(
        r#"INSERT INTO tasks(company_id,title,state,display_number,owner_persona)
           VALUES($1,'Case-varied owner work','in_progress',2,'WORKER')"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed uniquely case-varied active owner");
    sqlx::query(
        r#"INSERT INTO tasks(
               company_id,title,state,display_number,checked_out_by,checked_out_until
           ) VALUES(
               $1,'Case-varied checkout work','in_progress',3,'WORKER',
               now()+interval '10 minutes'
           )"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed uniquely case-varied active checkout");

    let ranked = rank_ready_tasks(&pool, company_id, None, 20)
        .await
        .expect("rank task against canonical owner identity");
    assert_eq!(ranked.len(), 1);
    let load = ranked[0]
        .score_components
        .iter()
        .find(|component| component.name == "agent_load")
        .expect("agent load component");
    assert_eq!(load.value, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn historical_selection_replay_preserves_exact_agent_request_semantics(pool: PgPool) {
    let (company_id, _, task_id, state) = seed_selection_identity(
        &pool,
        "decision-historical-replay",
        "worker",
        "hsm-decision-historical-replay",
    )
    .await;
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'operator','authored_flywheel_selection_recorded','task',$2,'{}','info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("seed historical selection receipt");
    let decision_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions(
               company_id,task_id,agent_ref,idempotency_key,selector_version,score,
               score_components,required_skills,matched_skills,capability_fit,
               recommendation,created_by,receipt_id
           ) VALUES(
               $1,$2,'worker','decision-historical-replay','test.selector',1,
               '[]','[]','[]','exact',
               jsonb_build_object('task_id',$2,'agent_ref','worker'),
               'operator',$3
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(receipt_id)
    .fetch_one(&pool)
    .await
    .expect("seed pre-migration selection decision");

    let (exact_status, exact) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-historical-replay",
        }),
    )
    .await;
    assert_eq!(exact_status, StatusCode::OK, "{exact}");
    assert_eq!(exact["replayed"], true);
    assert_eq!(exact["decision_id"], json!(decision_id));

    for agent_ref in [None, Some("WORKER")] {
        let mut request = json!({
            "task_id":task_id,
            "idempotency_key":"decision-historical-replay",
        });
        if let Some(agent_ref) = agent_ref {
            request["agent_ref"] = json!(agent_ref);
        }
        let (status, body) = selection_request(state.clone(), company_id, request).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(
            body["error"],
            "idempotency_key is bound to a different selection request"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn omitted_agent_selection_replays_without_becoming_an_explicit_owner_request(pool: PgPool) {
    let (company_id, agent_id, task_id, state) = seed_selection_identity(
        &pool,
        "decision-omitted-agent-replay",
        "worker",
        "hsm-decision-omitted-agent-replay",
    )
    .await;

    let (first_status, first) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "idempotency_key":"decision-omitted-agent-replay",
        }),
    )
    .await;
    assert_eq!(first_status, StatusCode::OK, "{first}");
    let decision_id: Uuid = serde_json::from_value(first["decision_id"].clone()).unwrap();
    assert_eq!(first["recommendation"]["agent_ref"], "worker");

    let (initial_replay_status, initial_replay) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "idempotency_key":"decision-omitted-agent-replay",
        }),
    )
    .await;
    assert_eq!(initial_replay_status, StatusCode::OK, "{initial_replay}");
    assert_eq!(initial_replay["replayed"], true);
    assert_eq!(initial_replay["decision_id"], json!(decision_id));

    let (explicit_status, explicit) = selection_request(
        state.clone(),
        company_id,
        json!({
            "task_id":task_id,
            "agent_ref":"worker",
            "idempotency_key":"decision-omitted-agent-replay",
        }),
    )
    .await;
    assert_eq!(explicit_status, StatusCode::CONFLICT, "{explicit}");
    assert_eq!(
        explicit["error"],
        "idempotency_key is bound to a different selection request"
    );

    sqlx::query("UPDATE company_agents SET name='retired-worker',status='inactive' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("retire owner after its advisory decision");
    let (replay_status, replay) = selection_request(
        state,
        company_id,
        json!({
            "task_id":task_id,
            "idempotency_key":"decision-omitted-agent-replay",
        }),
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["decision_id"], json!(decision_id));
}
