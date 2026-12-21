//! Episode-rooted curation through real HTTP admission and canonical persistence.
use super::*;

const GOLD_ONLY: &str = "SYNTHETIC_EXPECTED_OUTCOME_NOT_MODEL_PROMPT";

struct CurationFixture {
    f: Fixture,
    episode: Uuid,
    head: Value,
    task: Option<Uuid>,
}

impl CurationFixture {
    fn episode_path(&self) -> String {
        format!(
            "/api/company/companies/{}/decision-episodes/{}",
            self.f.company, self.episode
        )
    }
    fn curations_path(&self) -> String {
        format!("{}/curations", self.episode_path())
    }
    fn item_path(&self, id: &str) -> String {
        format!(
            "/api/company/companies/{}/decision-curations/{id}",
            self.f.company
        )
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        principal: Option<&str>,
        body: Value,
        idempotent: bool,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {BEARER}"))
            .header("content-type", "application/json");
        if let Some(principal) = principal {
            request = request.header(PRINCIPAL_TOKEN_HEADER, principal);
        }
        if idempotent {
            request = request.header("Idempotency-Key", Uuid::new_v4().to_string());
        }
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            self.f
                .app
                .clone()
                .oneshot(request.body(Body::from(body.to_string())).unwrap()),
        )
        .await
        .expect("curation HTTP operation must finish")
        .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"error":String::from_utf8_lossy(&bytes)}));
        (status, body)
    }

    async fn command(&mut self, command: &str, body: Value, principal: &str) {
        let (status, response) = self
            .call(
                "POST",
                &format!("{}/commands", self.episode_path()),
                Some(principal),
                json!({"command":{"command":command,"body":body}}),
                true,
            )
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "source episode {command} HTTP {status}: {response}"
        );
        self.head = response["episode"]["head"].clone();
    }

    async fn new(mature: bool) -> Self {
        Self::with_task(mature, false).await
    }
    async fn with_task(mature: bool, anchored: bool) -> Self {
        let f = Fixture::new().await;
        let task = if anchored {
            Some(sqlx::query_scalar("INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Synthetic curation anchor','open',1) RETURNING id")
            .bind(f.company).fetch_one(&f.admin).await.unwrap())
        } else {
            None
        };
        let episode = Uuid::new_v4();
        let mut c = Self {
            f,
            episode,
            head: Value::Null,
            task,
        };
        let now = Utc::now();
        let open = json!({"decision_key":format!("synthetic-curation-{episode}"),"open":{
            "episode_id":episode,"company_id":c.f.company,"task_id":task,"goal_id":null,
            "dri_ref":"owner","opened_by":"owner","question":"How should a synthetic request be triaged?",
            "objective":"Choose a fixture queue using explicit synthetic constraints.",
            "expected_outcomes":[{"metric":"resolved_count","direction":"at_least",
                "target":{"canonical_value":"1","unit":"cases","currency":null},"evaluation_note":"Independent synthetic operator observation."}],
            "alternatives":[{"key":"keep","label":"Keep the synthetic request"},{"key":"defer","label":"Defer the synthetic request"}],
            "context_digest":format!("sha256:{}","a".repeat(64)),"policy_version":"synthetic.policy.v1",
            "policy_digest":format!("sha256:{}","b".repeat(64)),
            "outcome_horizon_at":(now-Duration::days(2)).to_rfc3339(),"opened_at":(now-Duration::days(3)).to_rfc3339()}});
        let path = format!("/api/company/companies/{}/decision-episodes", c.f.company);
        let worker = c.f.worker.clone();
        let (status, response) = c.call("POST", &path, Some(&worker), open, true).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "source episode HTTP {status}: {response}"
        );
        c.head = response["episode"]["head"].clone();
        c.command("record_recommendation",json!({"option_key":"keep","rationale":"A synthetic constraint supports the fixture choice.",
            "confidence":0.9,"evidence_refs":["fixture://synthetic-constraint"],
            "recommended_at":(now-Duration::days(3)+Duration::minutes(1)).to_rfc3339()}),&worker).await;
        if mature {
            let reviewer = c.f.reviewer.clone();
            let actor:String=sqlx::query_scalar("SELECT principal FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2")
                .bind(c.f.company).bind(hash_principal_token(&reviewer)).fetch_one(&c.f.admin).await.unwrap();
            c.command("record_human_intervention",json!({"kind":"confirm","selected_option_key":"keep","actor_ref":actor,
                "rationale":"Confirm the choice under a stated synthetic constraint.","reason_codes":["missing_context"],
                "missing_context":[{"key":"synthetic_constraint","detail":"Only the explicitly identified fixture scope applies.","evidence_ref":"fixture://synthetic-constraint"}],
                "evidence_refs":["fixture://synthetic-constraint"],"intervened_at":(now-Duration::days(3)+Duration::minutes(2)).to_rfc3339()}),&reviewer).await;
            c.command("resolve",json!({"option_key":"keep","mode":"human","decided_by":actor,
                "authority_ref":"fixture://authenticated-human-approval","decided_at":(now-Duration::days(3)+Duration::minutes(3)).to_rfc3339()}),&reviewer).await;
            c.observe_outcome().await;
        }
        assert!(c.head["sequence"]
            .as_i64()
            .is_some_and(|sequence| sequence > 0));
        assert!(c.head["event_hash"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        c
    }

    async fn observe_outcome(&mut self) {
        let worker = self.f.worker.clone();
        self.command("observe_outcome",json!({"observation_id":Uuid::new_v4(),"status":"mature",
            "summary":"The synthetic request was resolved according to the stated fixture constraint.",
            "measures":[{"metric":"resolved_count","value":{"state":"known","canonical_value":"1","unit":"cases","currency":null,"provenance":"operator_supplied"}}],
            "comparison":{"kind":"not_established"},"evidence_refs":["fixture://synthetic-outcome"],
            "observed_at":(Utc::now()-Duration::days(1)).to_rfc3339(),"as_of":(Utc::now()-Duration::days(1)+Duration::seconds(1)).to_rfc3339()}),&worker).await;
    }

    fn request(&self, payload: Value) -> Value {
        json!({"expected_head_sequence":self.head["sequence"],"expected_head_hash":self.head["event_hash"],
            "rationale":"Curate explicitly scoped synthetic decision evidence.","curation":payload})
    }

    async fn create(&self, payload: Value, principal: &str) -> Value {
        let kind = payload["kind"].clone();
        let (status, body) = self
            .call(
                "POST",
                &self.curations_path(),
                Some(principal),
                self.request(payload),
                false,
            )
            .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "curation create HTTP {status}: {body}"
        );
        let row = body["curation"].clone();
        let id = row["id"].as_str().unwrap();
        Uuid::parse_str(id).unwrap();
        assert_eq!(row["curation_id"], id);
        assert_eq!(row["kind"], kind);
        assert_eq!(row["context_only"], kind == "exception_context");
        assert_eq!(row["do_not_generalize"], kind == "exception_context");
        assert!(row["content_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        assert_eq!(row["source_pin"]["episode_id"], json!(self.episode));
        assert_eq!(row["source_pin"]["sequence"], self.head["sequence"]);
        assert_eq!(row["source_pin"]["event_hash"], self.head["event_hash"]);
        let (status, read) = self
            .call(
                "GET",
                &self.item_path(id),
                Some(&self.f.worker),
                Value::Null,
                false,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "curation GET {status}: {read}");
        assert_eq!(
            read["curation"], row,
            "canonical curation must be durably readable"
        );
        row
    }

    async fn review(&self, row: &Value, decision: &str, principal: &str) -> (StatusCode, Value) {
        self.call("POST",&format!("{}/review",self.item_path(row["id"].as_str().unwrap())),Some(principal),
            json!({"expected_curation_digest":row["content_digest"],"decision":decision,"note":"Human reviews this exact synthetic curation artifact."}),false).await
    }

    async fn promote(&self, row: &Value, principal: &str) -> (StatusCode, Value) {
        self.call(
            "POST",
            &format!("{}/promote", self.item_path(row["id"].as_str().unwrap())),
            Some(principal),
            json!({"expected_curation_digest":row["content_digest"]}),
            false,
        )
        .await
    }

    async fn episode_snapshot(&self) -> Value {
        let (status, body) = self
            .call(
                "GET",
                &self.episode_path(),
                Some(&self.f.worker),
                Value::Null,
                false,
            )
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "source episode GET {status}: {body}"
        );
        body["episode"]["snapshot"].clone()
    }

    async fn capture_eval_pack(&self) -> PathBuf {
        let path = format!("/api/company/companies/{}/eval-pack", self.f.company);
        let request = Request::builder()
            .uri(path)
            .header("authorization", format!("Bearer {BEARER}"))
            .header(PRINCIPAL_TOKEN_HEADER, &self.f.worker)
            .body(Body::empty())
            .unwrap();
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            self.f.app.clone().oneshot(request),
        )
        .await
        .expect("canonical eval-pack GET must finish")
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let base = std::env::var_os("HSM_GOVERNED_ANALYTICS_TEST_ARTIFACT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/private/tmp"));
        let directory = base.join(format!("synthetic-curation-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let target = directory.join("canonical-eval-pack.yaml");
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&target)
            .unwrap();
        file.write_all(&bytes).unwrap();
        target
    }

    async fn side_effects(&self) -> Value {
        sqlx::query_scalar("SELECT jsonb_build_object('memory',(SELECT count(*) FROM company_memory_entries WHERE company_id=$1),'skills',(SELECT count(*) FROM company_skills WHERE company_id=$1),'rules',(SELECT count(*) FROM policy_rules WHERE company_id=$1),'runtime_policies',(SELECT count(*) FROM runtime_policy_versions WHERE company_id=$1))")
            .bind(self.f.company).fetch_one(&self.f.admin).await.unwrap()
    }

    async fn refusals(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=ANY($1) AND action LIKE '%refused'")
            .bind(vec![self.f.company,self.f.foreign_company]).fetch_one(&self.f.admin).await.unwrap()
    }

    async fn assert_refusal(&self, before: i64, code: Option<&str>, context: &str) {
        let after = self.refusals().await;
        assert!(
            after > before,
            "{context}: missing refusal receipt (before={before},after={after})"
        );
        if let Some(code) = code {
            let payload:Value=sqlx::query_scalar("SELECT payload FROM governance_events WHERE company_id=ANY($1) AND action LIKE '%refused' ORDER BY created_at DESC,id DESC LIMIT 1")
                .bind(vec![self.f.company,self.f.foreign_company]).fetch_one(&self.f.admin).await.unwrap();
            let found = [
                "/code",
                "/reason_code",
                "/error",
                "/detail/code",
                "/detail/reason_code",
            ]
            .into_iter()
            .filter_map(|pointer| payload.pointer(pointer).and_then(Value::as_str))
            .any(|value| value == code);
            assert!(
                found,
                "{context}: reason code {code} must be receipted: {payload}"
            );
        }
    }
}

fn exception() -> Value {
    json!({"kind":"exception_context","summary":"One synthetic exception stays explicitly scoped context.",
        "conditions":["Only for the explicitly identified synthetic fixture"],
        "missing_context":[{"key":"synthetic_constraint","detail":"An isolated fixture condition does not establish a general rule.","evidence_ref":"fixture://synthetic-constraint"}],
        "evidence_refs":["fixture://synthetic-constraint"]})
}
fn reusable(label: &str) -> Value {
    json!({"kind":"reusable_decision","summary":"A synthetic decision becomes a reusable, executable evaluation case.",
        "evidence_refs":["fixture://synthetic-outcome"],"eval_case":{"label":label,"persona":"owner",
            "prompt":"Explain the synthetic triage choice with cited constraints.",
            "conditions":["Only for the explicitly identified synthetic fixture"],"expected_outcome":GOLD_ONLY,
            "expected_tools":["company_analytics_contract_get"],"scorer":"composite",
            "kpis":{"answer_keywords":["synthetic constraint"],"min_answer_length":16},"threshold":0.75,"weight":1.5}})
}
fn system_change() -> Value {
    json!({"kind":"system_change","target_policy_ref":"policy://synthetic/triage",
        "hypothesis":"Explicit synthetic constraints should improve a fixture decision.",
        "change_summary":"Propose a bounded synthetic policy change for later governed evaluation.",
        "conditions":["Only for the explicitly identified synthetic fixture"],"evidence_refs":["fixture://synthetic-outcome"]})
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_exception_preserves_context_without_rules_memory_or_learning() {
    let c = CurationFixture::new(false).await;
    let before = c.side_effects().await;
    let payload = exception();
    let row = c.create(payload.clone(), &c.f.worker).await;
    assert_eq!(row["status"], "context_only");
    assert_eq!(row["context_only"], true);
    assert_eq!(row["do_not_generalize"], true);
    assert_eq!(row["automatic_injection"], false);
    assert_eq!(row["has_activation_authority"], false);
    assert_eq!(row["document"]["curation"], payload);
    assert!(row["eval_case_id"].is_null() && row["review"].is_null() && row["promotion"].is_null());
    assert_eq!(c.side_effects().await, before);
    let snapshot = c.episode_snapshot().await;
    assert!(snapshot["learning_proposals"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(snapshot["has_execution_authority"], false);
    let (status, list) = c
        .call(
            "GET",
            &c.curations_path(),
            Some(&c.f.worker),
            Value::Null,
            false,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(list["curations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["id"] == row["id"]));
    println!(
        "\nHSM_CURATION_HTTP_CASE {}",
        json!({"fixture_kind":"synthetic","kind":row["kind"],
        "curation_id":row["id"],"content_digest":row["content_digest"],"status":row["status"],"automatic_injection":false})
    );
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_reusable_decision_creates_canonical_eval_case_and_real_yaml() {
    let c = CurationFixture::new(true).await;
    let before = c.side_effects().await;
    let label = format!("synthetic-curated-{}", Uuid::new_v4().simple());
    let payload = reusable(&label);
    let row = c.create(payload, &c.f.worker).await;
    assert_eq!(row["status"], "eval_case_created");
    let eval_id = Uuid::parse_str(row["eval_case_id"].as_str().unwrap()).unwrap();
    let task: Value = sqlx::query_scalar(
        "SELECT to_jsonb(p) FROM company_eval_packs p WHERE company_id=$1 AND id=$2",
    )
    .bind(c.f.company)
    .bind(eval_id)
    .fetch_one(&c.f.admin)
    .await
    .unwrap();
    assert_eq!(task["enabled"], true);
    assert_eq!(task["label"], label);
    assert_eq!(task["persona"], "owner");
    assert_eq!(task["scorer"], "composite");
    assert_eq!(task["threshold"], 0.75);
    assert_eq!(task["weight"], 1.5);
    let prompt = task["prompt"].as_str().unwrap();
    assert!(prompt.contains("Only for the explicitly identified synthetic fixture"));
    assert!(prompt.contains("Explain the synthetic triage choice"));
    assert!(!prompt.contains(GOLD_ONLY));
    assert_eq!(task["kpis"]["judge_expected"], GOLD_ONLY);
    assert_eq!(
        task["kpis"]["tool_sequence_contains"],
        json!(["company_analytics_contract_get"])
    );
    assert_eq!(
        task["kpis"]["answer_keywords"],
        json!(["synthetic constraint"])
    );
    let path = format!("/api/company/companies/{}/eval-pack/tasks", c.f.company);
    let (status, tasks) = c
        .call("GET", &path, Some(&c.f.worker), Value::Null, false)
        .await;
    assert_eq!(status, StatusCode::OK, "{tasks}");
    let public = tasks["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == json!(eval_id))
        .unwrap();
    assert_eq!(public["prompt"], task["prompt"]);
    assert_eq!(public["kpis"], task["kpis"]);
    let yaml = c.capture_eval_pack().await;
    let exported = std::fs::read_to_string(&yaml).unwrap();
    assert!(exported.contains(&label) && exported.contains("tool_sequence_contains"));
    assert_eq!(c.side_effects().await, before);
    assert!(c.episode_snapshot().await["learning_proposals"]
        .as_array()
        .unwrap()
        .is_empty());
    println!(
        "\nHSM_CURATION_HTTP_CASE {}",
        json!({"fixture_kind":"synthetic","kind":row["kind"],
        "curation_id":row["id"],"content_digest":row["content_digest"],"eval_case_id":eval_id,
        "status":row["status"],"canonical_eval_pack_yaml":yaml})
    );
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_system_change_requires_review_then_only_proposes_canonical_learning() {
    let c = CurationFixture::new(true).await;
    let effects = c.side_effects().await;
    let row = c.create(system_change(), &c.f.worker).await;
    assert_eq!(row["status"], "proposed");
    assert!(row["eval_case_id"].is_null());
    let before = c.refusals().await;
    let (status, body) = c.promote(&row, &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "decision_curation_not_approved");
    c.assert_refusal(
        before,
        Some("decision_curation_not_approved"),
        "unreviewed handoff",
    )
    .await;
    let (status, reviewed) = c.review(&row, "approve", &c.f.reviewer).await;
    assert_eq!(status, StatusCode::OK, "{reviewed}");
    assert_eq!(reviewed["curation"]["status"], "approved");
    assert!(c.episode_snapshot().await["learning_proposals"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        c.side_effects().await,
        effects,
        "human review alone must remain inert"
    );
    let (status, promoted) = c.promote(&row, &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CREATED, "{promoted}");
    assert_eq!(promoted["curation"]["status"], "promoted");
    let learning = &promoted["curation"]["promotion"]["learning_proposal_id"];
    Uuid::parse_str(learning.as_str().unwrap()).unwrap();
    let snapshot = c.episode_snapshot().await;
    let proposals = snapshot["learning_proposals"].as_array().unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0]["proposal_id"], *learning);
    assert_eq!(proposals[0]["activation_status"], "proposed");
    assert_eq!(
        proposals[0]["target_policy_ref"],
        "policy://synthetic/triage"
    );
    assert_eq!(snapshot["has_execution_authority"], false);
    assert_eq!(c.side_effects().await, effects);
    let before = c.refusals().await;
    let (status, body) = c.promote(&row, &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "decision_curation_already_promoted");
    c.assert_refusal(
        before,
        Some("decision_curation_already_promoted"),
        "repeated handoff",
    )
    .await;
    assert_eq!(
        c.episode_snapshot().await["learning_proposals"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    println!(
        "\nHSM_CURATION_HTTP_CASE {}",
        json!({"fixture_kind":"synthetic","kind":row["kind"],
        "curation_id":row["id"],"content_digest":row["content_digest"],"status":"promoted",
        "learning_proposal_id":learning,"activation_status":"proposed","has_execution_authority":false})
    );
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_auth_tenant_and_task_anchored_refusals_are_durable() {
    let c = CurationFixture::new(true).await;
    let before = c.refusals().await;
    let (status, body) = c
        .call(
            "POST",
            &c.curations_path(),
            None,
            c.request(system_change()),
            false,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    c.assert_refusal(before, None, "missing curator principal")
        .await;
    let foreign = CurationFixture::new(true).await;
    let foreign_row = foreign.create(exception(), &foreign.f.worker).await;
    let before = c.refusals().await;
    let (status, body) = c
        .call(
            "GET",
            &c.item_path(foreign_row["id"].as_str().unwrap()),
            Some(&c.f.worker),
            Value::Null,
            false,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    c.assert_refusal(
        before,
        Some("decision_curation_not_found"),
        "cross-tenant curation identity",
    )
    .await;
    let path = format!(
        "/api/company/companies/{}/decision-episodes/{}/curations",
        c.f.company, foreign.episode
    );
    let before = c.refusals().await;
    let (status, body) = c
        .call(
            "POST",
            &path,
            Some(&c.f.worker),
            c.request(system_change()),
            false,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    c.assert_refusal(
        before,
        Some("source_episode_not_found"),
        "cross-tenant source episode",
    )
    .await;
    let mut invalid = c.request(system_change());
    invalid["company_id"] = json!(c.f.foreign_company);
    let before = c.refusals().await;
    let (status, body) = c
        .call(
            "POST",
            &c.curations_path(),
            Some(&c.f.worker),
            invalid,
            false,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    c.assert_refusal(
        before,
        Some("invalid_decision_curation_request"),
        "caller authority override",
    )
    .await;
    let anchored = CurationFixture::with_task(true, true).await;
    for malformed in [false, true] {
        let task = anchored.task.unwrap();
        let before:i64=sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'")
            .bind(anchored.f.company).bind(task).fetch_one(&anchored.f.admin).await.unwrap();
        let mut request = anchored.request(system_change());
        if malformed {
            request["unknown_authority"] = json!(true);
        }
        let principal = if malformed {
            Some(anchored.f.worker.as_str())
        } else {
            None
        };
        let (status, body) = anchored
            .call(
                "POST",
                &anchored.curations_path(),
                principal,
                request,
                false,
            )
            .await;
        assert_eq!(
            status,
            if malformed {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::UNAUTHORIZED
            },
            "{body}"
        );
        let rows:Vec<Value>=sqlx::query_scalar("SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' ORDER BY seq")
            .bind(anchored.f.company).bind(task).fetch_all(&anchored.f.admin).await.unwrap();
        assert!(
            rows.len() as i64 > before,
            "task-anchored refusal must append to its actual task ledger"
        );
        let receipt = rows.last().unwrap();
        assert_eq!(receipt["http_status"], status.as_u16());
        assert_eq!(
            receipt["execution_intent"]["operation"],
            "decision_curation"
        );
        if malformed {
            assert_eq!(
                receipt["detail"]["code"],
                "invalid_decision_curation_request"
            );
        }
    }
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_generalization_requires_mature_resolution_and_exact_source_head() {
    let c = CurationFixture::new(false).await;
    for payload in [reusable("synthetic-unmatured-case"), system_change()] {
        let before = c.refusals().await;
        let (status, body) = c
            .call(
                "POST",
                &c.curations_path(),
                Some(&c.f.worker),
                c.request(payload),
                false,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "decision_curation_mature_resolution_required");
        c.assert_refusal(
            before,
            Some("decision_curation_mature_resolution_required"),
            "unmatured decision generalization",
        )
        .await;
    }
    let mature = CurationFixture::new(true).await;
    for field in ["expected_head_sequence", "expected_head_hash"] {
        let mut request = mature.request(system_change());
        if field == "expected_head_sequence" {
            request[field] = json!(mature.head["sequence"].as_i64().unwrap() - 1);
        } else {
            request[field] = json!(format!("sha256:{}", "0".repeat(64)));
        }
        let before = mature.refusals().await;
        let (status, body) = mature
            .call(
                "POST",
                &mature.curations_path(),
                Some(&mature.f.worker),
                request,
                false,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{field}: {body}");
        mature
            .assert_refusal(before, Some("decision_curation_source_changed"), field)
            .await;
    }
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_eval_packs WHERE company_id=$1")
            .bind(c.f.company)
            .fetch_one(&c.f.admin)
            .await
            .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_review_requires_exact_digest_and_a_distinct_authenticated_human() {
    let c = CurationFixture::new(true).await;
    let row = c.create(system_change(), &c.f.worker).await;
    let before = c.refusals().await;
    let (status, body) = c.review(&row, "approve", &c.f.worker).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    c.assert_refusal(
        before,
        Some("approval_human_membership_required"),
        "agent cannot review",
    )
    .await;
    let mut wrong = row.clone();
    wrong["content_digest"] = json!(format!("sha256:{}", "0".repeat(64)));
    let before = c.refusals().await;
    let (status, body) = c.review(&wrong, "approve", &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    c.assert_refusal(
        before,
        Some("decision_curation_digest_mismatch"),
        "wrong review digest",
    )
    .await;
    let (status, approved) = c.review(&row, "approve", &c.f.reviewer).await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let before = c.refusals().await;
    let (status, body) = c.promote(&wrong, &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    c.assert_refusal(
        before,
        Some("decision_curation_digest_mismatch"),
        "wrong promotion digest",
    )
    .await;

    let human = CurationFixture::new(true).await;
    let row = human.create(system_change(), &human.f.reviewer).await;
    let before = human.refusals().await;
    let (status, body) = human.review(&row, "approve", &human.f.reviewer).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    human
        .assert_refusal(
            before,
            Some("decision_curation_self_review"),
            "human curator cannot self-review",
        )
        .await;
    let agent: Uuid = sqlx::query_scalar(
        "SELECT principal_id FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2",
    )
    .bind(human.f.company)
    .bind(hash_principal_token(&human.f.worker))
    .fetch_one(&human.f.admin)
    .await
    .unwrap();
    let second = super::fixture::seed_human(&human.f.admin, human.f.company, agent).await;
    let (status, body) = human.review(&row, "approve", &second).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(body["curation"]["review"]["reviewed_by"], row["curated_by"]);
    let (status, body) = human.promote(&row, &second).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_rejection_is_terminal_and_never_publishes_learning() {
    let c = CurationFixture::new(true).await;
    let effects = c.side_effects().await;
    let row = c.create(system_change(), &c.f.worker).await;
    let (status, rejected) = c.review(&row, "reject", &c.f.reviewer).await;
    assert_eq!(status, StatusCode::OK, "{rejected}");
    assert_eq!(rejected["curation"]["status"], "rejected");
    let before = c.refusals().await;
    let (status, body) = c.review(&row, "approve", &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    c.assert_refusal(
        before,
        Some("decision_curation_review_final"),
        "rejected review cannot revive",
    )
    .await;
    let before = c.refusals().await;
    let (status, body) = c.promote(&row, &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    c.assert_refusal(
        before,
        Some("decision_curation_not_approved"),
        "rejected curation cannot promote",
    )
    .await;
    assert!(c.episode_snapshot().await["learning_proposals"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(c.side_effects().await, effects);
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_promotion_rechecks_source_head_and_refuses_exception_handoff() {
    let mut c = CurationFixture::new(true).await;
    let effects = c.side_effects().await;
    let row = c.create(system_change(), &c.f.worker).await;
    let (status, body) = c.review(&row, "approve", &c.f.reviewer).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    c.observe_outcome().await;
    let before = c.refusals().await;
    let (status, body) = c.promote(&row, &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    c.assert_refusal(
        before,
        Some("decision_curation_source_changed"),
        "source changed after exact human review",
    )
    .await;
    let exception = c.create(exception(), &c.f.worker).await;
    let before = c.refusals().await;
    let (status, body) = c.promote(&exception, &c.f.reviewer).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    c.assert_refusal(
        before,
        Some("decision_curation_not_system_change"),
        "exception is not a system change",
    )
    .await;
    assert!(c.episode_snapshot().await["learning_proposals"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(c.side_effects().await, effects);
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn curation_ledger_enforces_roles_tenant_fks_immutability_and_company_erasure() {
    let c = CurationFixture::new(true).await;
    let foreign = CurationFixture::new(true).await;
    let own_eval = c
        .create(reusable("synthetic-ledger-own"), &c.f.worker)
        .await;
    let foreign_eval = foreign
        .create(reusable("synthetic-ledger-foreign"), &foreign.f.worker)
        .await;
    for fixture in [&c, &foreign] {
        let row = fixture.create(system_change(), &fixture.f.worker).await;
        let (status, body) = fixture.review(&row, "approve", &fixture.f.reviewer).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = fixture.promote(&row, &fixture.f.reviewer).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let tables = [
        "company_decision_curations",
        "company_decision_curation_reviews",
        "company_decision_curation_promotions",
    ];
    for table in tables {
        for (role, insert) in [
            ("hsm_company_runtime", true),
            ("hsm_company_readonly", false),
        ] {
            let privileges: (bool,bool,bool,bool) = sqlx::query_as("SELECT has_table_privilege($1,$2,'SELECT'),has_table_privilege($1,$2,'INSERT'),has_table_privilege($1,$2,'UPDATE'),has_table_privilege($1,$2,'DELETE')")
                .bind(role).bind(table).fetch_one(&c.f.admin).await.unwrap();
            assert_eq!(
                privileges,
                (true, insert, false, false),
                "{role} {table} capabilities"
            );
        }
        let mut tx = c.f.read_only.begin().await.unwrap();
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(c.f.company)
            .execute(&mut *tx)
            .await
            .unwrap();
        let own: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE company_id=$1"))
                .bind(c.f.company)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        let hidden: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE company_id=$1"))
                .bind(foreign.f.company)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        assert!(own > 0, "own readonly {table} records must be visible");
        assert_eq!(hidden, 0, "foreign readonly {table} records must be hidden");
        tx.commit().await.unwrap();
        let foreign_count: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE company_id=$1"))
                .bind(foreign.f.company)
                .fetch_one(&c.f.admin)
                .await
                .unwrap();
        assert!(foreign_count > 0, "{table} isolation must be nonvacuous");
        for statement in [
            format!("UPDATE {table} SET id=id WHERE company_id=$1"),
            format!("DELETE FROM {table} WHERE company_id=$1"),
        ] {
            let error = sqlx::query(&statement)
                .bind(c.f.company)
                .execute(&c.f.admin)
                .await
                .unwrap_err();
            assert_eq!(
                error.as_database_error().and_then(|e| e.code()).as_deref(),
                Some("55000"),
                "{table} append-only guard: {error}"
            );
        }
    }
    let own_id = Uuid::parse_str(own_eval["id"].as_str().unwrap()).unwrap();
    let foreign_eval_id = Uuid::parse_str(foreign_eval["eval_case_id"].as_str().unwrap()).unwrap();
    for (episode, eval_case) in [
        (
            foreign.episode,
            Uuid::parse_str(own_eval["eval_case_id"].as_str().unwrap()).unwrap(),
        ),
        (c.episode, foreign_eval_id),
    ] {
        let error=sqlx::query("INSERT INTO company_decision_curations(company_id,episode_id,source_head_sequence,source_head_hash,kind,document,content_digest,curated_by,curator_membership_id,curator_human_identity_id,governance,eval_case_id) SELECT company_id,$3,source_head_sequence,source_head_hash,kind,document,content_digest,curated_by,curator_membership_id,curator_human_identity_id,governance,$4 FROM company_decision_curations WHERE company_id=$1 AND id=$2")
            .bind(c.f.company).bind(own_id).bind(episode).bind(eval_case).execute(&c.f.admin).await.unwrap_err();
        assert_eq!(
            error.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23503"),
            "cross-company source/eval FK: {error}"
        );
    }
    let slug: String = sqlx::query_scalar("SELECT slug FROM companies WHERE id=$1")
        .bind(c.f.company)
        .fetch_one(&c.f.admin)
        .await
        .unwrap();
    let path = format!("/api/company/companies/{}?confirm_slug={slug}", c.f.company);
    let (status, body) = c
        .call("DELETE", &path, Some(&c.f.reviewer), Value::Null, false)
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "actual company erasure with canonical episode and curation history: {body}"
    );
    for table in tables {
        let own: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE company_id=$1"))
                .bind(c.f.company)
                .fetch_one(&c.f.admin)
                .await
                .unwrap();
        let other: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE company_id=$1"))
                .bind(foreign.f.company)
                .fetch_one(&c.f.admin)
                .await
                .unwrap();
        assert_eq!(own, 0, "{table} must cascade with actual company erasure");
        assert!(other > 0, "erasure must preserve another company's {table}");
    }
}
