use super::*;

async fn seed_admission(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    name: &str,
) -> (
    HeaderMap,
    crate::company_os::http_api::VerifiedMutationAdmission,
) {
    let raw = seed_human(pool, company_id, name, "owner").await;
    let actor: String =
        sqlx::query_scalar("SELECT principal FROM company_principal_tokens WHERE token_hash=$1")
            .bind(crate::company_os::work_package_governance::hash_principal_token(&raw))
            .fetch_one(pool)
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
            actor,
            platform_authority: false,
        },
    )
}

async fn seed_human(pool: &sqlx::PgPool, company_id: Uuid, actor: &str, role: &str) -> String {
    let identity_id = Uuid::new_v4();
    let membership_id = Uuid::new_v4();
    let device_id = Uuid::new_v4();
    let authorization_id = Uuid::new_v4();
    let token_id = Uuid::new_v4();
    let token = format!("hsmp_test_human_{}", Uuid::new_v4().simple());
    let token_hash = crate::company_os::work_package_governance::hash_principal_token(&token);
    let thumbprint = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());

    sqlx::query("INSERT INTO human_identities(id,display_name) VALUES($1,$2)")
        .bind(identity_id)
        .bind(format!("Test {actor}"))
        .execute(pool)
        .await
        .expect("seed human identity");
    sqlx::query(
        "INSERT INTO company_human_memberships(id,company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,$3,$4,'company_agent',$5)",
    )
    .bind(membership_id)
    .bind(company_id)
    .bind(identity_id)
    .bind(role)
    .bind(Uuid::nil())
    .execute(pool)
    .await
    .expect("seed human membership");
    sqlx::query(
        "INSERT INTO human_devices(id,human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES($1,$2,'test device','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$3)",
    )
    .bind(device_id)
    .bind(identity_id)
    .bind(thumbprint)
    .execute(pool)
    .await
    .expect("seed human device");
    sqlx::query(
        "INSERT INTO company_device_authorizations(id,company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES($1,$2,$3,$4,'company_agent',$5,'owner_approval')",
    )
    .bind(authorization_id)
    .bind(company_id)
    .bind(membership_id)
    .bind(device_id)
    .bind(Uuid::nil())
    .execute(pool)
    .await
    .expect("seed device authorization");
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
             (id,company_id,principal,token_hash,created_by,principal_kind,principal_id,
              device_authorization_id,authorization_version,expires_at)
           VALUES($1,$2,$3,$4,'test','human_membership',$5,$6,1,clock_timestamp()+interval '1 hour')"#,
    )
    .bind(token_id)
    .bind(company_id)
    .bind(format!("human-membership:{membership_id}"))
    .bind(token_hash)
    .bind(membership_id)
    .bind(authorization_id)
    .execute(pool)
    .await
    .expect("seed human principal token");

    token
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn list_omits_proposal_after_source_trace_becomes_pending(pool: sqlx::PgPool) {
    let (company_id, trace_id, proposal_id) =
        seed_proposal(&pool, "context-map-list-pending").await;
    mark_trace_pending(&pool, trace_id).await;

    let body = list_context_map_proposals(State(state(pool)), Path(company_id))
        .await
        .unwrap()
        .0;
    let proposals = body["context_map_proposals"].as_array().unwrap();
    assert!(!proposals
        .iter()
        .any(|proposal| proposal["id"] == proposal_id.to_string()));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
            verifier: None,
            notes: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(error.0, StatusCode::CONFLICT);
    assert_eq!(
        error.1 .0["code"],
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reject_remains_allowed_for_pending_source(pool: sqlx::PgPool) {
    let (company_id, trace_id, proposal_id) =
        seed_proposal(&pool, "context-map-reject-pending").await;
    mark_trace_pending(&pool, trace_id).await;

    let (response_headers, response_admission) =
        seed_admission(&pool, company_id, "context-map-verifier").await;
    let expected_verifier = response_admission.actor.clone();
    let response = verify_context_map_proposal(
        State(state(pool.clone())),
        Path((company_id, proposal_id)),
        response_headers,
        Extension(response_admission),
        Json(VerifyContextMapProposalBody {
            decision: "reject".into(),
            verifier: None,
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
            Some(expected_verifier),
            Some("source result was withheld".into())
        )
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
            verifier: None,
            notes: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(error.0, StatusCode::CONFLICT);
    assert_eq!(
        error.1 .0["code"],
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
