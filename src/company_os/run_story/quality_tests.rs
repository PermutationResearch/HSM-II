use super::*;
use sqlx::PgPool;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn story_only_certifies_independent_omp_business_results(pool: PgPool) {
    let company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('story-proof','Story proof') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_eval_packs(company_id,label,persona,prompt,scorer)
         VALUES($1,'invoice','reviewer','Check the invoice','task_state')",
    )
    .bind(company)
    .execute(&pool)
    .await
    .unwrap();

    for (source, kind, expected) in [
        ("independent", "business_quality", "pass"),
        ("legacy-native", "", "pass"),
        ("live-signals", "", "needs_review"),
        ("re-attested", "business_quality", "needs_review"),
        ("review", "human_review", "needs_review"),
        ("receipt", "receipt_conformance", "needs_review"),
        ("unclassified", "", "needs_review"),
    ] {
        let system = if source == "legacy-native" {
            "hsm"
        } else {
            "zeron-desktop"
        };
        let run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,external_system,status,finished_at,meta)
             VALUES($1,$2,'success',now(),$3) RETURNING id",
        )
        .bind(company)
        .bind(system)
        .bind(if system == "hsm" {
            json!({})
        } else {
            json!({"provider":"omp"})
        })
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut summary = json!({"subject":{"kind":"agent_run","run_id":run},
                                 "task_label":"invoice","scorer":"task_state"});
        if !kind.is_empty() {
            summary["evaluation_kind"] = json!(kind);
        }
        let eval: Uuid = sqlx::query_scalar(
            "INSERT INTO company_eval_runs(company_id,candidate,scorer_version,n_tasks,mean_score,
                pass_threshold,passed,summary,finished_at,dataset_content_hash)
             VALUES($1,$2,'fixture-v1',1,1,0.8,true,$3,now(),company_eval_dataset_content_hash($1))
             RETURNING id",
        )
        .bind(company)
        .bind(source)
        .bind(summary)
        .fetch_one(&pool)
        .await
        .unwrap();

        let actors: &[&str] = if source == "re-attested" {
            &["live_scoring", "reviewer"]
        } else {
            &["reviewer"]
        };
        for actor in actors {
            sqlx::query(
                "INSERT INTO company_run_quality_verdicts(company_id,run_id,eval_run_id,verdict_state,
                    evaluator,evaluated_at,expires_at,scorer_version,dataset_content_hash,evidence_refs,
                    governance,idempotency_key)
                 SELECT company_id,$1,id,'pass',$3,finished_at,finished_at+interval '1 hour',
                        scorer_version,dataset_content_hash,$4,'{}',$3 FROM company_eval_runs WHERE id=$2",
            ).bind(run).bind(eval).bind(*actor)
             .bind(json!([{"kind":"company_eval_run","id":eval}])).execute(&pool).await.unwrap();
        }
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company)
            .await
            .unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_readonly")
            .execute(&mut *tx)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company, run).await.unwrap();
        tx.commit().await.unwrap();
        let story = build_story(company, snapshot).unwrap();
        assert_eq!(
            story.receipts["quality_verdict"]["payload"]["state"],
            "pass"
        );
        assert_eq!(
            story.receipts["quality_verdict"]["payload"]["evaluator"],
            "reviewer"
        );
        assert_eq!(story.trust.outcome_quality.state, expected, "{source}");
        let claim = story
            .claim_checks
            .iter()
            .find(|claim| claim.code == "outcome_quality")
            .unwrap();
        assert_eq!(
            claim.status,
            if expected == "pass" {
                "supported"
            } else {
                "unverified"
            },
            "{source}"
        );
    }
}
