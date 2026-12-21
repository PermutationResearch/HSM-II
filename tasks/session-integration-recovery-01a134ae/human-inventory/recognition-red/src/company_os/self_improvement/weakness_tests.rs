use serde_json::Value;
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

use super::generate_proposals;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn deterministic_generation_persists_the_weakest_valid_selection_receipt(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('si-weakness','SI Weakness') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let failure_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO run_failure_events(company_id,failure_class,evidence)
           VALUES($1,'schema_mismatch','{"summary":"missing required tool argument"}'::jsonb)
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed failure");

    let created = generate_proposals(&pool, company_id, 1)
        .await
        .expect("generate proposal");
    assert_eq!(created, 1);

    let SqlxJson(patch): SqlxJson<Value> = sqlx::query_scalar(
        "SELECT proposed_patch FROM self_improvement_proposals WHERE failure_event_id=$1",
    )
    .bind(failure_id)
    .fetch_one(&pool)
    .await
    .expect("load persisted proposal");
    let receipt = &patch["hypothesis_selection"];
    assert_eq!(patch["source"], "curated_finite_language");
    assert_eq!(receipt["status"], "selected");
    assert_eq!(receipt["method"], "maximum_extension_cardinality");
    assert_eq!(receipt["selected_hypothesis_id"], "necessary_invariant");
    assert_eq!(receipt["authority"], "proposal_ranking_only");
    assert_eq!(
        receipt["generalization_claim"],
        "none_without_validated_parent_task_prior"
    );
    assert_eq!(
        patch["rule"],
        receipt["candidate_rules"]["necessary_invariant"]
    );
}
