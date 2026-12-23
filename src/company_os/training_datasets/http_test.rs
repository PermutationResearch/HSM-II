use super::*;
use axum::Router;
use hsm_api_contract::extension::canonical_input_digest;
use sha2::{Digest, Sha256};

pub(in crate::company_os) async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Value,
) -> (StatusCode, Value) {
    request_with_lease(app, method, uri, token, body, None).await
}

pub(in crate::company_os) async fn request_with_lease(
    app: &Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Value,
    lease: Option<&crate::company_os::worker_environment_lease::LeaseOwner>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder();
    if let Some(owner) = lease {
        let assertion = crate::company_os::run_capability_grant::issue_worker_lease_assertion(
            owner,
            chrono::Utc::now().timestamp(),
        )
        .unwrap();
        builder = builder.header("x-hsm-worker-lease", assertion);
    }
    let request = builder
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
        .header(PRINCIPAL_TOKEN_HEADER, token)
        .header("Idempotency-Key", Uuid::new_v4().to_string())
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        app.clone().oneshot(request),
    )
    .await
    .unwrap_or_else(|_| panic!("training HTTP request timed out: {method} {uri}"))
    .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({"raw":String::from_utf8_lossy(&bytes)}));
    (status, body)
}

async fn curate_training_case(
    app: &Router,
    company_id: Uuid,
    episode_id: Uuid,
    token: &str,
    label: &str,
) -> Uuid {
    let path = format!("/api/company/companies/{company_id}/decision-episodes");
    let opened = chrono::Utc::now() - chrono::Duration::days(3);
    let (status, body) = call(app, "POST", &path, token, json!({
        "decision_key":format!("training-fixture-{label}"),"open":{
            "episode_id":episode_id,"company_id":company_id,"task_id":null,"goal_id":null,
            "dri_ref":"owner","opened_by":"owner","question":format!("How should the {label} fixture be routed?"),
            "objective":"Route the synthetic fixture under a stated written rule.",
            "expected_outcomes":[{"metric":"resolved_count","direction":"at_least",
                "target":{"canonical_value":"1","unit":"cases","currency":null},
                "evaluation_note":"Independent synthetic observation."}],
            "alternatives":[{"key":"retain","label":"Retain"},{"key":"defer","label":"Defer"}],
            "context_digest":format!("sha256:{}","a".repeat(64)),"policy_version":"fixture.v1",
            "policy_digest":format!("sha256:{}","b".repeat(64)),
            "outcome_horizon_at":opened+chrono::Duration::days(1),"opened_at":opened,
        }}),).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create training episode: {body}"
    );
    let episode = format!("{path}/{episode_id}");
    let mut head = Value::Null;
    for command in [
        json!({"command":"record_recommendation","body":{"option_key":"retain",
            "rationale":"The synthetic written rule applies.","confidence":0.9,
            "evidence_refs":["fixture://written-rule"],"recommended_at":opened}}),
        json!({"command":"resolve","body":{"option_key":"retain","mode":"automated","decided_by":"owner",
            "authority_ref":"fixture://synthetic-resolution","decided_at":opened}}),
        json!({"command":"observe_outcome","body":{"observation_id":Uuid::new_v4(),"status":"mature",
            "summary":"One synthetic case was routed per the rule.","observed_at":opened+chrono::Duration::days(2),
            "as_of":opened+chrono::Duration::days(2),"comparison":{"kind":"not_established"},"evidence_refs":["fixture://observed"],
            "measures":[{"metric":"resolved_count","value":{"state":"known","canonical_value":"1",
                "unit":"cases","currency":null,"provenance":"operator_supplied"}}]}}),
    ] {
        let (status, body) = call(
            app,
            "POST",
            &format!("{episode}/commands"),
            token,
            json!({"command":command}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "record training source evidence: {body}"
        );
        head = body["episode"]["head"].clone();
    }
    let (status, body) = call(app, "POST", &format!("{episode}/curations"), token, json!({
        "expected_head_sequence":head["sequence"],"expected_head_hash":head["event_hash"],
        "rationale":"Curate a synthetic supervised answer under explicit constraints.","curation":{
            "kind":"reusable_decision","summary":"Use the scoped decision rule.","evidence_refs":["fixture://observed"],
            "eval_case":{"label":format!("synthetic-training-{label}"),"persona":"ops",
                "prompt":format!("Route the {label} synthetic fixture."),"conditions":["The written rule applies to this fixture."],
                "expected_outcome":format!("Retain the {label} fixture."),"expected_tools":[],
                "scorer":"answer_keywords","kpis":{"answer_keywords":["retain"]},"threshold":1.0,"weight":1.0}
        }}),).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create training curation: {body}"
    );
    body["curation"]["id"].as_str().unwrap().parse().unwrap()
}

// Select fixture IDs with exactly one group in each documented split bucket.
fn fixture_episode_id(company_id: Uuid, held_out: bool) -> Uuid {
    fixture_episode_at(company_id, held_out, 0)
}

fn fixture_episode_at(company_id: Uuid, held_out: bool, position: usize) -> Uuid {
    (1..=512)
        .map(Uuid::from_u128)
        .filter(|episode| {
            let mut hasher = Sha256::new();
            hasher.update(b"hsm.company_os.training_dataset.split.v1\0");
            hasher.update(company_id.as_bytes());
            hasher.update([0]);
            hasher.update(episode.as_bytes());
            (hasher.finalize()[0] < 51) == held_out
        })
        .nth(position)
        .expect("both deterministic fixture buckets have an ID")
}

struct TrainingFixture {
    app: Router,
    company_id: Uuid,
    agent: String,
    owner: String,
    train: Uuid,
    held: Uuid,
    rule: &'static str,
    version_id: Uuid,
}

pub(in crate::company_os) async fn runtime_router(
    pool: &PgPool,
    root: std::path::PathBuf,
) -> Router {
    let runtime = sqlx::postgres::PgPoolOptions::new()
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    crate::console::console_router(ConsoleState::new(root, Some(runtime)))
}

async fn training_fixture(pool: &PgPool) -> TrainingFixture {
    let (company_id, agent, owner_id) = seed_company(&pool, "training-dataset-fixture").await;
    let owner = human_membership_token(&pool, company_id, owner_id, "owner").await;
    let app = runtime_router(pool, "/tmp/training-dataset-fixture".into()).await;
    let train = curate_training_case(
        &app,
        company_id,
        fixture_episode_id(company_id, false),
        &agent,
        "train",
    )
    .await;
    let held = curate_training_case(
        &app,
        company_id,
        fixture_episode_id(company_id, true),
        &agent,
        "held-out",
    )
    .await;
    let rule = "synthetic-test-rule";
    let source = "(defn synthetic-test-rule [] true)";
    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_world_versions(company_id,name,version,source,source_sha256,effect,
                check_report,checks_passed,status,proposed_by,proposed_by_kind,decided_by,decided_at)
           VALUES($1,$2,1,$3,$4,'pure','{}',true,'accepted','fixture','human','fixture',now()) RETURNING id"#,
    ).bind(company_id).bind(rule).bind(source).bind(format!("{:x}",Sha256::digest(source.as_bytes())))
        .fetch_one(pool).await.unwrap();
    sqlx::query("INSERT INTO company_world_events(company_id,kind,name,version_id,actor,actor_kind) VALUES($1,'accepted',$2,$3,'fixture','human')")
        .bind(company_id).bind(rule).bind(version_id).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO company_world_heads(company_id,name,version_id,status,updated_by) VALUES($1,$2,$3,'active','fixture')")
        .bind(company_id).bind(rule).bind(version_id).execute(pool).await.unwrap();

    TrainingFixture {
        app,
        company_id,
        agent,
        owner,
        train,
        held,
        rule,
        version_id,
    }
}

mod release_http_tests {
    include!("../model_releases/http_test.rs");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn approved_training_exports_bind_the_exact_current_tenant_dataset(pool: PgPool) {
    let _env = pinned_transport_env().await;
    let TrainingFixture {
        app,
        company_id,
        agent,
        owner,
        train,
        held,
        rule,
        version_id,
    } = training_fixture(&pool).await;
    let (other_company, _, other_owner_id) = seed_company(&pool, "training-dataset-foreign").await;
    let foreign = human_membership_token(&pool, other_company, other_owner_id, "owner").await;

    let root = format!("/api/company/companies/{company_id}/model-training/datasets");
    let request = json!({"curation_ids":[held,train],"world_definition_names":[rule]});
    let (status, proposed) = call(&app, "POST", &root, &agent, request.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "propose: {proposed}");
    let id = proposed["dataset_id"].as_str().unwrap();
    let digest = proposed["manifest"]["dataset_digest"].as_str().unwrap();
    let manifest_digest = canonical_input_digest(&proposed["manifest"]);
    assert_eq!(proposed["manifest_digest"], manifest_digest);
    let path = format!("{root}/{id}");
    let train_path = format!("{path}/shards/train");
    let review_path = format!("{path}/review");

    let (status, retry) = call(&app, "POST", &root, &agent, request).await;
    assert_eq!(status, StatusCode::OK, "idempotent proposal: {retry}");
    assert_eq!(retry["dataset_id"], id);
    assert_eq!(
        call(&app, "GET", &path, &agent, Value::Null).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, preview) = call(&app, "GET", &path, &owner, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "owner preview: {preview}");
    assert_eq!(canonical_input_digest(&preview["document"]), digest);
    assert_eq!(
        preview["document"]["rules"][0]["version_id"],
        version_id.to_string()
    );
    assert_eq!(
        call(&app, "GET", &train_path, &owner, Value::Null).await.0,
        StatusCode::FORBIDDEN
    );

    let review = json!({"expected_dataset_digest":digest,"decision":"approve","note":"Synthetic approved examples and rule."});
    assert_eq!(
        call(&app, "POST", &review_path, &agent, review.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let mut wrong_review = review.clone();
    wrong_review["expected_dataset_digest"] = json!(format!("sha256:{}", "e".repeat(64)));
    assert_eq!(
        call(&app, "POST", &review_path, &owner, wrong_review)
            .await
            .0,
        StatusCode::CONFLICT
    );
    let (status, body) = call(&app, "POST", &review_path, &owner, review).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "owner authorizes exact dataset: {body}"
    );
    assert_eq!(body["manifest_digest"], manifest_digest);

    for (split, source_id) in [("train", train), ("held_out", held)] {
        let (status, response) = call(
            &app,
            "GET",
            &format!("{path}/shards/{split}"),
            &owner,
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "export {split}: {response}");
        assert_eq!(response["dataset_digest"], digest);
        assert_eq!(response["digest"], proposed["manifest"][split]["digest"]);
        assert_eq!(
            response["digest"],
            canonical_input_digest(&response["content"])
        );
        let examples = response["content"]["examples"].as_array().unwrap();
        assert_eq!(examples.len(), 1);
        assert_eq!(examples[0]["curation_id"], source_id.to_string());
    }
    let foreign_path = path.replace(&company_id.to_string(), &other_company.to_string());
    assert_eq!(
        call(&app, "GET", &foreign_path, &foreign, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let reviewed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='training_dataset_reviewed' AND payload->>'dataset_digest'=$3",
    ).bind(company_id).bind(id).bind(digest).fetch_one(&pool).await.unwrap();
    assert_eq!(reviewed, 1);

    sqlx::query("UPDATE company_world_heads SET status='retired' WHERE company_id=$1 AND name=$2")
        .bind(company_id)
        .bind(rule)
        .execute(&pool)
        .await
        .unwrap();
    let (status, stale) = call(&app, "GET", &train_path, &owner, Value::Null).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "retired ontology blocks export: {stale}"
    );
    assert_eq!(stale["reason_code"], "training_ontology_unavailable");
}
