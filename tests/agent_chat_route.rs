//! Live public-seam proof for the canonical Company OS AgentChat route.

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
        Arc, Mutex,
    },
};
use tokio::{net::TcpListener, task::JoinHandle};
use uuid::Uuid;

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

/// Both tests rewrite process-wide env (provider URL, credentials), so they
/// must not overlap.
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
        .bind(SqlxJson(json!({"created_by":"agent_chat_route_test"})))
        .execute(pool)
        .await
        .expect("seed owner tool/task scopes");
    let token = format!("hsmp_agent_chat_route_{}", Uuid::new_v4().simple());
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

#[sqlx::test(migrations = "./migrations")]
async fn canonical_agent_chat_route_preserves_authority_journals_and_settlement(pool: PgPool) {
    let _env_lock = ENV_LOCK.lock().await;
    let env = EnvRestore::capture(&[
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_PRINCIPAL_TOKEN",
        "HSM_COMPANY_API_ALLOW_NO_AUTH",
        "HSM_COMPANY_API_BASE",
        "HSM_COMPANY_CREDENTIALS_KEY",
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "HSM_HARNESS_CHECKPOINT_DIR",
        "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
        "HSM_TOOL_APPROVAL_LIST",
        "OLLAMA_URL",
        "OPENROUTER_API_KEY",
        "OPENROUTER_BASE_URL",
    ]);
    env.set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
    );
    env.set("HSM_COMPANY_CREDENTIALS_KEY_ID", "agent-chat-route-test");
    let mutation_evidence = tempfile::tempdir().expect("mutation evidence directory");
    env.set("HSM_HARNESS_CHECKPOINT_DIR", mutation_evidence.path());
    env.set("HSM_HARNESS_TOOL_CHECKPOINT_DIR", mutation_evidence.path());
    env.set("HSM_TOOL_APPROVAL_LIST", "");
    env.remove("HSM_COMPANY_API_ALLOW_NO_AUTH");
    env.remove("OPENROUTER_API_KEY");
    env.remove("OPENROUTER_BASE_URL");

    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'AgentChat route proof') RETURNING id",
    )
    .bind(format!("agent-chat-route-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .expect("create company");
    let owner_token = seed_owner_authority(&pool, company_id).await;
    const TRANSPORT_BEARER: &str = "agent-chat-route-transport-bearer";
    env.set("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
    env.set("HSM_COMPANY_PRINCIPAL_TOKEN", &owner_token);

    // A new company may only read. Writing takes an active runtime policy that
    // names the tool (the sealed guardrail contract, `effective_guardrails.rs`).
    sqlx::query(
        r#"INSERT INTO runtime_policy_versions
           (company_id,version,title,policy,evidence,activated_by,is_active)
           VALUES($1,'agent-chat-route-v1','Create tasks',$2,'{}','owner',true)"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!({
        "guardrails": {"tool_policy": {"company_create_task": "allow"}}
    })))
    .execute(&pool)
    .await
    .expect("allow task creation");

    const MODEL: &str = "ollama/agent-chat-route-proof";
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by) VALUES($1,$2,'route-test')",
    )
    .bind(company_id)
    .bind(MODEL)
    .execute(&pool)
    .await
    .expect("adopt exact route model");

    let provider_hits = Arc::new(AtomicUsize::new(0));
    let provider_requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let route_hits = Arc::clone(&provider_hits);
    let route_requests = Arc::clone(&provider_requests);
    let provider = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let request_number = route_hits.fetch_add(1, Ordering::SeqCst) + 1;
            route_requests
                .lock()
                .expect("provider request log")
                .push(body);
            async move {
                if request_number == 1 {
                    Json(json!({
                        "model": MODEL,
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": Value::Null,
                                "tool_calls": [{
                                    "id": "agent-chat-tool-search-1",
                                    "type": "function",
                                    "function": {
                                        "name": "tool_search",
                                        "arguments": json!({
                                            "query": "company_create_task",
                                            "limit": 1
                                        }).to_string()
                                    }
                                }]
                            }
                        }],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12}
                    }))
                } else if request_number == 2 {
                    Json(json!({
                        "model": MODEL,
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": Value::Null,
                                "tool_calls": [{
                                    "id": "agent-chat-create-task-1",
                                    "type": "function",
                                    "function": {
                                        "name": "company_create_task",
                                        "arguments": json!({
                                            "company_id": company_id,
                                            "title": "Provider executor boundary proof",
                                            "due_at": "2030-01-01T00:00:00Z",
                                            "priority": 55,
                                            "actor": "forged-provider-actor"
                                        }).to_string()
                                    }
                                }]
                            }
                        }],
                        "usage": {"prompt_tokens": 12, "completion_tokens": 3, "total_tokens": 15}
                    }))
                } else {
                    Json(json!({
                        "model": MODEL,
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "The governed task was created."
                            }
                        }],
                        "usage": {"prompt_tokens": 14, "completion_tokens": 5, "total_tokens": 19}
                    }))
                }
            }
        }),
    );
    let (provider_base, _provider_server) = serve(provider).await;
    env.set("OLLAMA_URL", &provider_base);

    let state = ConsoleState::new(
        PathBuf::from("/tmp/hsm-agent-chat-route-proof"),
        Some(pool.clone()),
    );
    let (company_base, _company_server) = serve(console_router(state)).await;
    env.set("HSM_COMPANY_API_BASE", &company_base);

    let response = reqwest::Client::new()
        .post(format!(
            "{company_base}/api/company/companies/{company_id}/agent-chat"
        ))
        .bearer_auth(TRANSPORT_BEARER)
        .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
        .json(&json!({
            "message": "Create the boundary-proof task through the governed tool lane.",
            "actor": "forged-request-actor"
        }))
        .send()
        .await
        .expect("call canonical AgentChat route");
    let status = response.status();
    let response_body: Value = response.json().await.expect("AgentChat JSON response");
    assert!(
        status.is_success(),
        "AgentChat route failed with {status}: {response_body}"
    );
    assert_eq!(response_body["reply"], "The governed task was created.");
    assert_eq!(response_body["actor"], "owner");
    assert_eq!(
        response_body["host_model_binding"]["effective_model"],
        MODEL
    );
    assert_eq!(response_body["host_model_binding"]["provider"], "ollama");

    let requests = provider_requests.lock().expect("provider requests");
    assert_eq!(provider_hits.load(Ordering::SeqCst), 3);
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|request| request["model"] == MODEL));

    // Prompt-vs-wire contract. The system prompt must describe the tool surface the
    // provider actually receives: AgentChat runs deferred tool discovery, so the
    // first turn exposes exactly the `tool_search` schema and the prompt has to name
    // that mechanism. Flipping deferred discovery without updating the prompt fails
    // here instead of silently stranding the model with no route to any tool.
    let first_turn_messages = requests[0]["messages"]
        .as_array()
        .expect("first provider messages");
    assert_eq!(
        first_turn_messages[0]["role"], "system",
        "the system prompt must lead the first provider request"
    );
    let system_prompt = first_turn_messages[0]["content"]
        .as_str()
        .expect("system prompt content is text");
    assert!(
        system_prompt.contains("`tool_search`"),
        "AgentChat system prompt must name the deferred discovery tool: {system_prompt}"
    );
    assert!(
        !system_prompt.contains("no separate tool_search tool"),
        "AgentChat system prompt must not deny the discovery tool the wire exposes: {system_prompt}"
    );
    let first_turn_tools: Vec<&str> = requests[0]["tools"]
        .as_array()
        .expect("first provider tools array")
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert_eq!(
        first_turn_tools,
        vec!["tool_search"],
        "deferred discovery must expose exactly the tool_search schema on the first turn"
    );

    let search_message = requests[1]["messages"]
        .as_array()
        .expect("second provider messages")
        .iter()
        .find(|message| {
            message["role"] == "tool"
                && message["tool_call_id"] == "agent-chat-tool-search-1"
                && message["content"].is_string()
        })
        .expect("second provider request consumes tool-search result");
    let search_content = search_message["content"]
        .as_str()
        .expect("tool-search result content is text");
    assert!(
        search_content.contains("company_create_task"),
        "tool_search must activate the exact deferred schema: {search_content}"
    );
    let tool_message = requests[2]["messages"]
        .as_array()
        .expect("third provider messages")
        .iter()
        .find(|message| {
            message["role"] == "tool"
                && message["tool_call_id"] == "agent-chat-create-task-1"
                && message["content"].is_string()
        })
        .expect("third provider request consumes exact tool result");
    let tool_content = tool_message["content"]
        .as_str()
        .expect("tool result content is text");
    assert!(
        tool_content.contains("task created:"),
        "governed task tool failed: {tool_content}"
    );
    drop(requests);

    let (run_id, run_status, finished, run_meta): (Uuid, String, bool, SqlxJson<Value>) =
        sqlx::query_as(
            r#"SELECT id,status,finished_at IS NOT NULL,meta
               FROM agent_runs
               WHERE company_id=$1 AND external_system='operator-chat'
               ORDER BY started_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("load AgentChat run receipt");
    assert_eq!(run_status, "success");
    assert!(finished);
    assert_eq!(run_meta.0["actor"], "owner");
    assert_eq!(run_meta.0["provider"], "ollama");
    assert_eq!(run_meta.0["effective_model"], MODEL);
    assert_eq!(
        run_meta.0["host_model_binding"]["attestation"]["authority"],
        "company_os"
    );
    assert!(run_meta.0["effective_prompt_receipt"].is_object());
    assert!(run_meta.0["effective_guardrail_digest"]
        .as_str()
        .is_some_and(|digest| digest.starts_with("sha256:")));

    let (contract_digest, contract_document): (String, SqlxJson<Value>) = sqlx::query_as(
        "SELECT digest,document FROM agent_run_guardrail_contracts WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("sealed guardrail contract");
    assert_eq!(run_meta.0["effective_guardrail_digest"], contract_digest);
    assert_eq!(contract_document.0["allowed_providers"], json!(["ollama"]));

    let admitted_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "SELECT created_at FROM governance_events WHERE company_id=$1 AND action='agent_chat_admitted' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("AgentChat admission receipt");
    let (task_id, task_created_at, task_actor, task_payload): (
        Uuid,
        chrono::DateTime<chrono::Utc>,
        String,
        SqlxJson<Value>,
    ) = sqlx::query_as(
        r#"SELECT t.id,g.created_at,g.actor,g.payload
           FROM tasks t
           JOIN governance_events g
             ON g.company_id=t.company_id
            AND g.action='task_created'
            AND g.subject_id=t.id::text
           WHERE t.company_id=$1 AND t.title='Provider executor boundary proof'"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("governed task effect and receipt");
    assert!(admitted_at <= task_created_at);
    assert_eq!(task_actor, "owner");
    assert_ne!(task_actor, "forged-provider-actor");
    assert_ne!(task_id, Uuid::nil());
    assert_eq!(task_payload.0["governance"]["auth_mode"], "principal_token");
    assert_eq!(
        task_payload.0["governance"]["authenticated_principal"],
        "owner"
    );
    assert!(task_payload.0["governance"]["principal_token_id"]
        .as_str()
        .is_some_and(|value| Uuid::parse_str(value).is_ok()));

    let session_count: i64 = sqlx::query_scalar(
        r#"SELECT count(DISTINCT cycle_session_id)
           FROM company_tool_cycle_checkpoints
           WHERE company_id=$1 AND run_id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("shared journal session");
    assert_eq!(session_count, 1);
    let public_kinds: Vec<String> = sqlx::query_scalar(
        r#"SELECT record_kind
           FROM company_tool_cycle_checkpoints
           WHERE company_id=$1 AND run_id=$2
           ORDER BY cycle_turn,sequence"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .expect("journal kinds");
    for expected in [
        "provider_dispatch_intent",
        "provider_accepted_response",
        "provider_finish",
        "assistant_tool_call",
        "tool_claim",
        "tool_result",
    ] {
        assert!(
            public_kinds.iter().any(|kind| kind == expected),
            "missing {expected} from shared run journal: {public_kinds:?}"
        );
    }

    let budget: (i64, i64, i64) = sqlx::query_as(
        "SELECT provider_attempts,tool_calls,tokens FROM agent_run_budget_usage WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("settled run budget usage");
    assert_eq!(budget.0, 3);
    assert_eq!(budget.1, 1);
    assert_eq!(budget.2, 46);

    let assistant_messages: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM chat_thread_messages m
           JOIN chat_threads t ON t.id=m.thread_id
           WHERE t.company_id=$1 AND m.role='assistant'
             AND m.content='The governed task was created.'"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("assistant settlement message");
    assert_eq!(assistant_messages, 1);
}

/// A client that disconnects mid-turn must not strand the thread: the turn
/// still settles, and the same thread accepts the next turn.
#[sqlx::test(migrations = "./migrations")]
async fn dropped_agent_chat_request_still_settles_and_frees_the_thread(pool: PgPool) {
    let _env_lock = ENV_LOCK.lock().await;
    let env = EnvRestore::capture(&[
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_PRINCIPAL_TOKEN",
        "HSM_COMPANY_API_ALLOW_NO_AUTH",
        "HSM_COMPANY_API_BASE",
        "HSM_COMPANY_CREDENTIALS_KEY",
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "HSM_HARNESS_CHECKPOINT_DIR",
        "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
        "HSM_TOOL_APPROVAL_LIST",
        "OLLAMA_URL",
        "OPENROUTER_API_KEY",
        "OPENROUTER_BASE_URL",
    ]);
    env.set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
    );
    env.set("HSM_COMPANY_CREDENTIALS_KEY_ID", "agent-chat-route-test");
    let mutation_evidence = tempfile::tempdir().expect("mutation evidence directory");
    env.set("HSM_HARNESS_CHECKPOINT_DIR", mutation_evidence.path());
    env.set("HSM_HARNESS_TOOL_CHECKPOINT_DIR", mutation_evidence.path());
    env.set("HSM_TOOL_APPROVAL_LIST", "");
    env.remove("HSM_COMPANY_API_ALLOW_NO_AUTH");
    env.remove("OPENROUTER_API_KEY");
    env.remove("OPENROUTER_BASE_URL");

    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'AgentChat disconnect proof') RETURNING id",
    )
    .bind(format!("agent-chat-disconnect-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .expect("create company");
    let owner_token = seed_owner_authority(&pool, company_id).await;
    const TRANSPORT_BEARER: &str = "agent-chat-disconnect-transport-bearer";
    env.set("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
    env.set("HSM_COMPANY_PRINCIPAL_TOKEN", &owner_token);

    const MODEL: &str = "ollama/agent-chat-disconnect-proof";
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by) VALUES($1,$2,'route-test')",
    )
    .bind(company_id)
    .bind(MODEL)
    .execute(&pool)
    .await
    .expect("adopt exact route model");

    // The first provider call parks until the test has dropped the client,
    // so the disconnect lands while the turn is in flight.
    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider_hits = Arc::new(AtomicUsize::new(0));
    let (route_reached, route_release, route_hits) = (
        Arc::clone(&reached),
        Arc::clone(&release),
        Arc::clone(&provider_hits),
    );
    let provider = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_body): Json<Value>| {
            let request_number = route_hits.fetch_add(1, Ordering::SeqCst) + 1;
            let (reached, release) = (Arc::clone(&route_reached), Arc::clone(&route_release));
            async move {
                if request_number == 1 {
                    reached.notify_one();
                    release.notified().await;
                }
                Json(json!({
                    "model": MODEL,
                    "choices": [{
                        "message": {"role": "assistant", "content": "Settled after disconnect."}
                    }],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 3, "total_tokens": 13}
                }))
            }
        }),
    );
    let (provider_base, _provider_server) = serve(provider).await;
    env.set("OLLAMA_URL", &provider_base);

    let state = ConsoleState::new(
        PathBuf::from("/tmp/hsm-agent-chat-disconnect-proof"),
        Some(pool.clone()),
    );
    let (company_base, _company_server) = serve(console_router(state)).await;
    env.set("HSM_COMPANY_API_BASE", &company_base);
    let chat_url = format!("{company_base}/api/company/companies/{company_id}/agent-chat");

    let first_url = chat_url.clone();
    let first_token = owner_token.clone();
    let first = tokio::spawn(async move {
        let _ = reqwest::Client::new()
            .post(first_url)
            .bearer_auth(TRANSPORT_BEARER)
            .header(PRINCIPAL_TOKEN_HEADER, first_token)
            .json(&json!({"message": "Answer after the client has gone."}))
            .send()
            .await;
    });
    tokio::time::timeout(std::time::Duration::from_secs(60), reached.notified())
        .await
        .expect("the turn reaches the provider");
    first.abort();
    let _ = first.await;
    // Give the server time to observe the closed connection before the
    // provider answers.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    release.notify_one();

    let mut run_status = String::from("running");
    for _ in 0..200 {
        run_status = sqlx::query_scalar(
            r#"SELECT status FROM agent_runs
               WHERE company_id=$1 AND external_system='operator-chat'
               ORDER BY started_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("load AgentChat run");
        if run_status != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        run_status, "success",
        "a disconnected turn must still settle instead of stranding its run"
    );

    let thread_id: Uuid = sqlx::query_scalar("SELECT id FROM chat_threads WHERE company_id=$1")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("the disconnected turn's thread");
    let response = reqwest::Client::new()
        .post(&chat_url)
        .bearer_auth(TRANSPORT_BEARER)
        .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
        .json(&json!({"message": "Next turn on the same thread.", "thread_id": thread_id}))
        .send()
        .await
        .expect("call AgentChat on the same thread");
    let status = response.status();
    let body: Value = response.json().await.expect("AgentChat JSON response");
    assert!(
        status.is_success(),
        "the thread must accept a new turn after a disconnect, got {status}: {body}"
    );
    assert_eq!(body["reply"], "Settled after disconnect.");
}

/// Operator Interrupt/StopTask reach a live AgentChat turn through run
/// steering, and the run settles as cancelled rather than error.
#[sqlx::test(migrations = "./migrations")]
async fn operator_cancel_reaches_a_live_agent_chat_turn(pool: PgPool) {
    let _env_lock = ENV_LOCK.lock().await;
    let env = EnvRestore::capture(&[
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_PRINCIPAL_TOKEN",
        "HSM_COMPANY_API_ALLOW_NO_AUTH",
        "HSM_COMPANY_API_BASE",
        "HSM_COMPANY_CREDENTIALS_KEY",
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "HSM_HARNESS_CHECKPOINT_DIR",
        "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
        "HSM_TOOL_APPROVAL_LIST",
        "OLLAMA_URL",
        "OPENROUTER_API_KEY",
        "OPENROUTER_BASE_URL",
    ]);
    env.set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
    );
    env.set("HSM_COMPANY_CREDENTIALS_KEY_ID", "agent-chat-route-test");
    let mutation_evidence = tempfile::tempdir().expect("mutation evidence directory");
    env.set("HSM_HARNESS_CHECKPOINT_DIR", mutation_evidence.path());
    env.set("HSM_HARNESS_TOOL_CHECKPOINT_DIR", mutation_evidence.path());
    env.set("HSM_TOOL_APPROVAL_LIST", "");
    env.remove("HSM_COMPANY_API_ALLOW_NO_AUTH");
    env.remove("OPENROUTER_API_KEY");
    env.remove("OPENROUTER_BASE_URL");

    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'AgentChat interrupt proof') RETURNING id",
    )
    .bind(format!("agent-chat-interrupt-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .expect("create company");
    let owner_token = seed_owner_authority(&pool, company_id).await;
    const TRANSPORT_BEARER: &str = "agent-chat-interrupt-transport-bearer";
    env.set("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
    env.set("HSM_COMPANY_PRINCIPAL_TOKEN", &owner_token);

    const MODEL: &str = "ollama/agent-chat-interrupt-proof";
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by) VALUES($1,$2,'route-test')",
    )
    .bind(company_id)
    .bind(MODEL)
    .execute(&pool)
    .await
    .expect("adopt exact route model");

    // The provider never answers: only the operator cancel can end the turn.
    let reached = Arc::new(tokio::sync::Notify::new());
    let route_reached = Arc::clone(&reached);
    let provider = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_body): Json<Value>| {
            let reached = Arc::clone(&route_reached);
            async move {
                reached.notify_one();
                std::future::pending::<()>().await;
                Json(json!({}))
            }
        }),
    );
    let (provider_base, _provider_server) = serve(provider).await;
    env.set("OLLAMA_URL", &provider_base);

    let state = ConsoleState::new(
        PathBuf::from("/tmp/hsm-agent-chat-interrupt-proof"),
        Some(pool.clone()),
    );
    let (company_base, _company_server) = serve(console_router(state)).await;
    env.set("HSM_COMPANY_API_BASE", &company_base);

    let chat_url = format!("{company_base}/api/company/companies/{company_id}/agent-chat");
    let token = owner_token.clone();
    let turn = tokio::spawn(async move {
        reqwest::Client::new()
            .post(chat_url)
            .bearer_auth(TRANSPORT_BEARER)
            .header(PRINCIPAL_TOKEN_HEADER, token)
            .json(&json!({"message": "Wait for an answer that never comes."}))
            .send()
            .await
            .expect("AgentChat response after cancel")
            .status()
    });
    tokio::time::timeout(std::time::Duration::from_secs(60), reached.notified())
        .await
        .expect("the turn reaches the provider");

    let run_id: Uuid = sqlx::query_scalar(
        r#"SELECT id FROM agent_runs
           WHERE company_id=$1 AND external_system='operator-chat' AND status='running'"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("the live AgentChat run");
    assert_eq!(
        hyper_stigmergy::company_os::run_steer::cancel(run_id),
        Ok(true),
        "operator cancel must reach a live AgentChat turn"
    );

    let status = tokio::time::timeout(std::time::Duration::from_secs(30), turn)
        .await
        .expect("the cancelled turn returns")
        .expect("turn task");
    assert!(
        !status.is_success(),
        "a cancelled turn is not a success: {status}"
    );
    let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("settled run");
    assert_eq!(run_status, "cancelled");
}

/// The live runtime feed is per company: a principal receives only its own
/// company's events and cannot open another company's stream.
#[sqlx::test(migrations = "./migrations")]
async fn runtime_event_stream_is_scoped_to_the_principals_company(pool: PgPool) {
    let _env_lock = ENV_LOCK.lock().await;
    let env = EnvRestore::capture(&[
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_API_ALLOW_NO_AUTH",
    ]);
    env.remove("HSM_COMPANY_API_ALLOW_NO_AUTH");
    const TRANSPORT_BEARER: &str = "runtime-scope-transport-bearer";
    env.set("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);

    let mut companies = Vec::new();
    for label in ["a", "b"] {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Runtime scope proof') RETURNING id",
        )
        .bind(format!("runtime-scope-{label}-{}", Uuid::new_v4().simple()))
        .fetch_one(&pool)
        .await
        .expect("create company");
        let token = seed_owner_authority(&pool, company_id).await;
        companies.push((company_id, token));
    }
    let (company_a, token_a) = companies[0].clone();
    let (company_b, _) = companies[1].clone();

    let state = ConsoleState::new(
        PathBuf::from("/tmp/hsm-runtime-scope-proof"),
        Some(pool.clone()),
    );
    let (base, _server) = serve(console_router(state)).await;
    let client = reqwest::Client::new();
    let stream_url =
        |company: Uuid| format!("{base}/api/company/companies/{company}/runtime/events/stream");

    let refused = client
        .get(stream_url(company_b))
        .bearer_auth(TRANSPORT_BEARER)
        .header(PRINCIPAL_TOKEN_HEADER, &token_a)
        .send()
        .await
        .expect("request company B's stream");
    assert_eq!(
        refused.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "company A's principal must not open company B's stream"
    );

    let mut stream = client
        .get(stream_url(company_a))
        .bearer_auth(TRANSPORT_BEARER)
        .header(PRINCIPAL_TOKEN_HEADER, &token_a)
        .send()
        .await
        .expect("open company A's stream");
    assert!(stream.status().is_success(), "{}", stream.status());

    use hyper_stigmergy::runtime_control::{publish_completion, CompletionEvent};
    let mut foreign = CompletionEvent::tool_start("grep", "call-b", "company B secret".into());
    foreign.company_id = Some(company_b);
    publish_completion(foreign);
    let mut unscoped = CompletionEvent::tool_start("grep", "call-none", "no company".into());
    unscoped.company_id = None;
    publish_completion(unscoped);
    let mut own = CompletionEvent::tool_start("grep", "call-a", "company A event".into());
    own.company_id = Some(company_a);
    publish_completion(own);

    let mut received = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while !received.contains("call-a") {
        let chunk = tokio::time::timeout_at(deadline, stream.chunk())
            .await
            .expect("company A's event arrives")
            .expect("read stream chunk")
            .expect("stream stays open");
        received.push_str(&String::from_utf8_lossy(&chunk));
    }
    assert!(
        !received.contains("call-b"),
        "company B's event leaked: {received}"
    );
    assert!(
        !received.contains("call-none"),
        "an unscoped event leaked: {received}"
    );
}
