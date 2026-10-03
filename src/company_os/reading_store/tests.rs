use super::*;
use crate::company_os::{
    reading_diff::{ReadingCompilerPolicy, ReadingPlanProposal, compile_reading_diff},
    review_intelligence::{load_projection_bound, tests::seed_artifact},
    review_manifest::parse_diff_manifest,
};

#[test]
fn outcome_status_never_treats_fallback_as_compiled() {
    let fallback = ReadingDiffOutcome::FullDiffFallback {
        patch_digest: "a".repeat(64),
        refusal: "bad plan".into(),
        reading_rendered: false,
        full_diff_authoritative: true,
    };
    assert_eq!(
        outcome_status(&fallback),
        ("refused", Some("bad plan".into()))
    );
}

async fn projection(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    policy_digest: &str,
) -> ReviewIntelligenceProjection {
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_review_intelligence_projections
              (company_id,task_id,run_id,review_artifact_id,patch_digest,
               root_content_digest,changed_file_proof_key,model_id,provider_route,
               prompt_policy_digest,compiler_protocol_version,requested_by)
           VALUES($1,$2,$3,$4,$5,$6,$7,'review-model','canonical/model-gateway',$8,
                  'reading-diff/v1','test')
           RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(&artifact.patch_digest)
    .bind(&artifact.root_content_digest)
    .bind(&artifact.changed_file_proof_key)
    .bind(policy_digest)
    .fetch_one(pool)
    .await
    .unwrap();
    load_projection_bound(pool, artifact, id)
        .await
        .unwrap()
        .unwrap()
}

fn generation(
    artifact: &ReviewArtifact,
    manifest: &DiffManifest,
    summary: &str,
) -> ReadingGenerationResult {
    let proposal = ReadingPlanProposal {
        patch_digest: artifact.patch_digest.clone(),
        manifest_digest: manifest.manifest_digest.clone(),
        summary: summary.into(),
        remove: vec![],
        fold: vec![],
        elide: vec![],
    };
    let compiled = compile_reading_diff(
        &artifact.patch,
        manifest,
        proposal.clone(),
        &ReadingCompilerPolicy::default(),
    )
    .unwrap();
    ReadingGenerationResult {
        proposal: Some(proposal),
        outcome: ReadingDiffOutcome::Reading {
            projection: compiled,
        },
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn cache_is_exact_immutable_scoped_and_records_gateway_economics(pool: PgPool) {
    let artifact = seed_artifact(&pool).await;
    let manifest = parse_diff_manifest(&artifact.patch, &artifact.patch_digest).unwrap();
    let first_projection = projection(&pool, &artifact, &"a".repeat(64)).await;
    let generated = generation(&artifact, &manifest, "Inspect the exact state transition");
    let receipt = ReadingGenerationReceipt {
        latency_ms: 321,
        output_tokens: 87,
        provider_cached: false,
        provider_finished: true,
    };

    let first = persist_reading_generation(
        &pool,
        &artifact,
        &first_projection,
        &manifest,
        &generated,
        &receipt,
    )
    .await
    .unwrap();
    assert_eq!(
        persist_reading_generation(
            &pool,
            &artifact,
            &first_projection,
            &manifest,
            &generated,
            &receipt,
        )
        .await
        .unwrap(),
        first
    );

    let changed = generation(&artifact, &manifest, "A different immutable plan");
    assert!(
        persist_reading_generation(
            &pool,
            &artifact,
            &first_projection,
            &manifest,
            &changed,
            &receipt,
        )
        .await
        .unwrap_err()
        .contains("different immutable")
    );

    let second_projection = projection(&pool, &artifact, &"b".repeat(64)).await;
    let second = persist_reading_generation(
        &pool,
        &artifact,
        &second_projection,
        &manifest,
        &generated,
        &receipt,
    )
    .await
    .unwrap();
    assert_ne!(
        first, second,
        "policy changes must invalidate the exact cache key"
    );

    let stored = latest(
        &pool,
        artifact.company_id,
        artifact.task_id,
        artifact.run_id,
        artifact.id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(stored.projection_id, second_projection.id);
    assert_eq!(stored.latency_ms, 321);
    assert_eq!(stored.output_tokens, 87);
    assert_eq!(stored.gateway_receipt.0["ledger"], "llm_gateway_events");
    assert_eq!(stored.gateway_receipt.0["provider_finished"], true);
    assert!(
        latest(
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

    let immutable = sqlx::query(
        "UPDATE company_review_reading_diffs SET output_tokens=88 WHERE company_id=$1 AND id=$2",
    )
    .bind(artifact.company_id)
    .bind(first)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(immutable.to_string().contains("immutable"));
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(artifact.task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_state, "open");
}
