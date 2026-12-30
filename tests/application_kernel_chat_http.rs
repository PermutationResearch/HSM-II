//! Opt-in real-provider proof: natural-language chat creates and extends an application.
//! No mocked model responses. Normal test runs ignore this network/spend acceptance.
//! Set HSM_APPLICATION_CHAT_OLLAMA_MODEL to opt into the local CI daemon.
#[path = "support/application_kernel_chat_server.rs"]
mod application_kernel_chat_server;

use application_kernel_chat_server::ChildServer;
use base64::Engine;
use chrono::Duration;
use hsm_api_contract::extension::{CapabilityGrant, EffectClass, ExtensionResourceScope};
use hyper_stigmergy::{
    company_os::{
        extension_trust::{self, CapabilityTokenContext},
        work_package_governance::{
            hash_principal_token, PRINCIPAL_TOKEN_HEADER, SCOPE_TASKS, SCOPE_TOOLS,
        },
    },
    console::{console_router, ConsoleState},
};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, types::Json as SqlxJson, ConnectOptions, PgPool};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration as Timeout,
};
use tokio::{net::TcpListener, task::JoinHandle};
use uuid::Uuid;
const APP: &str = "customer-tracker";
const TRANSPORT: &str = "application-chat-proof-local-transport";
const LOCAL_MODEL: &str = "HSM_APPLICATION_CHAT_OLLAMA_MODEL";

struct Environment(Vec<(&'static str, Option<OsString>)>);
impl Environment {
    fn new(names: &[&'static str]) -> Self {
        Self(
            names
                .iter()
                .map(|name| (*name, std::env::var_os(name)))
                .collect(),
        )
    }
    fn set(&self, name: &str, value: impl AsRef<std::ffi::OsStr>) {
        std::env::set_var(name, value);
    }
}
impl Drop for Environment {
    fn drop(&mut self) {
        for (name, value) in self.0.drain(..) {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

fn configure_provider(env: &Environment) -> String {
    let Some(tag) = std::env::var_os(LOCAL_MODEL) else {
        assert!(
            std::env::var("OPENROUTER_API_KEY").is_ok_and(|key| !key.trim().is_empty()),
            "real provider key is unavailable"
        );
        return std::env::var("HSM_AGENT_CHAT_MODEL").expect("configured real model required");
    };
    let model = tag.into_string().expect("expected a UTF-8 Ollama tag");
    let normalized = model.to_ascii_lowercase();
    assert!(
        !model.is_empty()
            && !model.chars().any(char::is_whitespace)
            && !normalized.contains("cloud")
            && !normalized.ends_with(":free"),
        "expected an installed local Ollama model"
    );
    // Scope local pricing and routing to this application proof. The other
    // workspace tests retain their own provider configuration.
    env.set("OLLAMA_URL", "http://127.0.0.1:11434");
    env.set("HSM_LLM_PROVIDER_ORDER", "ollama");
    env.set("HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD", "0");
    model
}

struct Server {
    base: String,
    task: Option<JoinHandle<()>>,
    process: Option<std::process::Child>,
    _handoff: Option<(tempfile::NamedTempFile, tempfile::NamedTempFile)>,
}
fn child_server_executable() -> PathBuf {
    if let Some(executable) = std::env::var_os("CARGO_BIN_EXE_application_kernel_chat_test_server")
        .or_else(|| {
            option_env!("CARGO_BIN_EXE_application_kernel_chat_test_server").map(OsString::from)
        })
    {
        return PathBuf::from(executable);
    }
    let executable = std::env::current_exe().expect("application proof test executable");
    let profile = executable
        .parent()
        .and_then(Path::parent)
        .expect("application proof Cargo profile directory");
    profile.join("examples").join(format!(
        "application_kernel_chat_test_server{}",
        std::env::consts::EXE_SUFFIX
    ))
}

impl Server {
    async fn start(pool: &PgPool, home: &Path) -> Self {
        if std::env::var("HSM_APPLICATION_PROCESS_RESTART").as_deref() == Ok("1")
            || (std::env::var("HSM_APPLICATION_PROCESS_RESTART").as_deref() != Ok("0")
                && std::env::var("HSM_APPLICATION_BROWSER_ACCEPTANCE").as_deref() == Ok("1"))
        {
            let handoff = tempfile::NamedTempFile::new_in(home).unwrap();
            let ready = tempfile::NamedTempFile::new_in(home).unwrap();
            let config = ChildServer {
                database_url: pool.connect_options().to_url_lossy().to_string(),
                home: home.to_path_buf(),
                ready_path: ready.path().to_path_buf(),
            };
            std::fs::write(handoff.path(), serde_json::to_vec(&config).unwrap()).unwrap();
            let executable = child_server_executable();
            let process = std::process::Command::new(&executable)
                .env("HSM_APPLICATION_CHILD_SERVER_MODE", "1")
                .env("HSM_APPLICATION_CHILD_SERVER_FILE", handoff.path())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap_or_else(|error| {
                    panic!(
                        "start application API OS process {}: {error}; build the application_kernel_chat_test_server example first",
                        executable.display()
                    )
                });
            let mut server = Self {
                base: String::new(),
                task: None,
                process: Some(process),
                _handoff: Some((handoff, ready)),
            };
            let deadline = std::time::Instant::now() + Timeout::from_secs(30);
            loop {
                assert!(
                    server
                        .process
                        .as_mut()
                        .unwrap()
                        .try_wait()
                        .unwrap()
                        .is_none(),
                    "application API child exited before startup"
                );
                let ready = server._handoff.as_ref().unwrap().1.path();
                if let Ok(data) = std::fs::read(ready) {
                    if let Ok(value) = serde_json::from_slice::<Value>(&data) {
                        if let Some(base) = value["base"].as_str() {
                            let url = reqwest::Url::parse(base).unwrap();
                            assert_eq!(url.host_str(), Some("127.0.0.1"));
                            assert_eq!(
                                value["pid"].as_u64(),
                                Some(server.process.as_ref().unwrap().id() as u64)
                            );
                            server.base = base.to_owned();
                            return server;
                        }
                    }
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "application API child startup timeout"
                );
                tokio::time::sleep(Timeout::from_millis(100)).await;
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = console_router(ConsoleState::new(home.to_path_buf(), Some(pool.clone())));
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        Self {
            base,
            task: Some(task),
            process: None,
            _handoff: None,
        }
    }
    fn stop_process(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
    async fn stop(mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        self.stop_process();
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.stop_process();
    }
}

async fn chat(
    client: &reqwest::Client,
    server: &Server,
    company: Uuid,
    principal: &str,
    thread: Option<&str>,
    prompt: &str,
) -> Value {
    let response = client
        .post(format!(
            "{}/api/company/companies/{company}/agent-chat",
            server.base
        ))
        .bearer_auth(TRANSPORT)
        .header(PRINCIPAL_TOKEN_HEADER, principal)
        .json(&json!({"message":prompt,"thread_id":thread}))
        .send()
        .await
        .expect("real model chat request");
    let status = response.status();
    let body: Value = response.json().await.expect("chat JSON");
    assert!(
        status.is_success(),
        "real AgentChat failed: HTTP {status}: {body}"
    );
    assert!(
        body["thread_id"].is_string(),
        "chat omitted durable thread identity: {body}"
    );
    if let Ok(model) = std::env::var(LOCAL_MODEL) {
        let binding = &body["host_model_binding"];
        assert_eq!(binding["provider"], "ollama");
        assert_eq!(binding["effective_model"], model);
    }
    body
}

async fn inspect(
    client: &reqwest::Client,
    server: &Server,
    pool: &PgPool,
    company: Uuid,
    extension: Uuid,
    owner: Uuid,
    principal: &str,
) -> Value {
    let token = extension_trust::mint_capability_token(
        pool,
        extension,
        CapabilityTokenContext {
            company_id: company,
            principal_id: owner,
            task_id: None,
            run_id: None,
        },
        &[CapabilityGrant {
            capability: "state:read".into(),
            effect: EffectClass::ReadOnly,
            resources: vec![ExtensionResourceScope::Exact {
                resource_type: "extension_state".into(),
                resource_id: format!("applications/{APP}"),
            }],
        }],
        Duration::minutes(2),
    )
    .await
    .unwrap();
    let response = client
        .get(format!(
            "{}/api/company/companies/{company}/extensions/applications",
            server.base
        ))
        .query(&[("namespace", "applications"), ("applicationId", APP)])
        .bearer_auth(TRANSPORT)
        .header(PRINCIPAL_TOKEN_HEADER, principal)
        .header(
            "x-hsm-extension-capability-token",
            base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(&token).unwrap()),
        )
        .send()
        .await
        .unwrap();
    let status = response.status();
    let value: Value = response.json().await.unwrap();
    assert!(
        status.is_success(),
        "application inspect failed {status}: {value}"
    );
    value
}

async fn browser_phase(
    home: &Path,
    server: &Server,
    company: Uuid,
    principal: &str,
    token: &hsm_api_contract::extension::CapabilityToken,
    phase: &str,
) {
    let fixture = tempfile::NamedTempFile::new_in(home).unwrap();
    std::fs::write(fixture.path(), json!({"upstreamUrl":server.base,"companyId":company,"principalToken":principal,"transportBearer":TRANSPORT,"capabilityToken":token,"namespace":"applications","applicationId":APP}).to_string()).unwrap();
    let reports = std::env::var_os("HSM_APPLICATION_BROWSER_REPORT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join("browser-reports"));
    std::fs::create_dir_all(&reports).unwrap();
    let result = tokio::process::Command::new("node")
        .arg(format!(
            "{}/scripts/company-os-application-browser-smoke.mjs",
            env!("CARGO_MANIFEST_DIR")
        ))
        .arg("--fixture")
        .arg(fixture.path())
        .arg("--phase")
        .arg(phase)
        .arg("--report")
        .arg(reports.join(format!("{phase}.json")))
        .output()
        .await
        .expect("start real browser acceptance");
    println!("{}", String::from_utf8_lossy(&result.stdout));
    assert!(
        result.status.success(),
        "real browser phase {phase} failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "Requires explicitly authorized real model provider and disposable PostgreSQL"]
async fn natural_language_customer_tracker_survives_restart_and_extension(pool: PgPool) {
    assert_eq!(
        std::env::var("HSM_APPLICATION_CHAT_PROVIDER_TEST").as_deref(),
        Ok("1"),
        "use company-os-application-chat-smoke.sh to explicitly opt in"
    );
    let provider_env = Environment::new(&[
        "OLLAMA_URL",
        "HSM_LLM_PROVIDER_ORDER",
        "HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD",
    ]);
    let model = configure_provider(&provider_env);
    let migrations = std::env::var("HSM_COMMITTED_MIGRATIONS_DIR")
        .unwrap_or_else(|_| format!("{}/migrations", env!("CARGO_MANIFEST_DIR")));
    sqlx::migrate::Migrator::new(Path::new(&migrations))
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let env = Environment::new(&[
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_PRINCIPAL_TOKEN",
        "HSM_COMPANY_API_ALLOW_NO_AUTH",
        "HSM_COMPANY_API_BASE",
        "HSM_COMPANY_CREDENTIALS_KEY",
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "HSM_HARNESS_CHECKPOINT_DIR",
        "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
        "HSM_TOOL_APPROVAL_LIST",
        "HSM_COMPANY_OS_APPLICATION_BINDINGS_FILE",
        "APP_ENV",
    ]);
    std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
    std::env::remove_var("APP_ENV");
    env.set("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT);
    env.set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
    );
    env.set("HSM_COMPANY_CREDENTIALS_KEY_ID", "application-chat-proof");
    let home = tempfile::tempdir().unwrap();
    let evidence = tempfile::tempdir().unwrap();
    env.set("HSM_HARNESS_CHECKPOINT_DIR", evidence.path());
    env.set("HSM_HARNESS_TOOL_CHECKPOINT_DIR", evidence.path());
    env.set("HSM_TOOL_APPROVAL_LIST", "");
    let company:Uuid=sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,'Real Application Chat Proof') RETURNING id").bind(format!("application-chat-{}",Uuid::new_v4())).fetch_one(&pool).await.unwrap();
    let owner:Uuid=sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id").bind(company).fetch_one(&pool).await.unwrap();
    sqlx::query("SELECT company_work_package_policy_bootstrap($1,$2)")
        .bind(company)
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("SELECT company_delegation_bootstrap_seed($1,'owner',$2,$3::text[],$4)")
        .bind(company)
        .bind(owner)
        .bind(vec![SCOPE_TOOLS, SCOPE_TASKS])
        .bind(SqlxJson(json!({"created_by":"application-chat-proof"})))
        .execute(&pool)
        .await
        .unwrap();
    let principal = format!("hsmp_application_chat_{}", Uuid::new_v4().simple());
    sqlx::query("SELECT id FROM company_principal_token_issue($1,'owner',$2,1,'application-chat-proof','company_agent',$3)").bind(company).bind(hash_principal_token(&principal)).bind(owner).execute(&pool).await.unwrap();
    env.set("HSM_COMPANY_PRINCIPAL_TOKEN", &principal);
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by) VALUES($1,$2,'owner')",
    )
    .bind(company)
    .bind(&model)
    .execute(&pool)
    .await
    .unwrap();
    // Fixture starts with explicitly authorized application tooling, just as
    // other public-route fixtures seed their reviewed active runtime policy.
    // The live contract still seals and enforces this exact tool allowlist.
    sqlx::query("INSERT INTO runtime_policy_versions(company_id,version,title,policy,evidence,activated_by,is_active) VALUES($1,'application-chat-proof','Authorized application kernel acceptance',$2,$3,'owner',true)")
        .bind(company)
        .bind(SqlxJson(json!({"guardrails":{"tool_policy":{"company_os_application_inspect":"allow","company_os_application":"allow"}}})))
        .bind(SqlxJson(json!({"source":"explicit_application_acceptance_fixture","scope":"application kernel only"})))
        .execute(&pool).await.unwrap();
    let manifest = json!({"apiVersion":"hsm.extension.manifest.v1","kind":"Extension","metadata":{"id":"ext.application.chat.proof","version":"1.0.0","publisher":"chat-test"},"spec":{"type":"wasi_component","protocol":"hsm-extension/1","capabilities":[{"id":"state:read","effect":"read_only","idempotencyRequired":false,"verificationRequired":false},{"id":"state:write","effect":"database_mutation","idempotencyRequired":true,"verificationRequired":true}],"permissions":{},"schemas":{},"lifecycle":{},"governance":{}}});
    let staged = extension_trust::register_extension(
        &pool,
        company,
        &manifest,
        &extension_trust::canonical_manifest_hash(&manifest),
        false,
        &[],
    )
    .await
    .unwrap();
    extension_trust::grant_capabilities(&pool, company, staged.id, &["state:read", "state:write"])
        .await
        .unwrap();
    extension_trust::transition_extension(&pool, company, staged.id, "reviewed", None)
        .await
        .unwrap();
    extension_trust::transition_extension(&pool, company, staged.id, "trusted", Some("owner"))
        .await
        .unwrap();
    let binding = home.path().join("application-bindings.json");
    std::fs::write(
        &binding,
        json!([{"company_id":company,"extension_row_id":staged.id,"namespaces":["applications"]}])
            .to_string(),
    )
    .unwrap();
    env.set("HSM_COMPANY_OS_APPLICATION_BINDINGS_FILE", &binding);
    let client = reqwest::Client::builder()
        .timeout(Timeout::from_secs(360))
        .build()
        .unwrap();
    let server = Server::start(&pool, home.path()).await;
    env.set("HSM_COMPANY_API_BASE", &server.base);
    let first=chat(&client,&server,company,&principal,None,"Create an installed customer tracker in namespace applications, application customer-tracker. Customers have name and email. Give me a usable intake form and customer table using installed screens, and a deterministic save function. Inspect first, run outcome checks and install it through the application kernel. Start empty. Do not merely describe or write source files. Report the actual installed result.").await;
    let created = inspect(
        &client, &server, &pool, company, staged.id, owner, &principal,
    )
    .await;
    assert!(
        created["entry"]["value"].is_object(),
        "real model finished without installing the tracker: {}",
        first["reply"]
    );
    let world = &created["entry"]["value"];
    let program = &world["revisions"][world["active"].as_u64().unwrap() as usize]["program"];
    let original_functions: Vec<String> = program["functions"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let original_screens: Vec<String> = program["screens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|screen| screen["id"].as_str().unwrap().to_owned())
        .collect();
    let screens = program["screens"]
        .as_array()
        .expect("chat installed screens");
    let form = screens
        .iter()
        .find(|screen| screen["kind"] == "form")
        .expect("intake form");
    let model_name = form["model"].as_str().unwrap().to_string();
    let save = form["submit_function"].as_str().unwrap();
    assert!(
        screens
            .iter()
            .any(|screen| screen["kind"] == "table" && screen["model"] == model_name),
        "customer table missing"
    );
    let token = extension_trust::mint_capability_token(
        &pool,
        staged.id,
        CapabilityTokenContext {
            company_id: company,
            principal_id: owner,
            task_id: None,
            run_id: None,
        },
        &[
            CapabilityGrant {
                capability: "state:read".into(),
                effect: EffectClass::ReadOnly,
                resources: vec![ExtensionResourceScope::Exact {
                    resource_type: "extension_state".into(),
                    resource_id: format!("applications/{APP}"),
                }],
            },
            CapabilityGrant {
                capability: "state:write".into(),
                effect: EffectClass::DatabaseMutation,
                resources: vec![ExtensionResourceScope::Exact {
                    resource_type: "extension_state".into(),
                    resource_id: format!("applications/{APP}"),
                }],
            },
        ],
        Duration::minutes(10),
    )
    .await
    .unwrap();
    let browser_enabled = std::env::var("HSM_APPLICATION_BROWSER_ACCEPTANCE").as_deref() == Ok("1");
    if browser_enabled {
        browser_phase(home.path(), &server, company, &principal, &token, "create").await;
    } else {
        let saved=client.post(format!("{}/api/company/companies/{company}/extensions/applications",server.base)).bearer_auth(TRANSPORT).header(PRINCIPAL_TOKEN_HEADER,&principal).json(&json!({"invocationId":Uuid::new_v4(),"token":token,"input":{"operation":"application","namespace":"applications","applicationId":APP,"expectedVersion":created["entry"]["valueVersion"],"action":{"action":"call","function":save,"input":{"id":"customer-proof","name":"Ada Example","email":"ada@example.test"}}}})).send().await.unwrap();
        assert!(
            saved.status().is_success(),
            "installed form function could not save customer: {}",
            saved.status()
        );
    }
    let before = inspect(
        &client, &server, &pool, company, staged.id, owner, &principal,
    )
    .await;
    let customers = before["entry"]["value"]["state"]["records"][&model_name].clone();
    assert_eq!(customers.as_array().unwrap().len(), 1);
    assert_eq!(customers[0]["id"], "customer-proof");
    server.stop().await;
    let options = pool.connect_options();
    pool.close().await;
    let restarted = PgPoolOptions::new()
        .max_connections(8)
        .connect_with((*options).clone())
        .await
        .unwrap();
    let server = Server::start(&restarted, home.path()).await;
    env.set("HSM_COMPANY_API_BASE", &server.base);
    let retained = inspect(
        &client, &server, &restarted, company, staged.id, owner, &principal,
    )
    .await;
    assert_eq!(
        retained["entry"]["value"]["state"]["records"][&model_name], customers,
        "restart lost customer"
    );
    let _second=chat(&client,&server,company,&principal,first["thread_id"].as_str(),"Extend the existing applications/customer-tracker with follow-up reminders linked to customers: add a reminders data model, a reminder intake form and reminders table with customer reference and due date. Preserve the existing customer and all prior screens and functions. Inspect the current application, preview and validate the change, install it using the current state version, and report actual results. Do not send external messages.").await;
    let extended = inspect(
        &client, &server, &restarted, company, staged.id, owner, &principal,
    )
    .await;
    let world = &extended["entry"]["value"];
    let program = &world["revisions"][world["active"].as_u64().unwrap() as usize]["program"];
    for function in original_functions {
        assert!(
            program["functions"].get(&function).is_some(),
            "prompted extension removed existing function {function}"
        );
    }
    for screen in original_screens {
        assert!(
            program["screens"]
                .as_array()
                .unwrap()
                .iter()
                .any(|candidate| candidate["id"] == screen),
            "prompted extension removed existing screen {screen}"
        );
    }
    assert_eq!(
        world["state"]["records"][&model_name], customers,
        "prompted extension lost existing customer"
    );
    assert!(
        program["models"]
            .as_object()
            .unwrap()
            .iter()
            .any(|(name, model)| {
                name != &model_name
                    && model["fields"].as_object().unwrap().values().any(|field| {
                        field["kind"] == "reference" && field["references"] == model_name
                    })
            }),
        "prompt failed to install related reminder model"
    );
    assert!(
        world["revisions"].as_array().unwrap().len() >= 2,
        "prompt did not extend installed revision"
    );
    let minted_runs:i64=sqlx::query_scalar("SELECT count(DISTINCT token.run_id) FROM company_extension_capability_tokens token JOIN agent_runs run ON run.id=token.run_id AND run.company_id=token.company_id WHERE token.company_id=$1 AND token.extension_row_id=$2 AND run.external_system='operator-chat' AND run.status='success'")
        .bind(company).bind(staged.id).fetch_one(&restarted).await.unwrap();
    assert!(
        minted_runs >= 2,
        "both real chat runs must execute with fresh run-bound authority"
    );
    if browser_enabled {
        browser_phase(home.path(), &server, company, &principal, &token, "verify").await;
    }
    server.stop().await;
    restarted.close().await;
}
