use super::*;
use crate::company_os::{
    review_calibration::{FindingOutcomeKind, ReviewPolicyAction},
    review_intelligence::tests::{seed_artifact, seed_owner},
};

#[test]
fn handbook_search_query_is_bounded_before_external_embedding() {
    assert!(validate_handbook_search_query("recipient").is_ok());
    for invalid in [String::new(), " \n\t".to_string(), "é".repeat(2049)] {
        let (status, _) = validate_handbook_search_query(&invalid).unwrap_err();
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

async fn attest_human(pool: &PgPool, company_id: Uuid, actor: &str) -> Uuid {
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

async fn annotation(pool: &PgPool, artifact: &ReviewArtifact, index: i32) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_os_review_annotations
           (company_id,task_id,run_id,agent_id,workspace_generation,backend,vcs_commit_id,
            path,file_digest,start_line,start_anchor,end_line,end_anchor,body,idempotency_key,
            principal,file_lease_generation,file_lease_fence_digest,review_artifact_id)
           VALUES($1,$2,$3,'reviewer',$4,$5,$6,$7,$8,$9,$10,$9,$10,$11,$12,
                  'reviewer',$13,$14,$15) RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.workspace_generation as i64)
    .bind(&artifact.backend)
    .bind(&artifact.vcs_commit_id)
    .bind(&artifact.files[0].path)
    .bind(&artifact.files[0].file_digest)
    .bind(index)
    .bind(format!("anchor-{index}"))
    .bind(format!("Finding {index}"))
    .bind(format!("calibration-annotation-{index}"))
    .bind(artifact.files[0].file_lease_generation as i64)
    .bind(&artifact.files[0].file_lease_fence_digest)
    .bind(artifact.id)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn request(pattern: &str, outcome: FindingOutcomeKind) -> RecordFindingOutcome {
    RecordFindingOutcome {
        submission_key: Uuid::new_v4(),
        pattern_fingerprint: pattern.into(),
        outcome,
        reason: "Explicit outcome supported by reviewer evidence".into(),
        evidence_refs: vec!["review://evidence/exact".into()],
    }
}

fn held_out() -> HeldOutReviewEval {
    HeldOutReviewEval {
        pack_digest: "e".repeat(64),
        artifact_count: 8,
        semantic_anchors: 50,
        retained_semantic_anchors: 50,
        forbidden_omissions: 0,
        baseline_false_positives: 7,
        candidate_false_positives: 3,
        baseline_accepted_yield: 12,
        candidate_accepted_yield: 12,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn runtime_cannot_rewrite_review_authority_or_forge_policy_candidates(pool: PgPool) {
    let artifact = seed_artifact(&pool).await;
    let owner_token = seed_owner(&pool, artifact.company_id).await;
    let owner_token_id = attest_human(&pool, artifact.company_id, "review-owner").await;
    // This test owns exactly one privilege claim: the runtime may not forge
    // review-policy candidates. It used to also assert that the runtime RETAINS
    // UPDATE on company_principal_tokens and company_agents, as a contrast case
    // — but those grants belong to hsm-7pr8, which is narrowing them table by
    // table (slices 1 and 2 already revoked the token grant). Asserting another
    // bead's in-flight posture here made this test fail for a change it does not
    // describe, so the contrast is gone and only the claim remains.
    let runtime_candidate_insert: bool = sqlx::query_scalar(
        "SELECT has_table_privilege('hsm_company_runtime','company_review_policy_candidates','INSERT')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        !runtime_candidate_insert,
        "candidate eligibility must not be runtime-writable"
    );
    let runtime_outcome_insert: bool = sqlx::query_scalar(
        "SELECT has_table_privilege('hsm_company_runtime','company_review_finding_outcomes','INSERT')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        !runtime_outcome_insert,
        "explicit outcomes must use the exact broker-owned routine"
    );

    let mut candidate_tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *candidate_tx)
        .await
        .unwrap();
    assert!(
        sqlx::query(
            r#"INSERT INTO company_review_policy_candidates
               (company_id,candidate_digest,pattern_fingerprint,delta,support_outcome_ids,
                counterexample_outcome_ids,held_out_eval,eval_pack_digest,eligible,
                refusal_reasons,created_by)
               VALUES($1,$2,$3,$4,'{}','{}',$5,$6,true,'{}','runtime-forgery')"#,
        )
        .bind(artifact.company_id)
        .bind("d".repeat(64))
        .bind("b".repeat(64))
        .bind(SqlxJson(json!({
            "pattern_fingerprint": "b".repeat(64),
            "action": "suppress_exact_pattern",
            "rationale": "forged"
        })))
        .bind(SqlxJson(json!({
            "pack_digest": "e".repeat(64),
            "artifact_count": 8,
            "semantic_anchors": 50,
            "retained_semantic_anchors": 50,
            "forbidden_omissions": 0,
            "baseline_false_positives": 7,
            "candidate_false_positives": 3,
            "baseline_accepted_yield": 12,
            "candidate_accepted_yield": 12
        })))
        .bind("e".repeat(64))
        .execute(&mut *candidate_tx)
        .await
        .is_err()
    );
    drop(candidate_tx);

    let attacker_bearer = "attacker-controlled-review-bearer";
    const REWRITE_TOKEN: &str =
        "UPDATE company_principal_tokens SET principal='attacker' WHERE company_id=$1 AND id=$2";
    const REWRITE_AGENT: &str = "UPDATE company_agents SET name='attacker',role='owner' WHERE company_id=$1 AND id=(SELECT company_agent_id FROM company_review_human_authorities WHERE company_id=$1 AND principal_token_id=$2)";

    // hsm-7pr8 slice 2 revoked the runtime's DML on company_principal_tokens,
    // so the identity rewrite this test simulates is now refused a layer
    // earlier — at the grant, before any trigger runs. Assert that first,
    // because it is the stronger property and it did not exist before.
    let mut denied_tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *denied_tx)
        .await
        .unwrap();
    let refused = sqlx::query(REWRITE_TOKEN)
        .bind(artifact.company_id)
        .bind(owner_token_id)
        .execute(&mut *denied_tx)
        .await
        .expect_err("the runtime role must not be able to rewrite a principal token");
    assert_eq!(
        refused
            .as_database_error()
            .and_then(|e| e.code())
            .as_deref(),
        Some("42501"),
        "expected insufficient_privilege, got {refused}"
    );
    drop(denied_tx);

    // The credential escrow itself is now frozen for everyone:
    // company_principal_token_before_update (authority lifecycle hardening)
    // refuses a token_hash rewrite even from the migration superuser. Assert
    // that tightened posture before exercising the rewrite that remains
    // possible.
    let mut escrow_tx = pool.begin().await.unwrap();
    let escrow_refused = sqlx::query(
        "UPDATE company_principal_tokens SET token_hash=encode(sha256(convert_to($2,'UTF8')),'hex') WHERE company_id=$1 AND id=$3",
    )
    .bind(artifact.company_id)
    .bind(attacker_bearer)
    .bind(owner_token_id)
    .execute(&mut *escrow_tx)
    .await
    .expect_err("no role may rewrite the stored credential escrow");
    assert!(
        escrow_refused
            .to_string()
            .contains("credential escrow are immutable"),
        "expected escrow immutability, got {escrow_refused}"
    );
    drop(escrow_tx);

    // The revocation evidence remains the defense against anyone who CAN write
    // the identity tables — the migration owner, or the runtime again if a
    // future grant change re-opens it — so keep exercising it from a role that
    // still has the privilege. The live checks below run as the ledger owner,
    // whose definer functions read RLS-guarded principal tokens, so bind the
    // signed tenant context to this transaction first (while still superuser).
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(artifact.company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(REWRITE_TOKEN)
        .bind(artifact.company_id)
        .bind(owner_token_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(REWRITE_AGENT)
        .bind(artifact.company_id)
        .bind(owner_token_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE hsm_review_ledger_owner")
        .execute(&mut *tx)
        .await
        .unwrap();
    let owner_live: bool =
        sqlx::query_scalar("SELECT company_review_live_human_owner_admin($1,$2,'review-owner')")
            .bind(artifact.company_id)
            .bind(owner_token_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    let attacker_live: bool =
        sqlx::query_scalar("SELECT company_review_live_human_owner_admin($1,$2,'attacker')")
            .bind(artifact.company_id)
            .bind(owner_token_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(!owner_live && !attacker_live);
    let revocations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_review_human_authority_revocations WHERE company_id=$1 AND principal_token_id=$2",
    )
    .bind(artifact.company_id)
    .bind(owner_token_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(
        revocations, 1,
        "identity rewrites must leave irreversible revocation evidence"
    );
    let revoked_owner =
        sqlx::query("SELECT company_review_assert_human_bearer($1,$2,$3,'review-owner')")
            .bind(artifact.company_id)
            .bind(owner_token_id)
            .bind(owner_token)
            .execute(&mut *tx)
            .await
            .unwrap_err();
    assert!(
        revoked_owner
            .to_string()
            .contains("live human owner/admin bearer"),
        "rewritten live identity rows must revoke the sealed review bearer"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn candidate_input_domains_and_derived_class_bounds_fail_deliberately(pool: PgPool) {
    let artifact = seed_artifact(&pool).await;
    let owner_token = seed_owner(&pool, artifact.company_id).await;
    let owner_token_id = attest_human(&pool, artifact.company_id, "review-owner").await;
    let pattern = "9".repeat(64);
    let annotation_id = annotation(&pool, &artifact, 1).await;
    // Direct outcome DML is reserved for hsm_review_ledger_owner
    // (trg_review_00_finding_outcome_direct_dml), so seed the bulk fixture
    // rows as that role rather than through 102 broker-routine round trips.
    let mut seed_tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_review_ledger_owner")
        .execute(&mut *seed_tx)
        .await
        .unwrap();
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        r#"INSERT INTO company_review_finding_outcomes
           (company_id,task_id,run_id,review_artifact_id,annotation_id,submission_key,
            patch_digest,pattern_fingerprint,outcome,reason,evidence_refs,recorded_by)
           SELECT $1,$2,$3,$4,$5,gen_random_uuid(),$6,$7,
                  CASE WHEN n<=101 THEN 'false_positive' ELSE 'accepted' END,
                  'bounded-input regression','["review://bounded-input"]'::jsonb,'reviewer'
             FROM generate_series(1,102) n
           RETURNING id,outcome"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(annotation_id)
    .bind(&artifact.patch_digest)
    .bind(&pattern)
    .fetch_all(&mut *seed_tx)
    .await
    .unwrap();
    seed_tx.commit().await.unwrap();
    let support = rows
        .iter()
        .filter(|(_, outcome)| outcome == "false_positive")
        .map(|(id, _)| *id)
        .collect::<Vec<_>>();
    let counterexamples = rows
        .iter()
        .filter(|(_, outcome)| outcome == "accepted")
        .map(|(id, _)| *id)
        .collect::<Vec<_>>();
    let mut all = rows.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    all.sort();
    let mut support = support;
    support.sort();
    let mut counterexamples = counterexamples;
    counterexamples.sort();
    let delta = json!({
        "pattern_fingerprint": pattern,
        "action": "suppress_exact_pattern",
        "rationale": "Validate database-side candidate bounds"
    });
    let negative = json!({
        "pack_digest": "e".repeat(64),
        "artifact_count": 8,
        "semantic_anchors": 50,
        "retained_semantic_anchors": 50,
        "forbidden_omissions": -1,
        "baseline_false_positives": 7,
        "candidate_false_positives": 3,
        "baseline_accepted_yield": 12,
        "candidate_accepted_yield": 12
    });
    // The candidate routine asserts the human bearer through RLS-guarded
    // principal-token reads before validating inputs, so these direct probes
    // need the transaction-bound signed tenant context set first.
    let mut negative_tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(artifact.company_id)
        .execute(&mut *negative_tx)
        .await
        .unwrap();
    let negative_error = sqlx::query_scalar::<_, Uuid>(
        "SELECT company_review_persist_policy_candidate($1,$2,$3,$4,$5,$6,$7,$8,3,$9,$10,true,'{}',$11,$12,'review-owner')",
    )
    .bind(artifact.company_id)
    .bind(artifact.id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(&artifact.patch_digest)
    .bind(SqlxJson(delta.clone()))
    .bind(&all[..4])
    .bind(SqlxJson(negative))
    .bind(&support[..3])
    .bind(&counterexamples)
    .bind(owner_token_id)
    .bind(&owner_token)
    .fetch_one(&mut *negative_tx)
    .await
    .unwrap_err();
    assert!(
        negative_error
            .to_string()
            .contains("nonnegative integer metrics")
    );
    drop(negative_tx);

    let mut class_tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(artifact.company_id)
        .execute(&mut *class_tx)
        .await
        .unwrap();
    let class_error = sqlx::query_scalar::<_, Uuid>(
        "SELECT company_review_persist_policy_candidate($1,$2,$3,$4,$5,$6,$7,$8,3,$9,$10,false,$11,$12,$13,'review-owner')",
    )
    .bind(artifact.company_id)
    .bind(artifact.id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(&artifact.patch_digest)
    .bind(SqlxJson(delta))
    .bind(&all)
    .bind(SqlxJson(serde_json::to_value(held_out()).unwrap()))
    .bind(&support)
    .bind(&counterexamples)
    .bind(vec!["counterexample_conflict_too_high".to_string()])
    .bind(owner_token_id)
    .bind(&owner_token)
    .fetch_one(&mut *class_tx)
    .await
    .unwrap_err();
    assert!(
        class_error
            .to_string()
            .contains("outcome class exceeds 100")
    );
    drop(class_tx);
}

#[sqlx::test(migrations = "./migrations")]
async fn policy_decisions_have_an_exact_replay_key(pool: PgPool) {
    let columns: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM information_schema.columns
           WHERE table_schema='public' AND table_name='company_review_policy_version_events'
             AND column_name='decision_key'"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(columns, 1, "policy decisions require a durable replay key");
}

#[sqlx::test(migrations = "./migrations")]
async fn explicit_outcomes_drive_human_versioned_promotion_and_rollback(pool: PgPool) {
    let artifact = seed_artifact(&pool).await;
    let owner_token = seed_owner(&pool, artifact.company_id).await;
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker','worker','active')",
    )
    .bind(artifact.company_id)
    .execute(&pool)
    .await
    .unwrap();
    let owner_token_id = attest_human(&pool, artifact.company_id, "review-owner").await;
    let pattern = "b".repeat(64);
    let kinds = [
        FindingOutcomeKind::FalsePositive,
        FindingOutcomeKind::LowValue,
        FindingOutcomeKind::Duplicate,
        FindingOutcomeKind::Accepted,
    ];
    let mut outcome_ids = Vec::new();
    for (index, kind) in kinds.into_iter().enumerate() {
        let annotation_id = annotation(&pool, &artifact, index as i32 + 1).await;
        let request = request(&pattern, kind);
        let id = persist_explicit_finding_outcome(
            &pool,
            &artifact,
            annotation_id,
            &request,
            owner_token_id,
            &owner_token,
            "review-owner",
        )
        .await
        .unwrap();
        assert_eq!(
            persist_explicit_finding_outcome(
                &pool,
                &artifact,
                annotation_id,
                &request,
                owner_token_id,
                &owner_token,
                "review-owner",
            )
            .await
            .unwrap(),
            id
        );
        outcome_ids.push(id);
    }
    let delta = BoundedReviewPolicyDelta {
        pattern_fingerprint: pattern,
        action: ReviewPolicyAction::SuppressExactPattern,
        rationale: "Suppress only this repeatedly disproven exact pattern".into(),
    };
    let (candidate, decision) = persist_calibration_candidate(
        &pool,
        &artifact,
        &delta,
        &outcome_ids,
        &held_out(),
        3,
        owner_token_id,
        &owner_token,
        "review-owner",
    )
    .await
    .unwrap();
    assert!(decision.eligible_for_human_promotion);
    let runtime_can_insert_policy_events: bool = sqlx::query_scalar(
        "SELECT has_table_privilege('hsm_company_runtime','company_review_policy_version_events','INSERT')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!runtime_can_insert_policy_events);
    assert!(
        promote_candidate(
            &pool,
            &artifact,
            candidate,
            Uuid::new_v4(),
            owner_token_id,
            &owner_token,
            "worker",
            "self promote",
        )
        .await
        .unwrap_err()
        .contains("human owner/admin")
    );
    let direct_event_bypass = sqlx::query(
        r#"INSERT INTO company_review_policy_version_events
           (company_id,version,decision_key,decision,candidate_id,previous_active_candidate_id,
            active_candidate_id,decided_principal_token_id,decided_by,reason)
           VALUES($1,1,$4,'promoted',$2,NULL,$2,$3,'review-owner','direct SQL bypass')"#,
    )
    .bind(artifact.company_id)
    .bind(candidate)
    .bind(owner_token_id)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(direct_event_bypass.to_string().contains("direct review"));
    let promotion_key = Uuid::new_v4();
    let promotion = promote_candidate(
        &pool,
        &artifact,
        candidate,
        promotion_key,
        owner_token_id,
        &owner_token,
        "review-owner",
        "Held-out gates and evidence reviewed",
    )
    .await
    .unwrap();
    assert_eq!(
        promote_candidate(
            &pool,
            &artifact,
            candidate,
            promotion_key,
            owner_token_id,
            &owner_token,
            "review-owner",
            "Held-out gates and evidence reviewed",
        )
        .await
        .unwrap(),
        promotion
    );
    assert!(
        promote_candidate(
            &pool,
            &artifact,
            candidate,
            promotion_key,
            owner_token_id,
            &owner_token,
            "review-owner",
            "duplicate",
        )
        .await
        .unwrap_err()
        .contains("decision key owns a different")
    );
    let mut successor_eval = held_out();
    successor_eval.baseline_false_positives = 8;
    let (successor_candidate, successor_decision) = persist_calibration_candidate(
        &pool,
        &artifact,
        &delta,
        &outcome_ids,
        &successor_eval,
        3,
        owner_token_id,
        &owner_token,
        "review-owner",
    )
    .await
    .unwrap();
    assert!(successor_decision.eligible_for_human_promotion);
    let successor_promotion = promote_candidate(
        &pool,
        &artifact,
        successor_candidate,
        Uuid::new_v4(),
        owner_token_id,
        &owner_token,
        "review-owner",
        "Successor candidate reviewed",
    )
    .await
    .unwrap();
    assert!(
        rollback_promotion(
            &pool,
            &artifact,
            successor_promotion,
            candidate,
            Uuid::new_v4(),
            owner_token_id,
            &owner_token,
            "review-owner",
            "candidate path mismatch",
        )
        .await
        .unwrap_err()
        .contains("currently active")
    );
    let rollback_key = Uuid::new_v4();
    let rollback = rollback_promotion(
        &pool,
        &artifact,
        successor_promotion,
        successor_candidate,
        rollback_key,
        owner_token_id,
        &owner_token,
        "review-owner",
        "Rollback after monitored regression",
    )
    .await
    .unwrap();
    assert_eq!(
        rollback_promotion(
            &pool,
            &artifact,
            successor_promotion,
            successor_candidate,
            rollback_key,
            owner_token_id,
            &owner_token,
            "review-owner",
            "Rollback after monitored regression",
        )
        .await
        .unwrap(),
        rollback
    );
    assert!(
        rollback_promotion(
            &pool,
            &artifact,
            promotion,
            candidate,
            Uuid::new_v4(),
            owner_token_id,
            &owner_token,
            "review-owner",
            "stale rollback must not reverse a non-current promotion",
        )
        .await
        .unwrap_err()
        .contains("currently active")
    );
    let versions: Vec<(i64, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT version,decision,active_candidate_id FROM company_review_policy_version_events WHERE company_id=$1 ORDER BY version",
    )
    .bind(artifact.company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        versions,
        vec![
            (1, "promoted".into(), Some(candidate)),
            (2, "promoted".into(), Some(successor_candidate)),
            (3, "rolled_back".into(), Some(candidate))
        ]
    );
    assert_ne!(promotion, rollback);
    let immutable = sqlx::query(
        "UPDATE company_review_policy_candidates SET eligible=false WHERE company_id=$1 AND id=$2",
    )
    .bind(artifact.company_id)
    .bind(candidate)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(immutable.to_string().contains("append-only"));
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(artifact.task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_state, "open");
}

#[sqlx::test(migrations = "./migrations")]
async fn unsupported_candidate_persists_refusal_but_cannot_promote(pool: PgPool) {
    let artifact = seed_artifact(&pool).await;
    let owner_token = seed_owner(&pool, artifact.company_id).await;
    let owner_token_id = attest_human(&pool, artifact.company_id, "review-owner").await;
    let pattern = "c".repeat(64);
    let annotation_id = annotation(&pool, &artifact, 1).await;
    let outcome_id = persist_explicit_finding_outcome(
        &pool,
        &artifact,
        annotation_id,
        &request(&pattern, FindingOutcomeKind::FalsePositive),
        owner_token_id,
        &owner_token,
        "review-owner",
    )
    .await
    .unwrap();
    let delta = BoundedReviewPolicyDelta {
        pattern_fingerprint: pattern,
        action: ReviewPolicyAction::SuppressExactPattern,
        rationale: "Sparse candidate retained for audit".into(),
    };
    let (candidate, decision) = persist_calibration_candidate(
        &pool,
        &artifact,
        &delta,
        &[outcome_id],
        &held_out(),
        3,
        owner_token_id,
        &owner_token,
        "review-owner",
    )
    .await
    .unwrap();
    assert!(!decision.eligible_for_human_promotion);
    assert!(
        decision
            .refusal_reasons
            .contains(&"minimum_explicit_support_not_met".into())
    );
    assert!(
        decision
            .refusal_reasons
            .contains(&"counterexample_set_missing".into())
    );
    let direct_ineligible_promotion = sqlx::query(
        r#"INSERT INTO company_review_policy_version_events
           (company_id,version,decision_key,decision,candidate_id,previous_active_candidate_id,
            active_candidate_id,decided_principal_token_id,decided_by,reason)
           VALUES($1,1,$4,'promoted',$2,NULL,$2,$3,'review-owner','ineligible direct promotion')"#,
    )
    .bind(artifact.company_id)
    .bind(candidate)
    .bind(owner_token_id)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(
        direct_ineligible_promotion
            .to_string()
            .contains("direct review")
    );
    assert!(
        promote_candidate(
            &pool,
            &artifact,
            candidate,
            Uuid::new_v4(),
            owner_token_id,
            &owner_token,
            "review-owner",
            "must refuse",
        )
        .await
        .unwrap_err()
        .contains("failed held-out gates")
    );
}
