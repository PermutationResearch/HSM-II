use super::*;
use crate::company_os::{execution_log, memory_arbitrator};
use hsm_api_contract::{
    PlanEvidenceArtifactKind, PlanEvidenceArtifactRef, PlanStepEffectRef, PlanStepEvidenceV1,
    ReplayPredicate,
};

async fn company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn proof(pool: &PgPool, company_id: Uuid) -> ReplayVerificationV1 {
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Evidence',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let evidence_id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    let digest = canonical_input_digest(&json!({"plan":"frozen"}));
    let artifact = json!({"schema":"hsm.company_os.plan_step_result.v1","evidenceId":evidence_id,
        "runId":run_id,"planDigest":digest,"inputDigest":digest,"nodeId":"check","invocationKey":"check",
        "effect":{"kind":"control"},"output":{"passed":true}});
    let mut tx = pool.begin().await.unwrap();
    let result = execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        "executable_plan_step_result",
        "runner",
        artifact.clone(),
    )
    .await
    .unwrap();
    let evidence = PlanStepEvidenceV1 {
        schema: hsm_api_contract::PLAN_STEP_EVIDENCE_SCHEMA_V1.into(),
        evidence_id,
        company_id,
        task_id: Some(task_id),
        run_id,
        plan_digest: digest.clone(),
        input_digest: digest,
        node_id: "check".into(),
        invocation_key: "check".into(),
        sequence: result.seq as u64,
        effect: PlanStepEffectRef::Control,
        artifact: PlanEvidenceArtifactRef {
            kind: PlanEvidenceArtifactKind::VerificationReport,
            artifact_id: format!("task_event:{}", result.id),
            content_digest: canonical_input_digest(&artifact),
            media_type: Some("application/json".into()),
        },
        settled_receipt_digest: None,
        evidence_digest: String::new(),
    }
    .seal()
    .unwrap();
    execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        "executable_plan_step_evidence",
        "runner",
        json!(evidence),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    ReplayVerificationV1 {
        schema: hsm_api_contract::REPLAY_VERIFICATION_SCHEMA_V1.into(),
        evidence_ids: vec![evidence_id],
        predicate: ReplayPredicate::JsonPointerEquals {
            evidence_id,
            pointer: "/output/passed".into(),
            expected: json!(true),
        },
        verification_digest: String::new(),
    }
    .seal()
    .unwrap()
}

async fn candidate(pool: &PgPool, company_id: Uuid, task: Uuid, author: &str) -> Uuid {
    let req = MemoryWriteRequest::shared_task_completion(
        company_id,
        task,
        "Completion",
        "The check passed",
        author,
    );
    let denied = memory_arbitrator::write_memory(pool, req)
        .await
        .expect_err("model prose must be held");
    assert!(denied.to_string().contains("evidence_review_required"));
    sqlx::query_scalar("SELECT candidate_id FROM company_memory_quarantine WHERE company_id=$1 ORDER BY created_at DESC LIMIT 1")
        .bind(company_id).fetch_one(pool).await.unwrap()
}

fn approve(verification: ReplayVerificationV1, parent: String) -> ReviewBody {
    ReviewBody {
        decision: "approve".into(),
        expected_parent_digest: Some(parent),
        verification: Some(verification),
        note: None,
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn memory_review_replays_evidence_and_rejects_missing_foreign_or_false_proofs(pool: PgPool) {
    let company_id = company(&pool, "memory-review-proof").await;
    let foreign = company(&pool, "memory-review-foreign").await;
    let valid = proof(&pool, company_id).await;
    let mut tx = pool.begin().await.unwrap();
    verify_replay_tx(&mut tx, company_id, &valid)
        .await
        .expect("frozen artifact passes without a model");
    assert!(
        verify_replay_tx(&mut tx, foreign, &valid).await.is_err(),
        "cross-company evidence must fail"
    );
    let mut failing = valid.clone();
    if let ReplayPredicate::JsonPointerEquals { expected, .. } = &mut failing.predicate {
        *expected = json!(false);
    }
    failing = failing.seal().unwrap();
    assert!(
        verify_replay_tx(&mut tx, company_id, &failing)
            .await
            .is_err(),
        "a well-shaped false predicate must fail"
    );
    let unknown = Uuid::new_v4();
    let missing = ReplayVerificationV1 {
        schema: valid.schema,
        evidence_ids: vec![unknown],
        predicate: ReplayPredicate::JsonPointerEquals {
            evidence_id: unknown,
            pointer: "/output/passed".into(),
            expected: json!(true),
        },
        verification_digest: String::new(),
    }
    .seal()
    .unwrap();
    assert!(
        verify_replay_tx(&mut tx, company_id, &missing)
            .await
            .is_err(),
        "invented evidence IDs must fail"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn candidate_commit_is_authenticated_parent_bound_immutable_and_archived(pool: PgPool) {
    let company_id = company(&pool, "memory-review-lifecycle").await;
    let headers = super::super::delegation_posture_tests::delegated_headers(
        &pool,
        company_id,
        "memory-review-lifecycle",
    )
    .await;
    attest_human(&pool, company_id).await;
    let task = Uuid::new_v4();
    let held = candidate(&pool, company_id, task, "original-writer").await;
    let valid = proof(&pool, company_id).await;
    let genesis = canonical_input_digest(&Value::Null);
    let anonymous = review_candidate(
        &pool,
        company_id,
        held,
        &HeaderMap::new(),
        approve(valid.clone(), genesis.clone()),
    )
    .await;
    assert!(
        anonymous.is_err(),
        "review requires authenticated delegation"
    );
    let Json(committed) = review_candidate(
        &pool,
        company_id,
        held,
        &headers,
        approve(valid.clone(), genesis.clone()),
    )
    .await
    .unwrap();
    let memory_id = Uuid::parse_str(committed["memory_id"].as_str().unwrap()).unwrap();
    assert_eq!(committed["evidence_state"], "verified");
    let phases:Vec<String>=sqlx::query_scalar("SELECT payload->>'phase' FROM governance_events_stored WHERE company_id=$1 AND subject_id=$2 AND action LIKE 'governance_revision_%'")
        .bind(company_id).bind(held.to_string()).fetch_all(&pool).await.unwrap();
    for phase in ["candidate", "reviewed", "committed"] {
        assert!(phases.iter().any(|actual| actual == phase));
    }
    let held2 = candidate(&pool, company_id, task, "original-writer").await;
    assert!(
        review_candidate(
            &pool,
            company_id,
            held2,
            &headers,
            approve(valid.clone(), genesis)
        )
        .await
        .is_err(),
        "stale parent must fail"
    );
    for mutation in [
        "body='tampered'",
        "kind='broadcast'",
        "context_key='invented-context'",
        "written_by='invented-author'",
        "writer_model='invented-model'",
        "policy_version='invented-policy'",
        "run_id='00000000-0000-0000-0000-000000000001'::uuid",
    ] {
        let statement =
            format!("UPDATE company_memory_entries SET {mutation} WHERE company_id=$1 AND id=$2");
        let error = sqlx::query(&statement)
            .bind(company_id)
            .bind(memory_id)
            .execute(&pool)
            .await
            .expect_err("verified content and author provenance must be immutable");
        assert!(
            error
                .to_string()
                .contains("verified memory content is immutable"),
            "{mutation} must fail at the provenance guard, not an unrelated constraint: {error}"
        );
    }
    sqlx::query("UPDATE company_memory_entries SET embedding_json=NULL,embedding_vec=NULL WHERE company_id=$1 AND id=$2")
        .bind(company_id).bind(memory_id).execute(&pool).await.expect("embeddings are disposable");
    let patch = patch_memory(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-memory-review-patch"),
            Some(pool.clone()),
        )),
        Path((company_id, memory_id)),
        headers.clone(),
        Json(PatchMemoryBody {
            body: Some("tampered through HTTP".into()),
            title: None,
            tags: None,
            summary_l0: None,
            summary_l1: None,
            kind: None,
            actor: None,
        }),
    )
    .await;
    assert_eq!(
        patch.expect_err("verified HTTP patch must fail").0,
        StatusCode::CONFLICT
    );
    let patch_receipts:i64=sqlx::query_scalar("SELECT count(*) FROM governance_events_stored WHERE company_id=$1 AND action='memory_committed_patch_refused' AND subject_id=$2")
        .bind(company_id).bind(memory_id.to_string()).fetch_one(&pool).await.unwrap();
    assert_eq!(
        patch_receipts, 1,
        "HTTP refusal must retain its reason-coded receipt"
    );
    let mut tx = pool.begin().await.unwrap();
    archive_committed(&mut tx, company_id, memory_id, "authenticated-reviewer")
        .await
        .unwrap();
    sqlx::query("DELETE FROM company_memory_entries WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(memory_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let retained: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM memory_revs WHERE company_id=$1 AND memory_id=$2)",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        retained,
        "archive retains the content revision and evidence"
    );
    let parent_digest = committed["revision"]["contentDigest"]
        .as_str()
        .unwrap()
        .to_string();
    let Json(successor) = review_candidate(
        &pool,
        company_id,
        held2,
        &headers,
        approve(valid, parent_digest.clone()),
    )
    .await
    .expect("successor review survives predecessor projection deletion");
    assert_eq!(successor["revision"]["parentRevisionDigest"], parent_digest);
    let refusal_count:i64=sqlx::query_scalar("SELECT count(*) FROM governance_events_stored WHERE company_id=$1 AND action='memory_review_refused'")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    assert_eq!(
        refusal_count, 2,
        "anonymous and stale-parent refusals must both be ledgered"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn forged_human_source_and_agent_patch_remain_candidates(pool: PgPool) {
    let company_id = company(&pool, "memory-forged-human-source").await;
    let headers = super::super::delegation_posture_tests::delegated_headers(
        &pool,
        company_id,
        "memory-forged-human-source",
    )
    .await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-forged-human-source"),
        Some(pool.clone()),
    );
    let (status, Json(response)) = create_memory(
        State(state.clone()),
        Path(company_id),
        headers.clone(),
        Json(CreateMemoryBody {
            title: "Unproven claim".into(),
            body: "The model says this is verified".into(),
            scope: "shared".into(),
            source: Some("human".into()),
            actor: Some("memory-worker".into()),
            company_agent_id: None,
            project_id: None,
            tags: vec![],
            summary_l0: None,
            summary_l1: None,
            kind: None,
            context_key: None,
            artifact_type: None,
            entity_type: None,
            entity_id: None,
            supersession: None,
        }),
    )
    .await
    .expect("agent-authored notes are retained for review");
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(response["evidence_state"], "candidate");
    let original:Uuid=sqlx::query_scalar("INSERT INTO company_memory_entries(company_id,scope,title,body,source) VALUES($1,'shared','Prior note','Original claim','human') RETURNING id")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let Json(patched) = patch_memory(
        State(state),
        Path((company_id, original)),
        headers,
        Json(PatchMemoryBody {
            body: Some("Agent replacement".into()),
            ..Default::default()
        }),
    )
    .await
    .expect("agent patch retained as candidate");
    assert_eq!(patched["evidence_state"], "candidate");
    let actual: String = sqlx::query_scalar("SELECT body FROM company_memory_entries WHERE id=$1")
        .bind(original)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        actual, "Original claim",
        "agent patches cannot rewrite asserted human notes"
    );
    let claims:Vec<(String,String,Option<String>)>=sqlx::query_as("SELECT body,source,written_by FROM company_memory_quarantine WHERE company_id=$1 ORDER BY created_at,candidate_id")
        .bind(company_id).fetch_all(&pool).await.unwrap();
    assert_eq!(claims.len(), 2);
    assert!(
        claims
            .iter()
            .all(|(_, source, author)| source == "human"
                && author.as_deref() == Some("memory-worker")),
        "source text is metadata; the authenticated agent remains the writer"
    );
    let published: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        published, 1,
        "only the preexisting asserted note is published"
    );
    let receipts:i64=sqlx::query_scalar("SELECT count(*) FROM company_memory_admission_receipts WHERE company_id=$1 AND decision='quarantine'")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    assert_eq!(receipts, 2);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn agent_owner_without_human_attestation_cannot_commit_memory(pool: PgPool) {
    let company_id = company(&pool, "memory-review-model-owner").await;
    let headers = super::super::delegation_posture_tests::delegated_headers(
        &pool,
        company_id,
        "memory-review-model-owner",
    )
    .await;
    sqlx::query(
        "UPDATE company_agents SET role='owner' WHERE company_id=$1 AND name='memory-worker'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let held = candidate(&pool, company_id, Uuid::new_v4(), "different-writer").await;
    let valid = proof(&pool, company_id).await;
    let (_, Json(error)) = review_candidate(
        &pool,
        company_id,
        held,
        &headers,
        approve(valid, canonical_input_digest(&Value::Null)),
    )
    .await
    .expect_err("an agent's owner role must not substitute for a human reviewer");
    assert!(error["error"]
        .as_str()
        .unwrap()
        .contains("authenticated human owner/admin"));
    let receipts:i64=sqlx::query_scalar("SELECT count(*) FROM governance_events_stored WHERE company_id=$1 AND action='memory_review_refused' AND subject_id=$2")
        .bind(company_id).bind(held.to_string()).fetch_one(&pool).await.unwrap();
    assert_eq!(receipts, 1, "nonhuman review refusal must be ledgered");
    let published: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(published, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn candidate_author_cannot_review_their_own_memory(pool: PgPool) {
    let company_id = company(&pool, "memory-review-self").await;
    let headers = super::super::delegation_posture_tests::delegated_headers(
        &pool,
        company_id,
        "memory-review-self",
    )
    .await;
    attest_human(&pool, company_id).await;
    let held = candidate(&pool, company_id, Uuid::new_v4(), "memory-worker").await;
    let rejected = review_candidate(
        &pool,
        company_id,
        held,
        &headers,
        ReviewBody {
            decision: "reject".into(),
            expected_parent_digest: None,
            verification: None,
            note: None,
        },
    )
    .await;
    assert!(
        rejected.is_err(),
        "even a delegated author cannot review their own candidate"
    );
    let refusal_count:i64=sqlx::query_scalar("SELECT count(*) FROM governance_events_stored WHERE company_id=$1 AND action='memory_review_refused' AND subject_id=$2")
        .bind(company_id).bind(held.to_string()).fetch_one(&pool).await.unwrap();
    assert_eq!(
        refusal_count, 1,
        "self-review refusal retains its reason-coded receipt"
    );
}

pub(crate) async fn attest_human_actor(pool: &PgPool, company_id: Uuid, actor: &str) -> Uuid {
    sqlx::query("UPDATE company_agents SET role='owner' WHERE company_id=$1 AND name=$2")
        .bind(company_id)
        .bind(actor)
        .execute(pool)
        .await
        .unwrap();
    let (token_id, agent_id): (Uuid, Uuid) = sqlx::query_as(
        "SELECT id,principal_id FROM company_principal_tokens WHERE company_id=$1 AND principal=$2",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_one(pool)
    .await
    .unwrap();
    let (user_id, internal_user_id): (Uuid, Uuid) = sqlx::query_as(
        "INSERT INTO user_identities(company_id,provider,provider_user_id) VALUES($1,'test-human',$2) RETURNING id,internal_user_id",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_one(pool)
    .await
    .unwrap();
    let role_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_roles(company_id,role_key,display_name) VALUES($1,'owner','Owner') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let binding_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_role_bindings(company_id,role_id,principal_type,principal_ref) VALUES($1,$2,'user',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(role_id)
    .bind(internal_user_id.to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    // The insert guard is SECURITY DEFINER as hsm_review_ledger_owner, which
    // is subject to the company_isolation RLS policy on
    // company_principal_tokens (20260810177000). The signed tenant context is
    // bound to the current transaction id, so it must be set in the same
    // transaction as the attestation insert.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO company_review_human_authorities
           (company_id,principal_token_id,company_agent_id,principal_name,principal_role,
            token_hash,token_expires_at,user_identity_id,role_binding_id,user_role_key,attested_by)
           SELECT token.company_id,token.id,agent.id,token.principal,lower(agent.role),
                  token.token_hash,token.expires_at,$4,$5,lower(role.role_key),'test-fixture'
             FROM company_principal_tokens token
             JOIN company_agents agent ON agent.company_id=token.company_id AND agent.id=token.principal_id
             JOIN company_roles role ON role.company_id=token.company_id AND role.id=$6
            WHERE token.company_id=$1 AND token.id=$2 AND agent.id=$3"#,
    )
    .bind(company_id)
    .bind(token_id)
    .bind(agent_id)
    .bind(user_id)
    .bind(binding_id)
    .bind(role_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    token_id
}

pub(crate) async fn attest_human(pool: &PgPool, company_id: Uuid) -> Uuid {
    attest_human_actor(pool, company_id, "memory-worker").await
}
