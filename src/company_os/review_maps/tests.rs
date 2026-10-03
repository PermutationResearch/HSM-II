use super::*;
use crate::company_os::{
    review_intelligence::{load_projection_bound, tests::seed_artifact},
    review_manifest::{
        ReviewFocusProposal, ReviewMapContext, ReviewMapProposal, ReviewRisk, parse_diff_manifest,
        validate_review_map,
    },
};
use sha2::{Digest, Sha256};

fn expected_focus_id(projection_id: Uuid, title: &str, hunk_refs: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"company-os.review-map/v1");
    for part in [
        projection_id.to_string(),
        title.to_string(),
        hunk_refs.join(","),
    ] {
        hasher.update([0]);
        hasher.update(part.as_bytes());
    }
    format!("focus:{:x}", hasher.finalize())
}

#[test]
fn focus_progress_requires_bounded_status_and_explicit_ignore_reason() {
    assert_eq!(
        normalized_progress(UpdateFocusProgressRequest {
            status: "reviewed".into(),
            status_reason: None,
        })
        .unwrap(),
        ("reviewed".to_string(), None)
    );
    assert!(
        normalized_progress(UpdateFocusProgressRequest {
            status: "ignored".into(),
            status_reason: Some("  ".into()),
        })
        .unwrap_err()
        .contains("explicit reason")
    );
    assert!(
        normalized_progress(UpdateFocusProgressRequest {
            status: "approved".into(),
            status_reason: None,
        })
        .unwrap_err()
        .contains("todo")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn persisted_map_is_exact_idempotent_scoped_and_non_authoritative(pool: PgPool) {
    let artifact = seed_artifact(&pool).await;
    let projection_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_review_intelligence_projections
              (company_id,task_id,run_id,review_artifact_id,patch_digest,
               root_content_digest,changed_file_proof_key,model_id,provider_route,
               prompt_policy_digest,compiler_protocol_version,requested_by)
           VALUES($1,$2,$3,$4,$5,$6,$7,'review-model','canonical/model-gateway',$8,'review-map/v1','test')
           RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(&artifact.patch_digest)
    .bind(&artifact.root_content_digest)
    .bind(&artifact.changed_file_proof_key)
    .bind("a".repeat(64))
    .fetch_one(&pool)
    .await
    .unwrap();
    let projection = load_projection_bound(&pool, &artifact, projection_id)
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
        task_context: json!({"acceptance_criteria":[]}),
    };
    let map = validate_review_map(
        &context,
        ReviewMapProposal {
            summary: "One exact behavior change".into(),
            change_type: "behavioral".into(),
            blast_radius: "single file".into(),
            focuses: vec![ReviewFocusProposal {
                title: "State transition".into(),
                logical_flow: "old to new".into(),
                explanation: "Inspect the exact changed behavior".into(),
                reviewer_questions: vec!["Is this transition intended?".into()],
                risk: ReviewRisk::Medium,
                risk_reasons: vec!["Behavior changes".into()],
                tags: vec!["behavior".into()],
                hunk_refs: vec![hunk_id],
                evidence_refs: vec![],
            }],
        },
    )
    .unwrap();

    let id = persist_validated_review_map(&pool, &artifact, &projection, &manifest, &map)
        .await
        .unwrap();
    assert_eq!(
        persist_validated_review_map(&pool, &artifact, &projection, &manifest, &map)
            .await
            .unwrap(),
        id
    );
    let mut changed = map.clone();
    changed.summary = "Different output".into();
    assert!(
        persist_validated_review_map(&pool, &artifact, &projection, &manifest, &changed)
            .await
            .unwrap_err()
            .contains("different immutable")
    );
    let stored = latest_map_pool(
        &pool,
        artifact.company_id,
        artifact.task_id,
        artifact.run_id,
        artifact.id,
    )
    .await
    .unwrap()
    .unwrap();
    assert!(proof_matches(&stored, &artifact));
    let database_digest: String = sqlx::query_scalar(
        "SELECT company_review_jsonb_digest(review_map) FROM company_review_maps WHERE company_id=$1 AND id=$2",
    )
    .bind(artifact.company_id)
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored.map_digest, database_digest);
    assert!(
        latest_map_pool(
            &pool,
            Uuid::new_v4(),
            artifact.task_id,
            artifact.run_id,
            artifact.id,
        )
        .await
        .unwrap()
        .is_none()
    );
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(artifact.task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_state, "open");
    let projection_status: String = sqlx::query_scalar(
        "SELECT generation_status FROM company_review_intelligence_projections WHERE id=$1",
    )
    .bind(projection_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(projection_status, "completed");

    let runtime_map_insert: bool = sqlx::query_scalar(
        "SELECT has_table_privilege('hsm_company_runtime','company_review_maps','INSERT')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        !runtime_map_insert,
        "runtime must not forge the persisted manifest trusted by delivery"
    );
    let canonical_manifest_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_review_artifact_manifests WHERE company_id=$1 AND review_artifact_id=$2",
    )
    .bind(artifact.company_id)
    .bind(artifact.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        canonical_manifest_count, 1,
        "the broker artifact must own the canonical manifest before map generation"
    );
    let mut forged_manifest = serde_json::to_value(&manifest).unwrap();
    forged_manifest["changed_rows"] = json!(999_999);
    let map_json = serde_json::to_value(&map).unwrap();
    let mut runtime = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *runtime)
        .await
        .unwrap();
    let forged = sqlx::query_scalar::<_, Uuid>(
        "SELECT company_review_persist_map($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(projection.id)
    .bind(&artifact.patch_digest)
    .bind(&manifest.manifest_digest)
    .bind(SqlxJson(forged_manifest))
    .bind(SqlxJson(map_json))
    .fetch_one(&mut *runtime)
    .await
    .unwrap_err();
    assert!(forged.to_string().contains("broker-owned manifest"));

    let malformed_projection_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_review_intelligence_projections
              (company_id,task_id,run_id,review_artifact_id,patch_digest,
               root_content_digest,changed_file_proof_key,model_id,provider_route,
               prompt_policy_digest,compiler_protocol_version,requested_by)
           VALUES($1,$2,$3,$4,$5,$6,$7,'review-model','canonical/model-gateway',$8,'review-map/v1','test')
           RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(&artifact.patch_digest)
    .bind(&artifact.root_content_digest)
    .bind(&artifact.changed_file_proof_key)
    .bind("f".repeat(64))
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut valid_for_projection = serde_json::to_value(&map).unwrap();
    valid_for_projection["projection_id"] = json!(malformed_projection_id);
    let title = valid_for_projection["focuses"][0]["title"]
        .as_str()
        .unwrap()
        .to_string();
    let hunk_refs = valid_for_projection["focuses"][0]["hunk_refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    valid_for_projection["focuses"][0]["id"] = json!(expected_focus_id(
        malformed_projection_id,
        &title,
        &hunk_refs
    ));

    let mut invented_hunk = valid_for_projection.clone();
    invented_hunk["focuses"][0]["hunk_refs"] = json!(["hunk:invented"]);
    let mut wrong_counts = valid_for_projection.clone();
    wrong_counts["evidence_basis_counts"]["observed"] = json!(1);
    let mut null_schema = valid_for_projection.clone();
    null_schema["schema"] = Value::Null;
    let mut null_authority = valid_for_projection.clone();
    null_authority["authority"] = Value::Null;
    let mut forged_focus_id = valid_for_projection.clone();
    forged_focus_id["focuses"][0]["id"] = json!(format!("focus:{}", "0".repeat(64)));
    let mut missing_risk_reason = valid_for_projection.clone();
    missing_risk_reason["focuses"][0]["risk"] = json!("high");
    missing_risk_reason["focuses"][0]["risk_reasons"] = json!([]);
    let mut null_risk = valid_for_projection.clone();
    null_risk["focuses"][0]["risk"] = Value::Null;
    let mut invalid_question = valid_for_projection.clone();
    invalid_question["focuses"][0]["reviewer_questions"] = json!([""]);
    let mut unicode_whitespace = valid_for_projection.clone();
    unicode_whitespace["summary"] = json!("\u{2003}");
    let mut padded_title = valid_for_projection.clone();
    let padded = format!("{} ", "x".repeat(256));
    padded_title["focuses"][0]["title"] = json!(&padded);
    padded_title["focuses"][0]["id"] = json!(expected_focus_id(
        malformed_projection_id,
        &padded,
        &hunk_refs,
    ));
    let mut fabricated_evidence = valid_for_projection.clone();
    fabricated_evidence["focuses"][0]["evidence"] = json!([{
        "id": "evidence:fabricated",
        "kind": "test",
        "basis": Value::Null,
        "summary": "caller fabricated"
    }]);
    let mut duplicate_coverage = valid_for_projection.clone();
    duplicate_coverage["coverage"]["covered_hunks"] =
        json!([hunk_refs[0].clone(), hunk_refs[0].clone()]);
    let mut invalid_order = valid_for_projection.clone();
    let mut second_focus = invalid_order["focuses"][0].clone();
    second_focus["title"] = json!("Another exact focus");
    second_focus["id"] = json!(expected_focus_id(
        malformed_projection_id,
        "Another exact focus",
        &hunk_refs,
    ));
    let mut focuses = vec![invalid_order["focuses"][0].clone(), second_focus];
    focuses.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    focuses.reverse();
    invalid_order["focuses"] = json!(focuses);

    for (label, malformed_map, expected_error) in [
        ("invented hunk", invented_hunk, "semantic invariants"),
        ("evidence counts", wrong_counts, "semantic invariants"),
        ("null schema", null_schema, "payload is not exactly bound"),
        (
            "null authority",
            null_authority,
            "payload is not exactly bound",
        ),
        ("stable focus id", forged_focus_id, "semantic invariants"),
        ("risk reasons", missing_risk_reason, "semantic invariants"),
        ("null risk", null_risk, "semantic invariants"),
        ("string bounds", invalid_question, "semantic invariants"),
        (
            "unicode whitespace",
            unicode_whitespace,
            "semantic invariants",
        ),
        ("untrimmed byte bound", padded_title, "semantic invariants"),
        (
            "fabricated evidence",
            fabricated_evidence,
            "semantic invariants",
        ),
        (
            "duplicate coverage",
            duplicate_coverage,
            "semantic invariants",
        ),
        ("focus order", invalid_order, "semantic invariants"),
    ] {
        let malformed = sqlx::query_scalar::<_, Uuid>(
            "SELECT company_review_persist_map($1,$2,$3,$4,$5,$6,$7,$8,$9)",
        )
        .bind(artifact.company_id)
        .bind(artifact.task_id)
        .bind(artifact.run_id)
        .bind(artifact.id)
        .bind(malformed_projection_id)
        .bind(&artifact.patch_digest)
        .bind(&manifest.manifest_digest)
        .bind(SqlxJson(serde_json::to_value(&manifest).unwrap()))
        .bind(SqlxJson(malformed_map))
        .fetch_one(&pool)
        .await
        .unwrap_err();
        assert!(
            malformed.to_string().contains(expected_error),
            "{label} must fail at the SQL semantic boundary: {malformed}"
        );
    }
    let mut valid_v_boundary = valid_for_projection;
    valid_v_boundary["summary"] = json!("v");
    let valid_v_map_id: Uuid =
        sqlx::query_scalar("SELECT company_review_persist_map($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(artifact.company_id)
            .bind(artifact.task_id)
            .bind(artifact.run_id)
            .bind(artifact.id)
            .bind(malformed_projection_id)
            .bind(&artifact.patch_digest)
            .bind(&manifest.manifest_digest)
            .bind(SqlxJson(serde_json::to_value(&manifest).unwrap()))
            .bind(SqlxJson(valid_v_boundary))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!valid_v_map_id.is_nil());
}
