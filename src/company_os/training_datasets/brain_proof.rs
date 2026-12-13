//! Authenticated workflow with an isolated tenant and a loopback work-order service.
use crate::company_os::{
    governed_effect::canonical_digest,
    http_ops::centralized_mutation_admission_tests::{
        human_membership_token, pinned_transport_env, seed_company,
        training_dataset_http_tests::{call, request_with_lease, runtime_router},
    },
};
use axum::{http::StatusCode, Router};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json, PgPool};
use uuid::Uuid;

mod dispatch_tests;

struct Workshop {
    pool: PgPool,
    app: Router,
    company: Uuid,
    agent: String,
    agent_id: Uuid,
    human: String,
}
const RULE: &str = r#"(defn classify [scheduled] (if scheduled "Planned." "Unplanned."))"#;

fn task_group(company: Uuid, held: bool, emergency: bool) -> Uuid {
    (1..=512)
        .map(Uuid::from_u128)
        .filter(|id| {
            let mut h = Sha256::new();
            h.update(b"hsm.company_os.training_dataset.split.v1\0");
            h.update(company.as_bytes());
            h.update([1]);
            h.update(id.as_bytes());
            (h.finalize()[0] < 51) == held
        })
        .nth(usize::from(emergency))
        .unwrap()
}

async fn coach(case: &Workshop, run: Uuid, project: Uuid) {
    let path = format!("/api/company/companies/{}/agent-runs/{run}", case.company);
    let (status, detail) = call(&case.app, "GET", &path, &case.human, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "run: {detail}");
    assert_eq!(detail["project_id"], project.to_string());
    let (status, body) = call(
        &case.app,
        "POST",
        &format!("{path}/feedback"),
        &case.human,
        json!({"kind":"correction","body":"Planned."}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "feedback: {body}");
    let id = body["event"]["id"].as_str().unwrap();
    let promote = format!("{path}/feedback/{id}/promote-task");
    let request = json!({"title":"Review ongoing maintenance classification","owner_persona":"ops","coach_project":true});
    let (status, denied) = call(&case.app, "POST", &promote, &case.agent, request.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "agent coaching: {denied}");
    let (status, promoted) = call(&case.app, "POST", &promote, &case.human, request).await;
    assert_eq!(status, StatusCode::CREATED, "project coaching: {promoted}");
    assert_eq!(promoted["coach_project"], true);
    assert_eq!(promoted["feedback_event_id"], id);
}

async fn record_case(case: &Workshop, project: Uuid, held: bool, emergency: bool) -> Uuid {
    let pool = &case.pool;
    let company = case.company;
    let task = task_group(company, held, emergency);
    let (prompt, number) = match (emergency, held) {
        (false, false) => ("How should a planned maintenance window be classified?", 1),
        (false, true) => ("Classify a scheduled maintenance window.", 3),
        (true, false) => ("How should an emergency outage be classified?", 4),
        (true, true) => ("Classify an unexpected emergency outage.", 5),
    };
    let condition = if emergency {
        "Emergency work without a scheduled window."
    } else {
        "Scheduled work."
    };
    sqlx::query(
        "INSERT INTO tasks(id,company_id,title,display_number,project_id,owner_persona)
        VALUES($1,$2,$3,$4,$5,'ops')",
    )
    .bind(task)
    .bind(company)
    .bind(prompt)
    .bind(number)
    .bind(project)
    .execute(pool)
    .await
    .unwrap();
    let path = format!("/api/company/companies/{company}/schema-catalog/ask?q=scheduled");
    let (status, response) = call(&case.app, "GET", &path, &case.human, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "shared evidence: {response}");
    let source = &response["sources"][0];
    assert_eq!(source["kind"], "memory");
    assert_eq!(
        source["quote"],
        "Scheduled work is planned. Emergency work is unplanned."
    );
    let memory_ref = format!("memory:{}", source["id"].as_str().unwrap());
    let answer = company_os_world::World::load(vec![(RULE.into(), vec![])])
        .unwrap()
        .call(
            "classify",
            &[json!(!emergency)],
            Default::default(),
            &Default::default(),
        )
        .value
        .unwrap();
    let mut references = vec![memory_ref];
    if held && !emergency {
        let (status, context) = call(
            &case.app,
            "GET",
            &format!("/api/company/tasks/{task}/llm-context"),
            &case.human,
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "later worker context: {context}");
        let system = context["combined_system_addon"].as_str().unwrap();
        let feedback = system
            .split_once("<run-feedback>\n")
            .unwrap()
            .1
            .split_once("\n</run-feedback>")
            .unwrap()
            .0;
        let correction: Value = serde_json::from_str(feedback).unwrap();
        assert_eq!(correction["body"], answer);
        assert_eq!(correction["kind"], "correction");
        references.push(format!(
            "feedback:{}",
            correction["event_id"].as_str().unwrap()
        ));
    }
    let episode = Uuid::new_v4();
    let input = json!({"task":task,"episode":episode,"classification":answer});
    let path = format!("/api/company/companies/{company}/decision-episodes");
    let opened = chrono::Utc::now() - chrono::Duration::days(3);
    let (status, body) = call(
        &case.app,
        "POST",
        &path,
        &case.agent,
        json!({
        "decision_key":format!("dispatchpolicy-{task}"),"open":{
            "episode_id":episode,"company_id":company,"task_id":task,"goal_id":null,
            "dri_ref":"owner","opened_by":"owner","question":prompt,
            "objective":"Dispatch a maintenance order under the current rule.",
            "expected_outcomes":[{"metric":"resolved_count","direction":"at_least",
                "target":{"canonical_value":"1","unit":"cases","currency":null},
                "evaluation_note":"Confirm a single order with the contractor."}],
            "alternatives":[{"key":"dispatch","label":"Dispatch"},{"key":"defer","label":"Defer"}],
            "context_digest":canonical_digest(&input),"policy_version":"classify.v1",
            "policy_digest":canonical_digest(&json!(RULE)),
            "outcome_horizon_at":opened+chrono::Duration::days(1),"opened_at":opened,
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "open episode: {body}");
    let path = format!("{path}/{episode}");
    let commands = format!("{path}/commands");
    let (status, body) = call(
        &case.app,
        "POST",
        &commands,
        &case.agent,
        json!({"command":{"command":"record_recommendation","body":{"option_key":"dispatch",
            "rationale":"The current maintenance rule classifies the reported conditions.","confidence":0.9,
            "evidence_refs":references,"recommended_at":opened}}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "recommendation: {body}");
    let lineage = dispatch_tests::dispatch(case, task, input, &commands, held).await;
    let run: Uuid = serde_json::from_value(lineage["run_id"].clone()).unwrap();
    if !held && !emergency {
        coach(case, run, project).await;
    }
    let evidence_ref = format!("execution:{}", lineage["execution_id"].as_str().unwrap());
    let now = chrono::Utc::now();
    let (status, body) = call(&case.app, "POST", &commands, &case.agent,
        json!({"command":{"command":"observe_outcome","body":{"observation_id":Uuid::new_v4(),"status":"mature",
            "summary":answer,"observed_at":now,"as_of":now,"comparison":{"kind":"not_established"},
            "evidence_refs":[evidence_ref],"measures":[{"metric":"resolved_count","value":{"state":"known",
                "canonical_value":"1","unit":"cases","currency":null,"provenance":"operator_supplied"}}]}}})).await;
    assert_eq!(status, StatusCode::OK, "observation: {body}");
    let head = &body["episode"]["head"];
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
    let request = json!({"expected_head_sequence":head["sequence"],"expected_head_hash":head["event_hash"],"rationale":"Reviewed maintenance correction.",
        "curation":{"kind":"reusable_decision","summary":"Apply the scheduled maintenance rule.","evidence_refs":[evidence_ref],
        "eval_case":{"label":label,"persona":"ops","prompt":prompt,"conditions":[condition],"expected_outcome":answer,
            "expected_tools":[],"scorer":"answer_keywords","kpis":{"answer_keywords":[if emergency {"unplanned"} else {"planned"}]},"threshold":1.0,"weight":1.0}}});
    let (status, body) = call(
        &case.app,
        "POST",
        &format!("{path}/curations"),
        &case.agent,
        request,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "curation: {body}");
    body["curation"]["id"].as_str().unwrap().parse().unwrap()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn company_brain_maintenance_workflow(pool: PgPool) {
    let _transport = pinned_transport_env().await;
    let (company, agent, agent_id) = seed_company(&pool, "maintenance-workshop").await;
    let human = human_membership_token(&pool, company, agent_id, "owner").await;
    let root = tempfile::tempdir().unwrap();
    let app = runtime_router(&pool, root.path().to_owned()).await;
    let case = Workshop {
        pool: pool.clone(),
        app,
        company,
        agent,
        agent_id,
        human,
    };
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
             VALUES($1,'shared','Maintenance','Scheduled work is planned. Emergency work is unplanned.')",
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
        record_case(&case, project, false, false).await,
        record_case(&case, project, true, false).await,
        record_case(&case, project, false, true).await,
        record_case(&case, project, true, true).await,
    ];
    let path = format!("/api/company/companies/{company}/schema-catalog/ask?q=Northwind");
    let (status, result) = call(&case.app, "GET", &path, &case.human, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "query: {result}");
    assert_eq!(result["can_read_decisions"], true);
    assert_search_access(&case).await;
    let rows = result["records"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows.iter()
            .filter(|row| row["decisions"][0]["events"][0]["body"]["summary"] == "Planned.")
            .count(),
        2
    );
    for row in rows {
        assert_eq!(row["entities"]["project"], "Northwind");
        assert_eq!(row["documents"][0]["source"], "schedule");
        let event = &row["decisions"][0]["events"][0];
        assert!(matches!(
            event["body"]["summary"].as_str(),
            Some("Planned." | "Unplanned.")
        ));
        let id = event["body"]["evidence_refs"][0]
            .as_str()
            .unwrap()
            .strip_prefix("execution:")
            .unwrap();
        let receipt: Json<Value> = sqlx::query_scalar(
            "SELECT payload->'lineage' FROM governance_events
            WHERE company_id=$1 AND action IN ('authored_openapi_tool_executed','authored_tool_effect_reconciled') AND subject_id=$2",
        )
        .bind(company)
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipt["execution_id"], id);
        assert!(receipt["approval"]["approval_request_id"].is_string());
        assert!(receipt["approval"]["consumed_receipt_id"].is_string());
    }
    let path = format!("/api/company/companies/{company}/model-training/datasets");
    let (status, proposed) = call(
        &case.app,
        "POST",
        &path,
        &case.agent,
        json!({"curation_ids":ids,"world_definition_names":["classify"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "dataset: {proposed}");
    let dataset: Uuid = proposed["dataset_id"].as_str().unwrap().parse().unwrap();
    let (status, review) = call(&case.app,"POST",&format!("{path}/{dataset}/review"),&case.human,
        json!({"expected_dataset_digest":proposed["manifest"]["dataset_digest"],"decision":"approve",
            "note":"Reviewed both scheduled and emergency maintenance examples and classification rule."})).await;
    assert_eq!(status, StatusCode::OK, "dataset approval: {review}");
    let dataset_path = format!("{path}/{dataset}");
    let (code, preview) = call(&case.app, "GET", &dataset_path, &case.human, Value::Null).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(preview["decision"], "approve");
    assert_eq!(preview["manifest_digest"], review["manifest_digest"]);
    let manifest = &preview["manifest"];
    assert_eq!(manifest, &proposed["manifest"]);
    let mut shards = Vec::new();
    for split in ["train", "held_out"] {
        let shard_path = format!("{dataset_path}/shards/{split}");
        let (code, _) = call(&case.app, "GET", &shard_path, &case.agent, Value::Null).await;
        assert_eq!(code, StatusCode::FORBIDDEN, "agent export of {split}");
        let (code, shard) = call(&case.app, "GET", &shard_path, &case.human, Value::Null).await;
        assert_eq!(code, StatusCode::OK, "owner export of {split}");
        assert_eq!(shard["digest"], manifest[split]["digest"]);
        assert_eq!(shard["dataset_digest"], review["dataset_digest"]);
        shards.push(shard);
    }
    let [train, held]: [Value; 2] = shards.try_into().unwrap();
    if std::env::var_os("HSM_BRAIN_PROOF_BASE").is_some() {
        crate::company_os::model_releases::brain_proof::exercise(
            &case.app,
            &case.agent,
            &case.human,
            dataset,
            manifest.clone(),
            train,
            held,
        )
        .await;
    }
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE company_world_heads SET status='retired' WHERE company_id=$1")
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(super::approved_training_input_tx(&mut tx, company, dataset)
        .await
        .is_err());
    let observed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_reputation_events WHERE company_id=$1 AND event_kind='query')",
    ).bind(company).fetch_one(&mut *tx).await.unwrap();
    assert!(observed, "worker context must record the reputation query");
    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
    for table in [
        "company_reputation_events",
        "company_worker_environment_lease_events",
        "company_worker_environment_lease_tool_grants",
        "company_worker_environment_leases",
        "company_tool_executions",
        "company_approval_requests",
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

async fn assert_search_access(case: &Workshop) {
    let path = format!("/api/company/companies/{}/schema-catalog/ask", case.company);
    let shared = format!("{path}?q=Northwind&can_read_decisions=true");
    let restricted = format!("{path}?q=dispatchpolicy");
    let documents = format!("{path}?q=schedule");
    for role in ["member", "viewer", "admin"] {
        let token = human_membership_token(&case.pool, case.company, case.agent_id, role).await;
        let (status, shared_body) = call(&case.app, "GET", &shared, &token, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{role} search: {shared_body}");
        let privileged = role == "admin";
        assert_eq!(shared_body["can_read_decisions"], privileged);
        let records = shared_body["records"].as_array().unwrap();
        assert_eq!(records.len(), 4);
        for row in records {
            assert_eq!(row["entities"]["project"], "Northwind");
            assert_eq!(row["documents"][0]["source"], "schedule");
            assert_eq!(
                row["decisions"].as_array().unwrap().len(),
                usize::from(privileged)
            );
        }
        let (status, docs) = call(&case.app, "GET", &documents, &token, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{role} documents: {docs}");
        assert_eq!(docs["sources"].as_array().unwrap().len(), 4);
        assert_eq!(docs["sources"][0]["kind"], "document");
        assert_eq!(docs["sources"][0]["quote"], "Maintenance schedule");
        let (status, matches) = call(&case.app, "GET", &restricted, &token, Value::Null).await;
        assert_eq!(matches["sources"], json!([]));
        assert_eq!(status, StatusCode::OK, "{role} search: {matches}");
        assert_eq!(
            matches["records"].as_array().unwrap().len(),
            if privileged { 4 } else { 0 }
        );
    }
    let (other, _, owner) = seed_company(&case.pool, "foreign-search").await;
    let foreign = human_membership_token(&case.pool, other, owner, "owner").await;
    for token in [&case.agent, &foreign] {
        let (status, body) = call(&case.app, "GET", &shared, token, Value::Null).await;
        assert!(
            matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
            "{body}"
        );
        assert!(body.get("records").is_none());
    }
}
