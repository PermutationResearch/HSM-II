//! One synthetic maintenance decision. Credentials and the field response are
//! fixtures. All persisted links, dataset pins and settlements use PostgreSQL.
use super::{model::Split, store};
use crate::company_os::{
    coaching_context,
    decision_curation::model as curation,
    governed_effect::{canonical_digest, PreparedGovernedEffect},
    integration_executor as field,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json, PgPool};
use uuid::Uuid;

const RULE: &str = r#"(defn classify [scheduled] (if scheduled "Planned." "Unplanned."))"#;

fn task_group(company: Uuid, held: bool) -> Uuid {
    (1..=512)
        .map(Uuid::from_u128)
        .find(|id| {
            let mut h = Sha256::new();
            h.update(b"hsm.company_os.training_dataset.split.v1\0");
            h.update(company.as_bytes());
            h.update([1]);
            h.update(id.as_bytes());
            (h.finalize()[0] < 51) == held
        })
        .unwrap()
}

async fn record_case(pool: &PgPool, company: Uuid, project: Uuid, held: bool) -> Uuid {
    let task = task_group(company, held);
    let prompt = if held {
        "Classify a scheduled maintenance window."
    } else {
        "How should a planned maintenance window be classified?"
    };
    let run: Uuid =
        sqlx::query_scalar("INSERT INTO agent_runs(company_id) VALUES($1) RETURNING id")
            .bind(company)
            .fetch_one(pool)
            .await
            .unwrap();
    let event: Uuid = sqlx::query_scalar(
        "INSERT INTO run_feedback_events(company_id,run_id,kind,actor,body)
        VALUES($1,$2,'correction','owner','Planned.') RETURNING id",
    )
    .bind(company)
    .bind(run)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
            "INSERT INTO tasks
                (id,company_id,title,display_number,project_id,source_run_id,source_feedback_event_id)
             VALUES($1,$2,$3,$4,$5,$6,$7)",
        ).bind(task).bind(company).bind(prompt)
        .bind(if held {2} else {1}).bind(project).bind(run).bind(event).execute(pool).await.unwrap();
    sqlx::query("UPDATE run_feedback_events SET spawned_task_id=$1 WHERE id=$2")
        .bind(task)
        .bind(event)
        .execute(pool)
        .await
        .unwrap();
    let ctx = coaching_context::promoted_feedback(pool, company, task)
        .await
        .unwrap();
    let correction: Value =
        serde_json::from_str(ctx.lines().find(|l| l.starts_with('{')).unwrap()).unwrap();
    let answer = company_os_world::World::load(vec![(RULE.into(), vec![])])
        .unwrap()
        .call(
            "classify",
            &[json!(true)],
            Default::default(),
            &Default::default(),
        )
        .value
        .unwrap();
    assert_eq!(answer, correction["body"]);
    let episode = Uuid::new_v4();
    let input = json!({"task":task,"episode":episode,"classification":answer});
    let effect = PreparedGovernedEffect {
        execution_id: Uuid::new_v4(),
        company_id: company,
        actor: "worker".into(),
        governance: json!({"identity":{"actor":"worker"}}),
        tool_key: "record_classification".into(),
        catalog_meta: json!({"source_kind":"openapi","provider_key":"fixture"}),
        effect_class: "external_mutation".into(),
        input_digest: canonical_digest(&input),
        catalog_digest: canonical_digest(&json!("catalog")),
        descriptor_digest: canonical_digest(&json!("classify")),
    };
    sqlx::query(
            "INSERT INTO company_decision_episodes
                (company_id,id,decision_key,task_id,dri_ref,open_document,open_digest,outcome_horizon_at,opened_at)
             VALUES($1,$2,$2::uuid::text,$3,'owner',jsonb_build_object('company_id',$1::uuid,'episode_id',$2::uuid,'task_id',$3::uuid,
        'goal_id',null,'dri_ref','owner','question',$4::text,'opened_at',now(),'outcome_horizon_at',now()),$5,now(),now())",
        )
        .bind(company).bind(episode).bind(task).bind(prompt).bind(&effect.input_digest).execute(pool).await.unwrap();
    let approval = Uuid::new_v4();
    let flow = json!({"governed_effect":{"state":"prepared","run_id":run,"input_digest":effect.input_digest,
        "human_approval":{"approval_request_id":approval,"decided_by":"fixture-owner"}}});
    let req = field::build_request(&effect, &input, &flow, "openapi_http");
    sqlx::query(
        "INSERT INTO company_tool_executions(id,company_id,tool_key,status,args,flow)
        VALUES($1,$2,$3,'running',$4,$5)",
    )
    .bind(effect.execution_id)
    .bind(company)
    .bind(&effect.tool_key)
    .bind(Json(&input))
    .bind(Json(flow))
    .execute(pool)
    .await
    .unwrap();
    let outcome = field::TerminalOutcome::openapi_response(
        json!({"status":"completed","classification":answer}),
        201,
        "POST",
        false,
    );
    let (_, axum::Json(receipt)) = field::settle_terminal(pool, &effect, &req, outcome)
        .await
        .unwrap();
    let evidence = &receipt["executor_response"]["evidence"];
    assert_eq!(evidence["settlement_state"], "committed");
    assert_eq!(
        evidence["lineage"]["approval"]["approval_request_id"],
        approval.to_string()
    );
    let observed =
        json!({"kind":"outcome_observed","body":{"summary":answer,"lineage":evidence["lineage"]}});
    let hash = canonical_digest(&observed);
    sqlx::query(
        "INSERT INTO company_decision_episode_events
                (company_id,episode_id,sequence,event_kind,event_document,event_hash)
             VALUES($1,$2,1,'outcome_observed',$3,$4)",
    )
    .bind(company)
    .bind(episode)
    .bind(Json(&observed))
    .bind(&hash)
    .execute(pool)
    .await
    .unwrap();
    let content = json!({"schema":"hsm.company_os.surface.v0","title":"Maintenance schedule"});
    sqlx::query(
        "INSERT INTO company_surface_documents
                (company_id,run_id,task_id,owner,provenance_kind,source_id,content,content_sha256)
             VALUES($1,$2,$3,'owner','agent','schedule',$4,$5)",
    )
    .bind(company)
    .bind(run)
    .bind(task)
    .bind(Json(&content))
    .bind(&canonical_digest(&content)[7..])
    .execute(pool)
    .await
    .unwrap();
    let label = format!("maintenance-{task}");
    let request = json!({"expected_head_sequence":1,"expected_head_hash":hash,"rationale":"Reviewed maintenance correction.",
        "curation":{"kind":"reusable_decision","summary":"Apply the scheduled maintenance rule.","evidence_refs":[format!("execution:{}",effect.execution_id)],
        "eval_case":{"label":label,"persona":"ops","prompt":prompt,"conditions":["Scheduled work."],"expected_outcome":answer,
            "expected_tools":[],"scorer":"answer_keywords","kpis":{"answer_keywords":["planned"]},"threshold":1.0,"weight":1.0}}});
    let validated =
        curation::validate_and_digest(&serde_json::from_value(request.clone()).unwrap()).unwrap();
    let case = validated.eval_case.unwrap();
    let eval: Uuid = sqlx::query_scalar(
        "INSERT INTO company_eval_packs
                (company_id,label,persona,prompt,scorer,kpis,threshold,weight,enabled)
             VALUES($1,$2,$3,$4,$5,$6,1,1,true) RETURNING id",
    )
    .bind(company)
    .bind(case.label)
    .bind(case.persona)
    .bind(case.prompt)
    .bind(case.scorer)
    .bind(Json(case.kpis))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query_scalar(
        "INSERT INTO company_decision_curations
                (company_id,episode_id,source_head_sequence,
                 source_head_hash,kind,document,
                 content_digest,curated_by,
                 governance,eval_case_id)
             VALUES($1,$2,1,$3,'reusable_decision',$4,$5,'owner','{}',$6) RETURNING id",
    )
    .bind(company)
    .bind(episode)
    .bind(hash)
    .bind(Json(request))
    .bind(validated.digest)
    .bind(eval)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn company_brain_maintenance_workflow(pool: PgPool) {
    let company = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Workshop')")
        .bind(company)
        .bind(company.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let project = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title) VALUES($1,'Northwind') RETURNING id",
    )
    .bind(company)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_memory_entries_stored
                (company_id,scope,title,body)
             VALUES($1,'shared','Maintenance','Scheduled work is planned.')",
    )
    .bind(company)
    .execute(&pool)
    .await
    .unwrap();
    let version: Uuid = sqlx::query_scalar(
            "INSERT INTO company_world_versions
                (company_id,name,version,source,source_sha256,
                 effect,check_report,checks_passed,status,proposed_by,proposed_by_kind,decided_by,decided_at)
             VALUES($1,'classify',1,$2,$3,'pure','{}',true,'accepted','fixture','human','fixture',now()) RETURNING id",
        )
        .bind(company).bind(RULE).bind(format!("{:x}",Sha256::digest(RULE.as_bytes()))).fetch_one(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO company_world_events
                (company_id,kind,name,version_id,actor,
                 actor_kind)
             VALUES($1,'accepted','classify',$2,'fixture','human')",
    )
    .bind(company)
    .bind(version)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_world_heads
                (company_id,name,version_id,status,updated_by)
             VALUES($1,'classify',$2,'active','fixture')",
    )
    .bind(company)
    .bind(version)
    .execute(&pool)
    .await
    .unwrap();
    let ids = [
        record_case(&pool, company, project, false).await,
        record_case(&pool, company, project, true).await,
    ];
    let rows: Vec<Json<Value>> =
        sqlx::query_scalar(include_str!("../schema_catalog/company_query.sql"))
            .bind(company)
            .bind("What happened at Northwind?")
            .bind(5_i64)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["entities"]["project"], "Northwind");
        assert_eq!(row["documents"][0]["source"], "schedule");
        let event = &row["decisions"][0]["events"][0];
        assert_eq!(event["body"]["summary"], "Planned.");
        assert!(event["body"]["lineage"]["approval"]["approval_request_id"].is_string());
    }
    let mut tx = pool.begin().await.unwrap();
    let data = store::assemble_tx(&mut tx, company, &ids, &["classify".into()])
        .await
        .unwrap();
    let dataset: Uuid = sqlx::query_scalar(
        "INSERT INTO company_model_training_datasets
                (company_id,dataset_digest,document,proposed_by)
             VALUES($1,$2,$3,'worker') RETURNING id",
    )
    .bind(company)
    .bind(data.digest())
    .bind(Json(&data))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let member = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO company_model_training_dataset_reviews
                (company_id,dataset_id,dataset_digest,decision,reviewed_by,
                 reviewer_membership_id,reviewer_human_identity_id,note)
             VALUES($1,$2,$3,'approve',$4,$5,$6,'Reviewed example split')",
    )
    .bind(company)
    .bind(dataset)
    .bind(data.digest())
    .bind(format!("human-membership:{member}"))
    .bind(member)
    .bind(Uuid::new_v4())
    .execute(&mut *tx)
    .await
    .unwrap();
    let approved = super::approved_training_input_tx(&mut tx, company, dataset)
        .await
        .unwrap();
    assert_eq!(approved.manifest, data.manifest());
    if std::env::var_os("HSM_BRAIN_PROOF_BASE").is_some() {
        crate::company_os::model_releases::brain_proof::exercise(
            &mut tx,
            dataset,
            approved.manifest,
            data.shard(Split::Train),
            data.shard(Split::HeldOut),
            approved.rules,
        )
        .await;
    }
    sqlx::query("UPDATE company_world_heads SET status='retired' WHERE company_id=$1")
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(super::approved_training_input_tx(&mut tx, company, dataset)
        .await
        .is_err());
    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
    for table in [
        "company_memory_entries_stored",
        "company_world_projection",
        "company_model_training_datasets",
        "company_model_release_events",
        "company_decision_episode_events",
        "company_decision_curations",
        "company_surface_documents",
    ] {
        let n: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE company_id=$1"))
                .bind(company)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        assert_eq!(n, 0, "remaining rows in {table}");
    }
    tx.commit().await.unwrap();
}
