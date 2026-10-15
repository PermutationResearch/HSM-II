use super::*;
use crate::company_os::{
    reading_diff::{compile_reading_diff, ReadingCompilerPolicy, ReadingPlanProposal},
    review_calibration::FindingOutcomeKind,
    review_calibration_store::{persist_explicit_finding_outcome, RecordFindingOutcome},
    review_intelligence::{
        load_projection_bound,
        tests::{seed_artifact, seed_owner},
    },
    review_manifest::{
        parse_diff_manifest, validate_review_map, DiffManifest, ReviewFocusProposal,
        ReviewMapContext, ReviewMapProposal, ReviewRisk, ValidatedReviewMap,
    },
    review_maps::persist_validated_review_map,
    review_readiness::{
        derive_decision_readiness, ReviewEvidenceKind, ReviewEvidenceState,
        ReviewFocusProgressInput, ReviewScopeBinding, ReviewVerifierKind, TypedReviewEvidence,
    },
};
use axum::{
    body::{to_bytes, Body},
    http::{Method, Request},
};
use tower::ServiceExt;

struct MockConnector {
    deliveries: usize,
    identity: ConnectorIdentity,
    finding_ids: Vec<Uuid>,
}

impl ReviewDeliveryConnector for MockConnector {
    async fn deliver(
        &mut self,
        _idempotency_key: &str,
        _preview: &ReviewDeliveryPreview,
    ) -> Result<ConnectorDeliveryReceipt, String> {
        self.deliveries += 1;
        Ok(ConnectorDeliveryReceipt {
            provider: self.identity.provider.clone(),
            remote_id: "remote-42".into(),
            acknowledged: false,
            resolved: false,
        })
    }

    async fn synchronize(&mut self, remote_id: &str) -> Result<ConnectorResolution, String> {
        Ok(ConnectorResolution {
            provider: self.identity.provider.clone(),
            config_digest: self.identity.config_digest.clone(),
            remote_id: remote_id.into(),
            acknowledged: true,
            resolved: false,
            resolution_ref: Some("ack-42".into()),
            findings: self
                .finding_ids
                .iter()
                .map(
                    |id| crate::company_os::review_delivery::ConnectorFindingResolution {
                        finding_outcome_id: *id,
                        acknowledged: true,
                        resolved: false,
                        resolution_ref: Some(format!("ack-{id}")),
                    },
                )
                .collect(),
        })
    }
}

async fn exact_fixture(
    pool: &PgPool,
) -> (
    ReviewArtifact,
    DiffManifest,
    ValidatedReviewMap,
    ReviewDeliveryPreview,
    Uuid,
    String,
) {
    let artifact = seed_artifact(pool).await;
    let owner_token = seed_owner(pool, artifact.company_id).await;
    let owner_token_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_principal_tokens WHERE company_id=$1 AND principal='review-owner'",
    )
    .bind(artifact.company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_connectors
           (company_id,connector_key,label,provider_key,base_url,policy,status)
           VALUES($1,'github','GitHub review delivery','github','https://connector.invalid/review',
                  '{"review_delivery_enabled":true}'::jsonb,'configured')"#,
    )
    .bind(artifact.company_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO connector_accounts(company_id,provider,account_ref,status) VALUES($1,'github','primary','active')",
    )
    .bind(artifact.company_id)
    .execute(pool)
    .await
    .unwrap();
    let projection_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_review_intelligence_projections
           (company_id,task_id,run_id,review_artifact_id,patch_digest,root_content_digest,
            changed_file_proof_key,model_id,provider_route,prompt_policy_digest,
            compiler_protocol_version,requested_by)
           VALUES($1,$2,$3,$4,$5,$6,$7,'review-model','canonical/model-gateway',$8,
                  'review-map/v1','test') RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(&artifact.patch_digest)
    .bind(&artifact.root_content_digest)
    .bind(&artifact.changed_file_proof_key)
    .bind("a".repeat(64))
    .fetch_one(pool)
    .await
    .unwrap();
    let projection = load_projection_bound(pool, &artifact, projection_id)
        .await
        .unwrap()
        .unwrap();
    let manifest = parse_diff_manifest(&artifact.patch, &artifact.patch_digest).unwrap();
    let hunk_id = manifest.hunks[0].id.clone();
    let context = ReviewMapContext {
        projection: &projection,
        artifact: &artifact,
        manifest: &manifest,
        evidence: &[],
        task_context: json!({}),
    };
    let map = validate_review_map(
        &context,
        ReviewMapProposal {
            summary: "Exact behavior change".into(),
            change_type: "behavioral".into(),
            blast_radius: "one file".into(),
            focuses: vec![ReviewFocusProposal {
                title: "Changed behavior".into(),
                logical_flow: "old to new".into(),
                explanation: "Review the exact changed hunk".into(),
                reviewer_questions: vec!["Is this intended?".into()],
                risk: ReviewRisk::Medium,
                risk_reasons: vec!["Behavior changed".into()],
                tags: vec!["behavior".into()],
                hunk_refs: vec![hunk_id.clone()],
                evidence_refs: vec![],
            }],
        },
    )
    .unwrap();
    let map_id = persist_validated_review_map(pool, &artifact, &projection, &manifest, &map)
        .await
        .unwrap();
    let map_digest: String = sqlx::query_scalar(
        "SELECT map_digest FROM company_review_maps WHERE company_id=$1 AND id=$2",
    )
    .bind(artifact.company_id)
    .bind(map_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let annotation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_os_review_annotations
           (company_id,task_id,run_id,agent_id,workspace_generation,backend,vcs_commit_id,
            path,file_digest,start_line,start_anchor,end_line,end_anchor,body,idempotency_key,
            principal,file_lease_generation,file_lease_fence_digest,review_artifact_id)
           VALUES($1,$2,$3,'reviewer',$4,$5,$6,$7,$8,1,'anchor',1,'anchor','Finding',
                  'review-delivery-annotation','reviewer',$9,$10,$11) RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.workspace_generation as i64)
    .bind(&artifact.backend)
    .bind(&artifact.vcs_commit_id)
    .bind(&artifact.files[0].path)
    .bind(&artifact.files[0].file_digest)
    .bind(artifact.files[0].file_lease_generation as i64)
    .bind(&artifact.files[0].file_lease_fence_digest)
    .bind(artifact.id)
    .fetch_one(pool)
    .await
    .unwrap();
    let outcome_id = persist_explicit_finding_outcome(
        pool,
        &artifact,
        annotation_id,
        &RecordFindingOutcome {
            submission_key: Uuid::new_v4(),
            pattern_fingerprint: "c".repeat(64),
            outcome: FindingOutcomeKind::Accepted,
            reason: "Reviewer confirmed this finding".into(),
            evidence_refs: vec!["review://finding/exact".into()],
        },
        owner_token_id,
        &owner_token,
        "review-owner",
    )
    .await
    .unwrap();
    let preview = build_delivery_preview(
        artifact.id,
        map_id,
        &artifact.patch_digest,
        &map_digest,
        &manifest,
        &map,
        "One exact outbound finding",
        vec![OutboundFinding {
            finding_outcome_id: outcome_id,
            annotation_id,
            hunk_id,
            path: manifest.files[0].display_path.clone(),
            side: "new".into(),
            start_line: 1,
            end_line: 1,
            summary: "Finding".into(),
        }],
        DeliveryDestination {
            connector_key: "github".into(),
            account_ref: "primary".into(),
            remote_subject: "owner/repo#42".into(),
        },
        {
            let mut tx = pool.begin().await.unwrap();
            let identity = current_identity_tx(
                &mut tx,
                artifact.company_id,
                &DeliveryDestination {
                    connector_key: "github".into(),
                    account_ref: "primary".into(),
                    remote_subject: "owner/repo#42".into(),
                },
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            identity
        },
    )
    .unwrap();
    (artifact, manifest, map, preview, outcome_id, owner_token)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn approved_delivery_is_idempotent_synced_scoped_and_promoted_only_explicitly(pool: PgPool) {
    let (artifact, manifest, review_map, preview, finding_outcome_id, owner_token) =
        exact_fixture(&pool).await;
    let reading = compile_reading_diff(
        &artifact.patch,
        &manifest,
        ReadingPlanProposal {
            patch_digest: artifact.patch_digest.clone(),
            manifest_digest: manifest.manifest_digest.clone(),
            summary: "Exact live rollout reading".into(),
            remove: vec![],
            fold: vec![],
            elide: vec![],
        },
        &ReadingCompilerPolicy::default(),
    )
    .unwrap();
    assert!(reading.non_applicable);
    assert!(reading.full_diff_authoritative);
    assert_eq!(
        reading.retention.original_changed_rows,
        reading.retention.retained_changed_rows
    );
    let scope = ReviewScopeBinding {
        company_id: artifact.company_id,
        task_id: artifact.task_id,
        run_id: artifact.run_id,
        review_artifact_id: artifact.id,
        projection_id: review_map.projection_id,
        review_map_id: preview.review_map_id,
        patch_digest: artifact.patch_digest.clone(),
        manifest_digest: manifest.manifest_digest.clone(),
    };
    let evidence = |id: &str,
                    kind: ReviewEvidenceKind,
                    state: ReviewEvidenceState,
                    verifier: ReviewVerifierKind| {
        let basis = if state == ReviewEvidenceState::Missing {
            crate::company_os::review_manifest::EvidenceBasis::Missing
        } else {
            crate::company_os::review_manifest::EvidenceBasis::Observed
        };
        TypedReviewEvidence {
            id: id.into(),
            scope: scope.clone(),
            kind,
            basis,
            state,
            verifier: Some(verifier),
            summary: format!("Exact rollout evidence {id}"),
            source_ref: Some(format!("review-rollout://{id}")),
            focus_refs: vec![review_map.focuses[0].id.clone()],
            blocking: false,
        }
    };
    let disclosed = derive_decision_readiness(
        scope.clone(),
        &manifest,
        &review_map,
        &[ReviewFocusProgressInput {
            focus_id: review_map.focuses[0].id.clone(),
            status: "reviewed".into(),
        }],
        &[
            evidence(
                "acceptance",
                ReviewEvidenceKind::AcceptanceCriterion,
                ReviewEvidenceState::Passed,
                ReviewVerifierKind::Human,
            ),
            evidence(
                "tests-skipped",
                ReviewEvidenceKind::Test,
                ReviewEvidenceState::Skipped,
                ReviewVerifierKind::Deterministic,
            ),
            evidence(
                "trace-missing",
                ReviewEvidenceKind::Trace,
                ReviewEvidenceState::Missing,
                ReviewVerifierKind::Deterministic,
            ),
        ],
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(disclosed.tests_and_gates.state, "skipped");
    assert_eq!(disclosed.traces.state, "missing");
    assert!(!disclosed.no_known_blockers);
    let owner_token_id = attest_human(&pool, artifact.company_id, "review-owner").await;
    let mut demotion = pool.begin().await.unwrap();
    sqlx::query(
        r#"UPDATE company_role_bindings binding SET principal_ref=$2
           FROM company_review_human_authorities human
           WHERE human.company_id=$1 AND human.principal_token_id=$3
             AND binding.id=human.role_binding_id"#,
    )
    .bind(artifact.company_id)
    .bind(Uuid::new_v4().to_string())
    .bind(owner_token_id)
    .execute(&mut *demotion)
    .await
    .unwrap();
    let demoted = require_human_owner_admin(
        &mut demotion,
        artifact.company_id,
        owner_token_id,
        "review-owner",
        "test approval",
    )
    .await
    .unwrap_err();
    assert!(demoted.contains("authenticated human owner/admin"));
    let revocations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_review_human_authority_revocations WHERE company_id=$1 AND principal_token_id=$2",
    )
    .bind(artifact.company_id)
    .bind(owner_token_id)
    .fetch_one(&mut *demotion)
    .await
    .unwrap();
    assert_eq!(revocations, 1);
    demotion.rollback().await.unwrap();
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker','worker','active')",
    )
    .bind(artifact.company_id)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let admission = VerifiedMutationAdmission {
        company_id: artifact.company_id,
        actor: "review-owner".into(),
        platform_authority: false,
    };
    let service = || {
        router()
            .with_state(state.clone())
            .layer(Extension(admission.clone()))
    };
    let base = format!(
        "/api/company/companies/{}/tasks/{}/runs/{}/review-artifacts/{}/deliveries",
        artifact.company_id, artifact.task_id, artifact.run_id, artifact.id
    );
    let request = Request::builder()
        .method(Method::POST)
        .uri(&base)
        .header("content-type", "application/json")
        .header(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            &owner_token,
        )
        .body(Body::from(
            json!({
                "review_map_id":preview.review_map_id,
                "summary":preview.summary,
                "findings":preview.findings,
                "destination":preview.destination,
            })
            .to_string(),
        ))
        .unwrap();
    let response = service().oneshot(request).await.unwrap();
    let response_status = response.status();
    let response_bytes = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    assert_eq!(
        response_status,
        StatusCode::OK,
        "preview response: {}",
        String::from_utf8_lossy(&response_bytes)
    );
    assert!(!String::from_utf8_lossy(&response_bytes).contains(&owner_token));
    let response: Value = serde_json::from_slice(&response_bytes).unwrap();
    assert!(response["preview"]["destination"]
        .get("access_token")
        .is_none());
    assert_eq!(response["preview"]["task_mutation_authority"], false);
    let batch = Uuid::parse_str(response["delivery_batch_id"].as_str().unwrap()).unwrap();
    assert_eq!(
        persist_delivery_preview(&pool, &artifact, &preview, "review-owner")
            .await
            .unwrap(),
        batch
    );
    let forged = build_delivery_preview(
        artifact.id,
        preview.review_map_id,
        &artifact.patch_digest,
        &preview.map_digest,
        &manifest,
        &review_map,
        "Forged persisted annotation",
        vec![OutboundFinding {
            summary: "A forged summary".into(),
            ..preview.findings[0].clone()
        }],
        preview.destination.clone(),
        preview.connector.clone(),
    )
    .unwrap();
    assert!(
        persist_delivery_preview(&pool, &artifact, &forged, "review-owner")
            .await
            .unwrap_err()
            .contains("persisted annotation")
    );
    let wrong_scope = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/company/companies/{}/tasks/{}/runs/{}/review-artifacts/{}/deliveries/{batch}/approve",
            artifact.company_id,
            Uuid::new_v4(),
            artifact.run_id,
            artifact.id,
        ))
        .header("content-type", "application/json")
        .header(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            &owner_token,
        )
        .body(Body::from(
            json!({
                "approval_key":Uuid::new_v4(),
                "payload_digest":preview.payload_digest,
                "reason":"wrong URL scope",
            })
            .to_string(),
        ))
        .unwrap();
    assert_ne!(
        service().oneshot(wrong_scope).await.unwrap().status(),
        StatusCode::OK
    );
    let fixed_outcome = persist_explicit_finding_outcome(
        &pool,
        &artifact,
        preview.findings[0].annotation_id,
        &RecordFindingOutcome {
            submission_key: Uuid::new_v4(),
            pattern_fingerprint: "d".repeat(64),
            outcome: FindingOutcomeKind::Fixed,
            reason: "Finding was fixed before task promotion".into(),
            evidence_refs: vec!["review://finding/fixed".into()],
        },
        owner_token_id,
        &owner_token,
        "review-owner",
    )
    .await
    .unwrap();
    let mut outcome_check = pool.begin().await.unwrap();
    assert!(
        !promotable_outcome(&mut outcome_check, artifact.company_id, fixed_outcome)
            .await
            .unwrap()
    );
    outcome_check.rollback().await.unwrap();
    let runtime_can_mutate_human_rbac: bool = sqlx::query_scalar(
        "SELECT has_table_privilege('hsm_company_runtime','company_role_bindings','INSERT')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!runtime_can_mutate_human_rbac);
    let runtime_direct_review_inserts: (bool, bool, bool) = sqlx::query_as(
        r#"SELECT has_table_privilege('hsm_company_runtime','company_review_delivery_batches','INSERT'),
                  has_table_privilege('hsm_company_runtime','company_review_delivery_approvals','INSERT'),
                  has_table_privilege('hsm_company_runtime','company_review_task_promotions','INSERT')"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(runtime_direct_review_inserts, (false, false, false));
    let mut connector = MockConnector {
        deliveries: 0,
        identity: preview.connector.clone(),
        finding_ids: vec![finding_outcome_id],
    };
    assert!(deliver_approved_batch(
        &pool,
        artifact.company_id,
        batch,
        Uuid::new_v4(),
        &mut connector,
    )
    .await
    .unwrap_err()
    .contains("explicit approval"));
    assert!(approve_delivery(
        &pool,
        artifact.company_id,
        batch,
        Uuid::new_v4(),
        &preview.payload_digest,
        owner_token_id,
        &owner_token,
        "worker",
        "worker self approval",
    )
    .await
    .unwrap_err()
    .contains("human owner/admin"));
    let readable_token_hash: String = sqlx::query_scalar(
        "SELECT token_hash FROM company_principal_tokens WHERE company_id=$1 AND id=$2",
    )
    .bind(artifact.company_id)
    .bind(owner_token_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(approve_delivery(
        &pool,
        artifact.company_id,
        batch,
        Uuid::new_v4(),
        &preview.payload_digest,
        owner_token_id,
        &readable_token_hash,
        "review-owner",
        "stored hashes are not bearer capabilities",
    )
    .await
    .unwrap_err()
    .contains("possession"));
    let direct_approval_bypass = sqlx::query(
        r#"INSERT INTO company_review_delivery_approvals
           (company_id,delivery_batch_id,approval_key,payload_digest,
            approved_principal_token_id,reason,approved_by)
           VALUES($1,$2,$3,$4,$5,'direct SQL bypass','review-owner')"#,
    )
    .bind(artifact.company_id)
    .bind(batch)
    .bind(Uuid::new_v4())
    .bind(&preview.payload_digest)
    .bind(owner_token_id)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(direct_approval_bypass.to_string().contains("direct review"));
    let direct_invented_hunk = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO company_review_delivery_batches
           (company_id,task_id,run_id,review_artifact_id,review_map_id,patch_digest,map_digest,
            payload_digest,summary,findings,destination,connector,created_by)
           SELECT company_id,task_id,run_id,review_artifact_id,review_map_id,patch_digest,map_digest,
                  $3,summary,jsonb_set(findings,'{0,hunk_id}',to_jsonb('hunk:invented'::text)),
                  destination,connector,'adversary'
             FROM company_review_delivery_batches WHERE company_id=$1 AND id=$2 RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(batch)
    .bind("e".repeat(64))
    .fetch_one(&pool)
    .await
    .unwrap_err();
    assert!(direct_invented_hunk.to_string().contains("direct review"));
    let mut invented_findings = preview.findings.clone();
    invented_findings[0].hunk_id = "hunk:invented".into();
    let invented_digest: String = sqlx::query_scalar(
        r#"SELECT company_review_delivery_payload_digest($1,$2,$3,$4,$5,$6,$7,$8)"#,
    )
    .bind(artifact.id)
    .bind(preview.review_map_id)
    .bind(&preview.patch_digest)
    .bind(&preview.map_digest)
    .bind(&preview.summary)
    .bind(SqlxJson(&invented_findings))
    .bind(SqlxJson(&preview.destination))
    .bind(SqlxJson(&preview.connector))
    .fetch_one(&pool)
    .await
    .unwrap();
    let guarded_invented_hunk = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT company_review_create_delivery_batch(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,'adversary')"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(preview.review_map_id)
    .bind(&preview.patch_digest)
    .bind(&preview.map_digest)
    .bind(invented_digest)
    .bind(&preview.summary)
    .bind(SqlxJson(&invented_findings))
    .bind(SqlxJson(&preview.destination))
    .bind(SqlxJson(&preview.connector))
    .fetch_one(&pool)
    .await
    .unwrap_err();
    assert!(guarded_invented_hunk.to_string().contains("invented hunk"));
    let approval_key = Uuid::new_v4();
    let approval_request = Request::builder()
        .method(Method::POST)
        .uri(format!("{base}/{batch}/approve"))
        .header("content-type", "application/json")
        .header(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            &owner_token,
        )
        .body(Body::from(
            json!({
                "approval_key":approval_key,
                "payload_digest":preview.payload_digest,
                "reason":"Exact outbound payload reviewed",
            })
            .to_string(),
        ))
        .unwrap();
    let approval_response = service().oneshot(approval_request).await.unwrap();
    assert_eq!(approval_response.status(), StatusCode::OK);
    let approval_response: Value = serde_json::from_slice(
        &to_bytes(approval_response.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(approval_response["external_effect_approved"], true);
    let approval = Uuid::parse_str(approval_response["approval_id"].as_str().unwrap()).unwrap();
    assert_eq!(
        approve_delivery(
            &pool,
            artifact.company_id,
            batch,
            approval_key,
            &preview.payload_digest,
            owner_token_id,
            &owner_token,
            "review-owner",
            "Exact outbound payload reviewed",
        )
        .await
        .unwrap(),
        approval
    );
    let idempotency_key = format!("review-delivery:{}:{batch}", artifact.company_id);
    let stale_attempt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_review_delivery_attempts
           (company_id,delivery_batch_id,attempt_key,connector_idempotency_key,status,
            started_at,lease_expires_at,connector_id,account_id,provider,connector_config_digest)
           SELECT company_id,id,$3,$4,'started',now()-interval '10 minutes',
                  now()-interval '5 minutes',
                  connector_id,account_id,provider,connector_config_digest
             FROM company_review_delivery_batches WHERE company_id=$1 AND id=$2 RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(batch)
    .bind(Uuid::new_v4())
    .bind(&idempotency_key)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut delivery_claim = pool.begin().await.unwrap();
    let (claimed_batch, claimed_attempt, durable) = claim_delivery_tx(
        &mut delivery_claim,
        artifact.company_id,
        batch,
        Uuid::new_v4(),
    )
    .await
    .unwrap();
    delivery_claim.commit().await.unwrap();
    assert!(durable.is_none());
    let claimed_attempt = claimed_attempt.unwrap();
    assert_eq!(claimed_attempt, (stale_attempt_id, 2));
    let stale_receipt = ConnectorDeliveryReceipt {
        provider: preview.connector.provider.clone(),
        remote_id: "remote-stale".into(),
        acknowledged: false,
        resolved: false,
    };
    let stale_settlement = sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,origin,family)
           VALUES($1,'review_delivery_connector','review_delivery_connector_receipt',
                  'review_delivery_batch',$2,$3,'system','review_delivery')"#,
    )
    .bind(artifact.company_id)
    .bind(batch.to_string())
    .bind(SqlxJson(json!({
        "schema": "company-os.review-delivery-receipt/v1",
        "delivery_batch_id": batch,
        "delivery_attempt_id": stale_attempt_id,
        "delivery_attempt_generation": 1,
        "connector_idempotency_key": idempotency_key,
        "connector_id": preview.connector.connector_id,
        "account_id": preview.connector.account_id,
        "connector_config_digest": preview.connector.config_digest,
        "provider": stale_receipt.provider,
        "remote_id": stale_receipt.remote_id,
        "acknowledged": stale_receipt.acknowledged,
        "resolved": stale_receipt.resolved,
        "receipt": stale_receipt,
    })))
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(stale_settlement.to_string().contains("live fenced attempt"));
    let receipt = deliver_claimed_batch(
        &pool,
        artifact.company_id,
        batch,
        claimed_batch,
        claimed_attempt,
        &mut connector,
    )
    .await
    .unwrap();
    assert_eq!(receipt.remote_id, "remote-42");
    let stored: (String, String, SqlxJson<Value>) = sqlx::query_as(
        "SELECT family,subject_id,payload FROM governance_events WHERE company_id=$1 AND action='review_delivery_connector_receipt'",
    )
    .bind(artifact.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored.0, "review_delivery");
    assert_eq!(stored.1, batch.to_string());
    assert_eq!(stored.2 .0["receipt"], json!(receipt));
    let projected: (Uuid, SqlxJson<ConnectorDeliveryReceipt>) = sqlx::query_as(
        "SELECT delivery_batch_id,receipt FROM company_review_delivery_receipts WHERE company_id=$1 AND delivery_batch_id=$2",
    )
    .bind(artifact.company_id)
    .bind(batch)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(projected.0, batch);
    assert_eq!(projected.1 .0, receipt);
    assert_eq!(
        deliver_approved_batch(
            &pool,
            artifact.company_id,
            batch,
            Uuid::new_v4(),
            &mut connector,
        )
        .await
        .unwrap(),
        receipt
    );
    assert_eq!(connector.deliveries, 1);
    let attempt: (Uuid, i64) = sqlx::query_as(
        "SELECT id,lease_generation FROM company_review_delivery_attempts WHERE company_id=$1 AND delivery_batch_id=$2",
    )
    .bind(artifact.company_id)
    .bind(batch)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut late_failure = pool.begin().await.unwrap();
    settle_unknown(
        &mut late_failure,
        artifact.company_id,
        attempt,
        "late concurrent transport error",
    )
    .await
    .unwrap();
    late_failure.commit().await.unwrap();
    let attempt_status: String =
        sqlx::query_scalar("SELECT status FROM company_review_delivery_attempts WHERE id=$1")
            .bind(attempt.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(attempt_status, "delivered");
    let direct_attempt_regression = sqlx::query(
        "UPDATE company_review_delivery_attempts SET status='unknown',error='regress' WHERE id=$1",
    )
    .bind(attempt.0)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(direct_attempt_regression
        .to_string()
        .contains("cannot regress"));
    let task_count_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id=$1")
            .bind(artifact.company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let stale_sync_claim: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_review_delivery_sync_claims
           (company_id,delivery_batch_id,connector_id,account_id,provider,
            connector_config_digest,remote_id,claimed_by,status,claimed_at,lease_expires_at)
           SELECT company_id,delivery_batch_id,connector_id,account_id,provider,
                  connector_config_digest,remote_id,'stale-reviewer','claimed',
                  now()-interval '10 minutes',now()-interval '5 minutes'
             FROM company_review_delivery_receipts
            WHERE company_id=$1 AND delivery_batch_id=$2 RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(batch)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut sync_claim = pool.begin().await.unwrap();
    let (live_sync_claim, sync_batch, sync_receipt) =
        claim_sync_tx(&mut sync_claim, artifact.company_id, batch, "reviewer")
            .await
            .unwrap();
    sync_claim.commit().await.unwrap();
    assert_eq!(live_sync_claim, (stale_sync_claim, 2));
    let stale_sync_event = sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,origin,family)
           VALUES($1,'stale-reviewer','review_delivery_sync_event','review_delivery_batch',
                  $2,$3,'system','review_delivery')"#,
    )
    .bind(artifact.company_id)
    .bind(batch.to_string())
    .bind(SqlxJson(json!({
        "schema": "company-os.review-delivery-sync-event/v1",
        "delivery_batch_id": batch,
        "sync_claim_id": stale_sync_claim,
        "sync_claim_generation": 1,
        "finding_outcome_id": finding_outcome_id,
        "connector_id": preview.connector.connector_id,
        "account_id": preview.connector.account_id,
        "provider": preview.connector.provider,
        "connector_config_digest": preview.connector.config_digest,
        "remote_id": receipt.remote_id,
        "acknowledged": true,
        "resolved": false,
        "resolution_ref": "stale",
        "synchronized_by": "stale-reviewer",
    })))
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(stale_sync_event
        .to_string()
        .contains("review delivery sync event requires its claim, batch and finding"));
    let resolution = synchronize_claimed_delivery(
        &pool,
        artifact.company_id,
        batch,
        live_sync_claim,
        sync_batch,
        sync_receipt,
        "reviewer",
        &mut connector,
    )
    .await
    .unwrap();
    assert!(resolution.acknowledged);
    assert!(!resolution.resolved);
    // The sync event is a governed ledger row and the old relation projects it.
    let sync_ledger: (String, String, String, SqlxJson<Value>) = sqlx::query_as(
        "SELECT family,actor,subject_id,payload FROM governance_events_stored \
         WHERE company_id=$1 AND action='review_delivery_sync_event'",
    )
    .bind(artifact.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(sync_ledger.0, "review_delivery");
    assert_eq!(sync_ledger.1, "reviewer");
    assert_eq!(sync_ledger.2, batch.to_string());
    assert_eq!(
        sync_ledger.3 .0["finding_outcome_id"],
        json!(finding_outcome_id)
    );
    assert_eq!(
        sync_ledger.3 .0["sync_claim_generation"],
        json!(live_sync_claim.1)
    );
    let projected_sync: (Uuid, i64, bool, bool, String) = sqlx::query_as(
        "SELECT finding_outcome_id,sync_claim_generation,acknowledged,resolved,synchronized_by \
         FROM company_review_delivery_sync_events WHERE company_id=$1 AND delivery_batch_id=$2",
    )
    .bind(artifact.company_id)
    .bind(batch)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        projected_sync,
        (
            finding_outcome_id,
            live_sync_claim.1,
            true,
            false,
            "reviewer".to_string()
        )
    );
    let task_count_after_sync: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id=$1")
            .bind(artifact.company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(task_count_after_sync, task_count_before);
    let direct_sync_regression = sqlx::query(
        "UPDATE company_review_delivery_sync_claims SET status='unknown',error='regress' WHERE id=$1",
    )
    .bind(stale_sync_claim)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(direct_sync_regression
        .to_string()
        .contains("cannot regress"));
    let mut newer_sync = pool.begin().await.unwrap();
    let (newer_sync_claim, _, _) =
        claim_sync_tx(&mut newer_sync, artifact.company_id, batch, "reviewer")
            .await
            .unwrap();
    newer_sync.commit().await.unwrap();
    let promotion_race = promote_unresolved_finding(
        &pool,
        artifact.company_id,
        batch,
        finding_outcome_id,
        Uuid::new_v4(),
        owner_token_id,
        &owner_token,
        "review-owner",
        "must refuse while a newer synchronization is live",
    )
    .await
    .unwrap_err();
    assert!(promotion_race.contains("latest settled unresolved"));
    sqlx::query(
        r#"UPDATE company_review_delivery_sync_claims
              SET status='unknown',error='test drain',completed_at=now()
            WHERE company_id=$1 AND id=$2 AND fence_generation=$3 AND claimed_by='reviewer'"#,
    )
    .bind(artifact.company_id)
    .bind(newer_sync_claim.0)
    .bind(newer_sync_claim.1)
    .execute(&pool)
    .await
    .unwrap();
    let direct_promotion_bypass = sqlx::query(
        r#"INSERT INTO company_review_task_promotions
           (company_id,delivery_batch_id,finding_outcome_id,promotion_key,task_id,
            promoted_principal_token_id,promoted_by,reason)
           VALUES($1,$2,$3,$4,$5,$6,'review-owner','direct SQL bypass')"#,
    )
    .bind(artifact.company_id)
    .bind(batch)
    .bind(finding_outcome_id)
    .bind(Uuid::new_v4())
    .bind(artifact.task_id)
    .bind(owner_token_id)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(direct_promotion_bypass
        .to_string()
        .contains("direct review"));
    assert!(promote_unresolved_finding(
        &pool,
        artifact.company_id,
        batch,
        finding_outcome_id,
        Uuid::new_v4(),
        owner_token_id,
        &owner_token,
        "worker",
        "self promote",
    )
    .await
    .unwrap_err()
    .contains("human owner/admin"));
    let promotion_key = Uuid::new_v4();
    let task_id = promote_unresolved_finding(
        &pool,
        artifact.company_id,
        batch,
        finding_outcome_id,
        promotion_key,
        owner_token_id,
        &owner_token,
        "review-owner",
        "This unresolved finding belongs in the normal task ledger",
    )
    .await
    .unwrap();
    assert_eq!(
        promote_unresolved_finding(
            &pool,
            artifact.company_id,
            batch,
            finding_outcome_id,
            promotion_key,
            owner_token_id,
            &owner_token,
            "review-owner",
            "This unresolved finding belongs in the normal task ledger",
        )
        .await
        .unwrap(),
        task_id
    );
    let source_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(artifact.task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(source_state, "open");
    sqlx::query(
        r#"UPDATE company_connectors SET policy='{"review_delivery_enabled":false}'::jsonb
           WHERE company_id=$1 AND connector_key='github'"#,
    )
    .bind(artifact.company_id)
    .execute(&pool)
    .await
    .unwrap();
    let disabled = configured_connector(
        &pool,
        artifact.company_id,
        &preview.destination,
        &preview.connector,
    )
    .await
    .err()
    .unwrap();
    assert!(disabled.contains("not configured"));
    let provider_rebind = sqlx::query(
        "UPDATE company_connectors SET provider_key='gitlab' WHERE company_id=$1 AND connector_key='github'",
    )
    .bind(artifact.company_id)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(provider_rebind
        .to_string()
        .contains("review_delivery_connector_fk"));
    sqlx::query(
        r#"UPDATE company_connectors SET base_url='https://changed.invalid/review',
             policy='{"review_delivery_enabled":true}'::jsonb
           WHERE company_id=$1 AND connector_key='github'"#,
    )
    .bind(artifact.company_id)
    .execute(&pool)
    .await
    .unwrap();
    assert!(configured_connector(
        &pool,
        artifact.company_id,
        &preview.destination,
        &preview.connector,
    )
    .await
    .unwrap_err()
    .contains("configuration changed"));
    assert!(persist_delivery_preview(
        &pool,
        &ReviewArtifact {
            company_id: Uuid::new_v4(),
            ..artifact.clone()
        },
        &preview,
        "reviewer",
    )
    .await
    .is_err());
}

/// Two settlements can race on one batch: a holder passes the live-attempt
/// guard just before its lease expires, a reclaim takes the next generation,
/// and both connectors (idempotent on the batch key) report the same remote
/// receipt. The second writer must return the durable receipt, not fail on
/// uq_review_delivery_governance_batch and strand its attempt as `started`.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn duplicate_receipt_settlement_returns_the_durable_receipt(pool: PgPool) {
    let (artifact, _manifest, _map, preview, finding_outcome_id, owner_token) =
        exact_fixture(&pool).await;
    let owner_token_id = attest_human(&pool, artifact.company_id, "review-owner").await;
    let batch = persist_delivery_preview(&pool, &artifact, &preview, "review-owner")
        .await
        .unwrap();
    approve_delivery(
        &pool,
        artifact.company_id,
        batch,
        Uuid::new_v4(),
        &preview.payload_digest,
        owner_token_id,
        &owner_token,
        "review-owner",
        "Exact outbound payload reviewed",
    )
    .await
    .unwrap();
    let mut claim = pool.begin().await.unwrap();
    let (claimed_batch, attempt, durable) =
        claim_delivery_tx(&mut claim, artifact.company_id, batch, Uuid::new_v4())
            .await
            .unwrap();
    claim.commit().await.unwrap();
    assert!(durable.is_none());
    let attempt = attempt.unwrap();
    let competing = ConnectorDeliveryReceipt {
        provider: preview.connector.provider.clone(),
        remote_id: "remote-42".into(),
        acknowledged: false,
        resolved: false,
    };
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,origin,family)
           VALUES($1,'review_delivery_connector','review_delivery_connector_receipt',
                  'review_delivery_batch',$2,$3,'system','review_delivery')"#,
    )
    .bind(artifact.company_id)
    .bind(batch.to_string())
    .bind(SqlxJson(json!({
        "schema": "company-os.review-delivery-receipt/v1",
        "delivery_batch_id": batch,
        "delivery_attempt_id": attempt.0,
        "delivery_attempt_generation": attempt.1,
        "connector_idempotency_key": format!("review-delivery:{}:{batch}", artifact.company_id),
        "connector_id": preview.connector.connector_id,
        "account_id": preview.connector.account_id,
        "connector_config_digest": preview.connector.config_digest,
        "provider": competing.provider,
        "remote_id": competing.remote_id,
        "acknowledged": competing.acknowledged,
        "resolved": competing.resolved,
        "receipt": competing,
    })))
    .execute(&pool)
    .await
    .expect("the competing settlement holds the live fenced attempt");

    let mut connector = MockConnector {
        deliveries: 0,
        identity: preview.connector.clone(),
        finding_ids: vec![finding_outcome_id],
    };
    let returned = deliver_claimed_batch(
        &pool,
        artifact.company_id,
        batch,
        claimed_batch,
        attempt,
        &mut connector,
    )
    .await
    .expect("a duplicate settlement returns the durable receipt instead of failing");
    assert_eq!(returned, competing);
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='review_delivery_connector_receipt'",
    )
    .bind(artifact.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipts, 1, "exactly one durable receipt per batch");
    let status: String = sqlx::query_scalar(
        "SELECT status FROM company_review_delivery_attempts WHERE company_id=$1 AND id=$2",
    )
    .bind(artifact.company_id)
    .bind(attempt.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        status, "delivered",
        "the settled attempt is not stranded as started"
    );
}
