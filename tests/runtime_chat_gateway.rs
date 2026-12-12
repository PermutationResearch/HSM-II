//! Live public-seam proof that Company Runtime chat completions
//! (`/runtime/v1/chat/completions`, the Console chat path) execute under the
//! company LLM gateway: the kill switch refuses the turn before any provider
//! is reached, and an admitted turn leaves a settled governed run plus its
//! `llm_gateway_events` receipt.

use axum::{routing::post, Json, Router};
use hyper_stigmergy::{
    company_os::work_package_governance::{
        hash_principal_token, PRINCIPAL_TOKEN_HEADER, SCOPE_TASKS, SCOPE_TOOLS,
    },
    console::{console_router, ConsoleState},
};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle};
use uuid::Uuid;

const MODEL: &str = "ollama/runtime-chat-gateway-proof";
const QUALIFIED_MODEL: &str = "Qwen/runtime-chat-gateway-proof";
const REPLY: &str = "Gateway-governed reply.";
const TRANSPORT_BEARER: &str = "runtime-chat-gateway-transport-bearer";
/// Must match `prompt_receipts::RUNTIME_CHAT_EXTERNAL_SYSTEM`.
const RUNTIME_CHAT_EXTERNAL_SYSTEM: &str = "runtime-chat";

struct EnvRestore(Vec<(String, Option<OsString>)>);

impl EnvRestore {
    fn capture(names: &[&str]) -> Self {
        Self(
            names
                .iter()
                .map(|name| ((*name).to_owned(), std::env::var_os(name)))
                .collect(),
        )
    }

    fn set(&self, name: &str, value: impl AsRef<OsStr>) {
        std::env::set_var(name, value);
    }

    fn remove(&self, name: &str) {
        std::env::remove_var(name);
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (name, value) in self.0.drain(..) {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn serve(router: Router) -> (String, AbortOnDrop) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind route fixture");
    let base_url = format!("http://{}", listener.local_addr().expect("fixture address"));
    let task = tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve route fixture");
    });
    (base_url, AbortOnDrop(task))
}

async fn seed_owner_authority(pool: &PgPool, company_id: Uuid) -> String {
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed owner agent");
    sqlx::query("SELECT company_work_package_policy_bootstrap($1,$2)")
        .bind(company_id)
        .bind(owner_id)
        .execute(pool)
        .await
        .expect("bootstrap principal-required policy");
    sqlx::query("SELECT company_delegation_bootstrap_seed($1,$2,$3,$4::text[],$5)")
        .bind(company_id)
        .bind("owner")
        .bind(owner_id)
        .bind(vec![SCOPE_TOOLS, SCOPE_TASKS])
        .bind(SqlxJson(json!({"created_by":"runtime_chat_gateway_test"})))
        .execute(pool)
        .await
        .expect("seed owner tool/task scopes");
    let token = format!("hsmp_runtime_chat_gateway_{}", Uuid::new_v4().simple());
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
           (company_id,principal,token_hash,created_by,principal_kind,principal_id)
           VALUES($1,'owner',$2,'route-test','company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(&token))
    .bind(owner_id)
    .execute(pool)
    .await
    .expect("seed owner token");
    token
}

/// One company with an adopted Ollama model whose daemon is a local mock, and
/// the console router serving the Company Runtime route in front of it.
struct Fixture {
    binding: Value,
    company_id: Uuid,
    owner_token: String,
    company_base: String,
    provider_hits: Arc<AtomicUsize>,
    _env: EnvRestore,
    _provider_server: AbortOnDrop,
    _company_server: AbortOnDrop,
}

async fn fixture(pool: &PgPool) -> Fixture {
    let env = EnvRestore::capture(&[
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_PRINCIPAL_TOKEN",
        "HSM_COMPANY_API_ALLOW_NO_AUTH",
        "HSM_COMPANY_API_BASE",
        "HSM_COMPANY_CREDENTIALS_KEY",
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "HSM_LLM_PROVIDER_ORDER",
        "HSM_VLLM_BASE_URL",
        "HSM_SGLANG_BASE_URL",
        "HSM_VLLM_API_KEY",
        "HSM_SGLANG_API_KEY",
        "OLLAMA_URL",
        "OPENROUTER_API_KEY",
        "OPENROUTER_BASE_URL",
        "OPENROUTER_API_BASE",
    ]);
    env.set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
    );
    env.set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "runtime-chat-gateway-test",
    );
    env.remove("HSM_COMPANY_API_ALLOW_NO_AUTH");
    env.set("HSM_LLM_PROVIDER_ORDER", "ollama,vllm,sglang,openrouter");
    env.set("OPENROUTER_API_KEY", "fixture-openrouter");
    env.remove("OPENROUTER_BASE_URL");
    env.remove("OPENROUTER_API_BASE");

    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Runtime chat gateway proof') RETURNING id",
    )
    .bind(format!("runtime-chat-gateway-{}", Uuid::new_v4().simple()))
    .fetch_one(pool)
    .await
    .expect("create company");
    let owner_token = seed_owner_authority(pool, company_id).await;
    env.set("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
    env.set("HSM_COMPANY_PRINCIPAL_TOKEN", &owner_token);

    // `LlmClient` drives the native Ollama transport (`/api/chat`) for an
    // `ollama/*` binding; the reported model must equal the bound one.
    let provider_hits = Arc::new(AtomicUsize::new(0));
    let route_hits = Arc::clone(&provider_hits);
    let provider = Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            assert_eq!(body["model"], MODEL);
            route_hits.fetch_add(1, Ordering::SeqCst);
            async move {
                Json(json!({
                    "model": MODEL,
                    "message": { "role": "assistant", "content": REPLY },
                    "done": true,
                }))
            }
        }),
    );
    let mut provider = provider;
    for lane in ["vllm", "sglang", "openrouter"] {
        let hits = provider_hits.clone();
        provider = provider.route(
            &format!("/{lane}/v1/chat/completions"),
            post(move |headers: axum::http::HeaderMap, Json(body): Json<Value>| {
                hits.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(body["model"], QUALIFIED_MODEL);
                    assert!(headers["authorization"] == format!("Bearer fixture-{lane}"));
                    Json(json!({
                        "model": QUALIFIED_MODEL,
                        "choices": [{"message": {"role": "assistant", "content": lane}}],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}
                    }))
                }
            }),
        );
    }
    let (provider_base, provider_server) = serve(provider).await;
    env.set("OLLAMA_URL", &provider_base);
    env.set(
        "OPENROUTER_API_BASE",
        format!("{provider_base}/openrouter/v1"),
    );
    for lane in ["vllm", "sglang"] {
        let prefix = format!("HSM_{}", lane.to_ascii_uppercase());
        env.set(
            &format!("{prefix}_BASE_URL"),
            format!("{provider_base}/{lane}"),
        );
        env.set(&format!("{prefix}_API_KEY"), format!("fixture-{lane}"));
    }

    let state = ConsoleState::new(
        PathBuf::from("/tmp/hsm-runtime-chat-gateway-proof"),
        Some(pool.clone()),
    );
    let (company_base, company_server) = serve(console_router(state)).await;
    env.set("HSM_COMPANY_API_BASE", &company_base);

    let mut fixture = Fixture {
        binding: Value::Null,
        company_id,
        owner_token,
        company_base,
        provider_hits,
        _env: env,
        _provider_server: provider_server,
        _company_server: company_server,
    };
    fixture.adopt(MODEL, "ollama").await;
    fixture
}

impl Fixture {
    async fn adopt(&mut self, model: &str, expected_provider: &str) {
        let adopted = self
            .request(reqwest::Method::POST, "models/adopt")
            .json(&json!({"model_id": model, "force": true}))
            .send()
            .await
            .unwrap();
        let status = adopted.status();
        let body: Value = adopted.json().await.unwrap();
        assert!(status.is_success(), "adoption failed {status}: {body}");
        assert_eq!(body["host_model_binding"]["provider"], expected_provider);
        let current = self
            .active()
            .await
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(body["host_model_binding"], current["host_model_binding"]);
        self.binding = current["host_model_binding"].clone();
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        reqwest::Client::new()
            .request(
                method,
                format!(
                    "{}/api/company/companies/{}/{path}",
                    self.company_base, self.company_id
                ),
            )
            .bearer_auth(TRANSPORT_BEARER)
            .header(PRINCIPAL_TOKEN_HEADER, &self.owner_token)
    }

    async fn active(&self) -> reqwest::Response {
        self.request(reqwest::Method::GET, "models/active")
            .send()
            .await
            .unwrap()
    }
}

async fn post_runtime_chat(fixture: &Fixture) -> (reqwest::StatusCode, Value) {
    let response = fixture
        .request(reqwest::Method::POST, "runtime/v1/chat/completions")
        .json(&json!({
            "model": fixture.binding["effective_model"],
            "messages": [{ "role": "user", "content": "Is this turn governed?" }],
            "host_model_binding": fixture.binding,
            "stream": false,
        }))
        .send()
        .await
        .expect("call Company Runtime chat route");
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .expect("Company Runtime JSON response");
    (status, body)
}

async fn latest_runtime_chat_run(pool: &PgPool, company_id: Uuid) -> (Uuid, String, bool, Value) {
    let (run_id, status, finished, meta): (Uuid, String, bool, SqlxJson<Value>) = sqlx::query_as(
        r#"SELECT id,status,finished_at IS NOT NULL,meta
           FROM agent_runs
           WHERE company_id=$1 AND external_system=$2
           ORDER BY started_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(RUNTIME_CHAT_EXTERNAL_SYSTEM)
    .fetch_one(pool)
    .await
    .expect("load Company Runtime chat run receipt");
    (run_id, status, finished, meta.0)
}

// These live HTTP fixtures own process-wide provider configuration.
static ENVIRONMENT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[sqlx::test(migrations = "./migrations")]
async fn qualified_model_follows_adoption_across_private_servers(pool: PgPool) {
    let _guard = ENVIRONMENT.lock().await;
    let mut fixture = fixture(&pool).await;
    for (index, lane) in ["openrouter", "vllm", "sglang"].into_iter().enumerate() {
        if index > 0 {
            fixture._env.set("HSM_LLM_PROVIDER_ORDER", lane);
            assert_eq!(
                fixture.active().await.status(),
                reqwest::StatusCode::CONFLICT
            );
        }
        fixture.adopt(QUALIFIED_MODEL, lane).await;
        let (status, body) = post_runtime_chat(&fixture).await;
        assert!(status.is_success(), "{lane} refused: {body}");
        assert_eq!(body["choices"][0]["message"]["content"], lane);
        assert_eq!(fixture.provider_hits.load(Ordering::SeqCst), index + 1);
        let (_, status, finished, meta) = latest_runtime_chat_run(&pool, fixture.company_id).await;
        assert_eq!(status, "success");
        assert!(finished);
        assert_eq!(meta["provider"], lane);
        assert_eq!(meta["effective_model"], QUALIFIED_MODEL);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn runtime_chat_completion_is_refused_by_the_company_kill_switch(pool: PgPool) {
    let _guard = ENVIRONMENT.lock().await;
    let fixture = fixture(&pool).await;
    sqlx::query(
        r#"INSERT INTO company_llm_gateway_policy(company_id,llm_kill_switch)
           VALUES($1,true)
           ON CONFLICT (company_id) DO UPDATE SET llm_kill_switch=true"#,
    )
    .bind(fixture.company_id)
    .execute(&pool)
    .await
    .expect("enable company kill switch");

    let (status, body) = post_runtime_chat(&fixture).await;
    assert_eq!(
        status,
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "kill switch must refuse the Company Runtime turn: {body}"
    );
    assert_eq!(body["error"], "llm_gateway_refused");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("kill switch")),
        "refusal must name the kill switch: {body}"
    );
    assert_eq!(
        fixture.provider_hits.load(Ordering::SeqCst),
        0,
        "a refused turn must never reach the provider"
    );

    let (run_id, run_status, finished, _meta) =
        latest_runtime_chat_run(&pool, fixture.company_id).await;
    assert_eq!(body["run_id"], run_id.to_string());
    assert_eq!(run_status, "error");
    assert!(finished, "refused run must be settled, not left live");
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM llm_gateway_events WHERE company_id=$1")
            .bind(fixture.company_id)
            .fetch_one(&pool)
            .await
            .expect("count gateway events");
    assert_eq!(events, 0, "a refused turn records no completion receipt");
}

#[sqlx::test(migrations = "./migrations")]
async fn runtime_chat_completion_records_gateway_evidence_for_the_company(pool: PgPool) {
    let _guard = ENVIRONMENT.lock().await;
    let fixture = fixture(&pool).await;

    let (status, body) = post_runtime_chat(&fixture).await;
    assert!(
        status.is_success(),
        "Company Runtime chat failed with {status}: {body}"
    );
    assert_eq!(body["choices"][0]["message"]["content"], REPLY);
    assert_eq!(fixture.provider_hits.load(Ordering::SeqCst), 1);

    let (run_id, run_status, finished, meta) =
        latest_runtime_chat_run(&pool, fixture.company_id).await;
    assert_eq!(run_status, "success");
    assert!(finished);
    assert_eq!(meta["task_lifecycle_authority"], "none");
    assert_eq!(meta["provider"], "ollama");
    assert_eq!(meta["effective_model"], MODEL);
    assert!(meta["effective_guardrail_digest"]
        .as_str()
        .is_some_and(|digest| digest.starts_with("sha256:")));
    let contract_digest: String = sqlx::query_scalar(
        "SELECT digest FROM agent_run_guardrail_contracts WHERE company_id=$1 AND run_id=$2",
    )
    .bind(fixture.company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("sealed guardrail contract");
    assert_eq!(meta["effective_guardrail_digest"], contract_digest);

    // The gateway completion receipt is written off the response path; wait
    // for it to become durable rather than racing the spawned insert.
    let mut event: Option<(String, String, Option<String>)> = None;
    for _ in 0..50 {
        event = sqlx::query_as(
            r#"SELECT model,key_mode,api_token_sha256
               FROM llm_gateway_events
               WHERE company_id=$1 AND run_id=$2"#,
        )
        .bind(fixture.company_id)
        .bind(run_id)
        .fetch_optional(&pool)
        .await
        .expect("load gateway completion receipt");
        if event.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (event_model, key_mode, api_token_sha256) =
        event.expect("admitted Company Runtime turn must record an llm_gateway_events row");
    assert_eq!(event_model, MODEL);
    assert_eq!(key_mode, "platform");
    assert!(
        api_token_sha256.is_some_and(|hash| hash.len() == 64),
        "gateway receipt must attribute the transport bearer"
    );

    let provider_attempts: i64 = sqlx::query_scalar(
        "SELECT provider_attempts FROM agent_run_budget_usage WHERE company_id=$1 AND run_id=$2",
    )
    .bind(fixture.company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("run budget usage charged under the gateway scope");
    assert_eq!(provider_attempts, 1);

    // Keep the model and provider names fixed and change just the deployment.
    // Neither a fresh active-model read nor an already-issued binding can send a turn.
    fixture._env.set("OLLAMA_URL", "http://127.0.0.1:1");
    let changed = fixture.active().await;
    assert_eq!(changed.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        changed.json::<Value>().await.unwrap()["error"],
        "model_transport_changed"
    );
    let (status, body) = post_runtime_chat(&fixture).await;
    assert!(!status.is_success(), "stale binding dispatched: {body}");
    assert!(body.to_string().contains("transport changed"), "{body}");
    assert_eq!(fixture.provider_hits.load(Ordering::SeqCst), 1);
}
