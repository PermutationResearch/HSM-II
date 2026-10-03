use super::*;

async fn seed_admission(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    name: &str,
) -> (
    HeaderMap,
    crate::company_os::http_api::VerifiedMutationAdmission,
) {
    let principal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap();
    let raw = format!("hsmp_admission_{name}_{company_id}");
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4) ON CONFLICT (token_hash) DO NOTHING",
    )
    .bind(company_id)
    .bind(name)
    .bind(crate::company_os::work_package_governance::hash_principal_token(&raw))
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    // tbh.1 fail-closed default: grant the context-canvas scope.
    let grantor_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                   'company_agent',$4,'company_agent',$5)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(crate::company_os::work_package_governance::SCOPE_CONTEXT)
    .bind(grantor_id)
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        raw.parse().unwrap(),
    );
    (
        headers,
        crate::company_os::http_api::VerifiedMutationAdmission {
            company_id,
            actor: name.to_string(),
            platform_authority: false,
        },
    )
}

async fn seed_proposal(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let trace_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome)
           VALUES($1,'worker',$2,'success') RETURNING id"#,
    )
    .bind(company_id)
    .bind(format!("{slug}-trace"))
    .fetch_one(pool)
    .await
    .unwrap();
    let proposal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO context_map_proposals
           (company_id,trace_id,source_outcome,distill_summary,proposed_body)
           VALUES($1,$2,'success','pending fence test','## proposed map')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, trace_id, proposal_id)
}

async fn mark_trace_pending(pool: &sqlx::PgPool, trace_id: Uuid) {
    sqlx::query("UPDATE agent_run_traces SET outcome='settlement_pending' WHERE id=$1")
        .bind(trace_id)
        .execute(pool)
        .await
        .unwrap();
}

fn state(pool: sqlx::PgPool) -> ConsoleState {
    ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-context-map-pending-source"),
        Some(pool),
    )
}

#[sqlx::test(migrations = "./migrations")]
async fn list_omits_proposal_after_source_trace_becomes_pending(pool: sqlx::PgPool) {
    let (company_id, trace_id, proposal_id) =
        seed_proposal(&pool, "context-map-list-pending").await;
    mark_trace_pending(&pool, trace_id).await;

    let body = list_context_map_proposals(State(state(pool)), Path(company_id))
        .await
        .unwrap()
        .0;
    let proposals = body["context_map_proposals"].as_array().unwrap();
    assert!(
        !proposals
            .iter()
            .any(|proposal| proposal["id"] == proposal_id.to_string())
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn approve_rejects_pending_source_without_promotion_mutation(pool: sqlx::PgPool) {
    let (company_id, trace_id, proposal_id) =
        seed_proposal(&pool, "context-map-approve-pending").await;
    mark_trace_pending(&pool, trace_id).await;

    let (error_headers, error_admission) =
        seed_admission(&pool, company_id, "context-map-verifier").await;
    let error = verify_context_map_proposal(
        State(state(pool.clone())),
        Path((company_id, proposal_id)),
        error_headers,
        Extension(error_admission),
        Json(VerifyContextMapProposalBody {
            decision: "approve".into(),
            verifier: Some("pending-fence-test".into()),
            notes: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(error.0, StatusCode::CONFLICT);
    assert_eq!(
        error.1.0["code"],
        "context_map_source_trace_settlement_pending"
    );

    let stored: (String, Option<Uuid>) =
        sqlx::query_as("SELECT status,promoted_memory_id FROM context_map_proposals WHERE id=$1")
            .bind(proposal_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored, ("proposed".into(), None));

    let promoted_memory_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_memory_entries WHERE company_id=$1 AND source='peek_trace'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(promoted_memory_count, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn reject_remains_allowed_for_pending_source(pool: sqlx::PgPool) {
    let (company_id, trace_id, proposal_id) =
        seed_proposal(&pool, "context-map-reject-pending").await;
    mark_trace_pending(&pool, trace_id).await;

    let (response_headers, response_admission) =
        seed_admission(&pool, company_id, "context-map-verifier").await;
    let response = verify_context_map_proposal(
        State(state(pool.clone())),
        Path((company_id, proposal_id)),
        response_headers,
        Extension(response_admission),
        Json(VerifyContextMapProposalBody {
            decision: "reject".into(),
            verifier: Some("pending-fence-test".into()),
            notes: Some("source result was withheld".into()),
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(response["status"], "rejected");

    let stored: (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT status,verifier,verifier_notes FROM context_map_proposals WHERE id=$1",
    )
    .bind(proposal_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        stored,
        (
            "rejected".into(),
            Some("pending-fence-test".into()),
            Some("source result was withheld".into())
        )
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn approve_rejects_foreign_superseded_memory_without_read_or_mutation(pool: sqlx::PgPool) {
    let (company_id, _trace_id, proposal_id) =
        seed_proposal(&pool, "context-map-foreign-memory-owner").await;
    let foreign_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('context-map-foreign-memory-source','foreign source') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let foreign_memory_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_memory_entries(
               company_id,scope,title,body,tags,source,is_latest,artifact_type
           ) VALUES($1,'shared','foreign context map','FOREIGN_MEMORY_SECRET',
                    ARRAY['artifact:context_map'],'peek_trace',true,'context_map')
           RETURNING id"#,
    )
    .bind(foreign_company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Model a historical corrupt row created before the composite tenant FK.
    // The application fence must still reject it instead of relying solely on
    // migration-time validation.
    sqlx::query(
        r#"ALTER TABLE context_map_proposals
           DROP CONSTRAINT context_map_proposals_superseded_memory_company_fk"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE context_map_proposals SET superseded_memory_id=$2 WHERE id=$1")
        .bind(proposal_id)
        .bind(foreign_memory_id)
        .execute(&pool)
        .await
        .unwrap();

    let (error_headers, error_admission) =
        seed_admission(&pool, company_id, "context-map-verifier").await;
    let error = verify_context_map_proposal(
        State(state(pool.clone())),
        Path((company_id, proposal_id)),
        error_headers,
        Extension(error_admission),
        Json(VerifyContextMapProposalBody {
            decision: "approve".into(),
            verifier: Some("tenant-fence-test".into()),
            notes: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(error.0, StatusCode::CONFLICT);
    assert_eq!(
        error.1.0["code"],
        "context_map_superseded_memory_unavailable"
    );

    let foreign_memory: (String, bool) =
        sqlx::query_as("SELECT body,is_latest FROM company_memory_entries WHERE id=$1")
            .bind(foreign_memory_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(foreign_memory, ("FOREIGN_MEMORY_SECRET".into(), true));
    let proposal: (String, Option<Uuid>) =
        sqlx::query_as("SELECT status,promoted_memory_id FROM context_map_proposals WHERE id=$1")
            .bind(proposal_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(proposal, ("proposed".into(), None));
    let leaked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_memory_entries WHERE company_id=$1 AND body LIKE '%FOREIGN_MEMORY_SECRET%')",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!leaked);
}
