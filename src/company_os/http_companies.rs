use super::agent_chat_skill_routing::AgentChatSkillMode;
use super::host_model_binding::HostModelBinding;
use super::http_ops::*;
use super::http_worker::{
    company_os_clarification_policy_markdown, company_os_retrieved_content_policy_markdown,
};
use super::*;
use axum::extract::Extension;
use std::sync::Arc;

pub(super) fn router() -> Router<ConsoleState> {
    let router = Router::new()
        .route("/api/company/health", get(company_health))
        .route("/api/company/host-proof", get(company_host_proof))
        .route("/api/company/import", post(import_company_bundle))
        .route(
            "/api/company/companies",
            get(list_companies).post(create_company),
        )
        .route(
            "/api/company/companies/:company_id/api-catalog",
            get(company_api_catalog),
        )
        .route(
            "/api/company/companies/:company_id/import-paperclip-home",
            post(import_paperclip_home),
        )
        .route(
            "/api/company/companies/:company_id/dri-assignments",
            get(list_dri_assignments).post(create_dri_assignment),
        )
        .route(
            "/api/company/companies/:company_id/dri-assignments/:row_id",
            patch(patch_dri_assignment).delete(delete_dri_assignment),
        )
        .route(
            "/api/company/companies/:company_id/skills",
            get(list_company_skills),
        )
        .route(
            "/api/company/companies/:company_id/yc-bench-profile",
            get(get_company_yc_bench_profile),
        )
        .route(
            "/api/company/companies/:company_id/export",
            get(export_company_json),
        )
        .route(
            "/api/company/companies/:company_id/spend/summary",
            get(spend_summary),
        )
        .route(
            "/api/company/companies/:company_id/ops/overview",
            get(company_ops_overview),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/summary",
            get(company_intelligence_summary),
        )
        .route(
            "/api/company/companies/:company_id/projects",
            get(list_projects).post(create_project),
        )
        .route(
            "/api/company/companies/:company_id/projects/:project_id",
            patch(patch_project),
        )
        .route(
            "/api/company/companies/:company_id/issue-labels/seed-defaults",
            post(seed_default_issue_labels),
        )
        .route(
            "/api/company/companies/:company_id/issue-labels",
            get(list_issue_labels).post(create_issue_label),
        )
        .route(
            "/api/company/companies/:company_id/news-feed-policy",
            get(get_news_feed_policy).post(configure_news_feed_policy),
        )
        .route(
            "/api/company/companies/:company_id/news-digests",
            get(list_news_digests).post(run_news_digest),
        )
        .route(
            "/api/company/companies/:company_id/news-digests/:digest_id",
            get(get_news_digest),
        )
        .route(
            "/api/company/companies/:company_id/dashboard",
            get(get_company_dashboard),
        )
        .route(
            "/api/company/tasks/:task_id/events",
            get(execution_log::get_execution_events_handler),
        )
        .route(
            "/api/company/tasks/:task_id/events/stream",
            get(stream_task_events),
        )
        .route(
            "/api/company/companies/:company_id/agent-chat",
            post(post_agent_chat),
        )
        .route(
            "/api/company/companies/:company_id/companion-history",
            post(post_companion_history),
        )
        .route(
            "/api/company/companies/:company_id/companion-history/zoom",
            get(get_companion_history_zoom),
        )
        .route(
            company_os_api::http::COMPANY_RUNTIME_CHAT_PATH,
            post(post_company_runtime_chat_completion),
        )
        // Keep the dynamic company route after all longer company subpaths.
        .route(
            "/api/company/companies/:company_id",
            get(get_company).patch(patch_company).delete(delete_company),
        );
    // Plugin route: Paperclip experiment DRI sync. Not part of the canonical
    // composition; compiled only with the `paperclip-experiments` feature.
    #[cfg(feature = "paperclip-experiments")]
    let router = router.route(
        "/api/company/companies/:company_id/sync/paperclip-dris",
        post(sync_paperclip_dris_post),
    );
    router
}

/// Append one authenticated company-surface receipt in the caller-owned
/// transaction. The handlers below already take the canonical authority lock
/// and revalidate the admission on this same transaction; keeping the writer
/// local makes the DML/receipt commit boundary explicit to the receipt ratchet.
async fn record_http_companies_receipt_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, $4, $5, $6, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

/// Record the company-deletion receipt in both ledgers before the tenant
/// cascade. `governance_events` is useful while the company exists but is
/// intentionally cascade-owned; the non-tenant deletion ledger keeps the same
/// receipt id and survives physical erasure.
async fn record_company_deletion_receipt_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    slug: &str,
) -> Result<Uuid, sqlx::Error> {
    let receipt_id = Uuid::new_v4();
    let payload = json!({
        "schema": "company_os.company_deleted.v1",
        "company_id": company_id,
        "slug": slug,
        "durability": "non_tenant_deletion_ledger",
    });
    sqlx::query(
        r#"INSERT INTO company_deletion_receipts
               (id, company_id, actor, action, subject_id, payload)
           VALUES ($1, $2, $3, 'company_deleted', $2, $4)"#,
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(actor)
    .bind(SqlxJson(payload.clone()))
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
               (id, company_id, actor, action, subject_type, subject_id,
                payload, severity, origin)
           VALUES ($1, $2, $3, 'company_deleted', 'company', $4, $5, 'info', 'system')"#,
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(actor)
    .bind(company_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await?;
    Ok(receipt_id)
}

/// `GET /api/company/health`. The body always carries the full picture; the
/// status code is what the compose/fly probes (`curl -f`) act on, so it is
/// 503 whenever the ledger is unreachable or a registered worker is stale or
/// stopped. `degraded` (a worker starting or one failed tick) and "no
/// workers registered" keep 200 so a blip or a minimal deployment does not
/// trip a restart.
/// A process that cannot reach Postgres must not look alive.
pub(crate) async fn company_health(State(st): State<ConsoleState>) -> (StatusCode, Json<Value>) {
    let (body, probe_ok) = company_health_json(&st).await;
    let status = if probe_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, Json(body))
}

#[derive(Debug, Deserialize)]
pub(crate) struct HostProofQuery {
    nonce: String,
}

/// Prove this host holds the run capability signing key before a client sends
/// it a credential (`company_os_run_capability::host_proof`). Unauthenticated
/// by design: the client asks before it has decided to trust the base URL.
pub(crate) async fn company_host_proof(
    Query(query): Query<HostProofQuery>,
) -> (
    StatusCode,
    [(axum::http::HeaderName, &'static str); 1],
    Json<Value>,
) {
    let no_store = [(axum::http::header::CACHE_CONTROL, "no-store")];
    match super::run_capability_grant::sign_host_proof(&query.nonce, chrono::Utc::now().timestamp())
    {
        Ok(proof) => (StatusCode::OK, no_store, Json(json!(proof))),
        Err(super::run_capability_grant::HostProofError::Nonce(error)) => (
            StatusCode::BAD_REQUEST,
            no_store,
            Json(json!({ "error": error, "code": "host_proof_nonce_invalid" })),
        ),
        Err(super::run_capability_grant::HostProofError::Unconfigured) => (
            StatusCode::SERVICE_UNAVAILABLE,
            no_store,
            Json(json!({
                "error": "run capability signing authority is not configured",
                "code": "host_proof_unavailable"
            })),
        ),
    }
}

/// Health payload plus the verdict the probe status code is derived from.
pub(crate) async fn company_health_json(st: &ConsoleState) -> (Value, bool) {
    let Some(ref pool) = st.company_db else {
        let worker_supervision = super::worker_supervisor::health_json();
        return (
            json!({
                "service": "company-os",
                "probe_ok": false,
                "postgres_configured": false,
                "postgres_ok": false,
                "model_gateway": self::model_gateway::gateway_status_json(),
                "agent_runtime": agent_runtime::agent_runtime_status_json(),
                "worker_supervision": worker_supervision,
                "control_liveness": {"schema": super::control_liveness::CONTROL_LIVENESS_SCHEMA, "ok": false, "error": "postgres not configured"},
            }),
            false,
        );
    };
    let ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await
        .is_ok();
    let worker_supervision = super::worker_supervisor::health_json();
    // A deployment that disables every optional worker registers none; that
    // is a configuration, not a failure. Stale or stopped workers are.
    let supervision_unhealthy = worker_supervision["status"].as_str() == Some("unhealthy")
        && worker_supervision["registered_worker_count"]
            .as_u64()
            .unwrap_or(0)
            > 0;
    let probe_ok = ok && !supervision_unhealthy;
    (
        json!({
            "service": "company-os",
            "probe_ok": probe_ok,
            "postgres_configured": true,
            "postgres_ok": ok,
            "model_gateway": self::model_gateway::gateway_status_json(),
            "agent_runtime": agent_runtime::agent_runtime_status_json(),
            "worker_supervision": worker_supervision,
            "control_liveness": super::control_liveness::health_json(pool).await,
        }),
        probe_ok,
    )
}

/// `POST /api/company/companies/:company_id/runtime/v1/chat/completions`.
///
/// Every Company Runtime completion (Console chat included) executes under
/// the company LLM gateway: it opens a governed run with a sealed guardrail
/// contract, then `enter_company_llm_scope` applies the kill switch,
/// daily/monthly spend caps, the per-thread turn ceiling, and spend
/// attribution before any provider is reached. The admitted scope travels
/// inside the runtime executor so streaming turns stay covered after this
/// handler returns.
async fn post_company_runtime_chat_completion(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(mut body): Json<crate::api::openai_v1::OpenAiChatRequest>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|error| db_err("runtime chat company lookup", error))?;
    if !exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }
    let active_policy =
        super::runtime_policy_activation::active_runtime_policy_document(pool, company_id)
            .await
            .map_err(|error| db_err("runtime chat active policy lookup", error))?;
    apply_active_runtime_policy_to_agent_chat_request(
        &mut body,
        active_policy.as_ref().map(|(_, policy)| policy),
    )
    .map_err(|error| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "runtime_policy_prompt_application_failed",
                "message": error,
            })),
        )
    })?;
    let active_company_model: Option<String> =
        sqlx::query_scalar("SELECT model_id FROM company_active_model WHERE company_id=$1")
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(|error| db_err("runtime chat active model lookup", error))?;
    let surface = hsm_agent_runtime::RuntimeSurface::Console;
    let host_model_binding = crate::api::openai_v1::resolve_request_host_model_binding(
        &body,
        surface,
        active_company_model.as_deref(),
    )?
    .ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "host_model_binding_required",
                "message": "Company Runtime requires an immutable host_model_binding",
            })),
        )
    })?;
    if let Some(thread_id) = body.thread_id {
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=$1 AND company_id=$2)",
        )
        .bind(thread_id)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|error| db_err("runtime chat thread lookup", error))?;
        if !owned {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "chat thread not found for company" })),
            ));
        }
    }
    let llm_permit = st.acquire_llm_permit(company_id).await.ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "too many concurrent LLM gateway runs; retry shortly" })),
        )
    })?;
    let run_id = Uuid::new_v4();
    super::prompt_receipts::start_runtime_chat_run(
        pool,
        company_id,
        run_id,
        body.thread_id,
        &host_model_binding,
        body.effective_prompt_receipt.as_ref(),
    )
    .await
    .map_err(|error| db_err("runtime chat run start receipt", error))?;
    let gateway = match self::model_gateway::enter_company_llm_scope(
        pool,
        st.company_db_executor.as_ref(),
        company_id,
        body.thread_id,
        None,
        run_id,
        hash_bearer_for_audit(&headers),
        None,
        None,
        None,
        None,
    )
    .await
    {
        Ok(gateway) => gateway,
        Err(error) => {
            if let Err(settlement_error) =
                super::prompt_receipts::settle_runtime_chat_run(pool, company_id, run_id, "error")
                    .await
            {
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "error": "runtime_chat_settlement_failed",
                        "message": format!(
                            "company runtime gateway admission failed ({error}) and its terminal receipt failed: {settlement_error}"
                        ),
                        "run_id": run_id,
                    })),
                ));
            }
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": "llm_gateway_refused",
                    "message": error,
                    "run_id": run_id,
                })),
            ));
        }
    };
    let result = crate::api::openai_v1::chat_completions_authorized_for_company(
        body,
        surface,
        active_company_model.as_deref(),
        Some(crate::api::openai_v1::CompanyRuntimeChatScope {
            gateway,
            llm_permit,
        }),
    )
    .await;
    if result.is_err() {
        // A turn that reached the executor already settled itself; this only
        // closes a run refused before any provider call so the ledger never
        // shows a phantom live run.
        if let Err(settlement_error) =
            super::prompt_receipts::settle_runtime_chat_run(pool, company_id, run_id, "error").await
        {
            tracing::warn!(
                target: "hsm_llm_gateway",
                company_id = %company_id,
                run_id = %run_id,
                error = %settlement_error,
                "runtime chat run error settlement failed"
            );
        }
    }
    result
}

fn apply_active_runtime_policy_to_agent_chat_request(
    body: &mut crate::api::openai_v1::OpenAiChatRequest,
    policy: Option<&Value>,
) -> Result<(), String> {
    let Some(policy) = policy.filter(|policy| policy.get("prompt_program").is_some()) else {
        return Ok(());
    };
    let system_indexes = body
        .messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| (message.role == "system").then_some(index))
        .collect::<Vec<_>>();
    if system_indexes.len() != 1 {
        return Err(
            "typed RuntimePolicy requires exactly one caller-owned system Constitution".into(),
        );
    }
    let system_index = system_indexes[0];
    let protected_constitution = body.messages[system_index]
        .content
        .as_ref()
        .and_then(Value::as_str)
        .filter(|content| !content.trim().is_empty())
        .ok_or_else(|| {
            "typed RuntimePolicy requires a non-empty string system Constitution".to_owned()
        })?;
    let applied = super::runtime_policy_apply::apply_runtime_policy_prompt_to_constitution(
        Some(policy),
        "agent_chat",
        protected_constitution,
        super::runtime_policy_apply::LIVE_RUNTIME_POLICY_PROMPT_MAX_BYTES,
    )
    .map_err(|error| error.to_string())?;
    body.messages[system_index].content = Some(Value::String(applied.rendered));
    body.effective_prompt_receipt = Some(applied.receipt);
    Ok(())
}

#[cfg(test)]
mod governed_agent_chat_prompt_tests {
    use super::*;
    use serde_json::json;

    fn request(messages: Vec<(&str, Value)>) -> crate::api::openai_v1::OpenAiChatRequest {
        crate::api::openai_v1::OpenAiChatRequest {
            model: Some("test/model".into()),
            messages: messages
                .into_iter()
                .map(|(role, content)| crate::api::openai_v1::OpenAiMessage {
                    role: role.into(),
                    content: Some(content),
                })
                .collect(),
            host_model_binding: None,
            thread_id: None,
            temperature: None,
            max_tokens: None,
            top_p: None,
            stream: false,
            _user: None,
            _n: None,
            _presence_penalty: None,
            _frequency_penalty: None,
            effective_prompt_receipt: None,
        }
    }

    #[test]
    fn company_runtime_compiles_agent_chat_policy_under_the_existing_system_constitution() {
        let mut body = request(vec![
            ("system", json!("PROTECTED CORE")),
            ("user", json!("hello")),
        ]);
        let policy = json!({
            "prompt_program": {
                "schema": super::super::governed_prompt::PROMPT_PROGRAM_SCHEMA,
                "layers": [
                    {"kind":"task", "version":"task-v1", "content":"TASK"},
                    {"kind":"company", "version":"company-v2", "content":"COMPANY"}
                ]
            }
        });

        apply_active_runtime_policy_to_agent_chat_request(&mut body, Some(&policy))
            .expect("valid governed AgentChat prompt");

        assert_eq!(
            body.messages[0].content,
            Some(json!("PROTECTED CORE\n\nCOMPANY\n\nTASK"))
        );
        let receipt = body
            .effective_prompt_receipt
            .as_ref()
            .expect("compiler receipt must travel with the request");
        receipt
            .validate_bound_prompt("agent_chat", b"PROTECTED CORE\n\nCOMPANY\n\nTASK")
            .expect("receipt binds the exact system message sent to the model");
    }

    #[test]
    fn company_runtime_refuses_typed_policy_without_one_string_system_constitution() {
        let policy = json!({
            "prompt_program": {
                "schema": super::super::governed_prompt::PROMPT_PROGRAM_SCHEMA,
                "layers": [
                    {"kind":"company", "version":"company-v2", "content":"COMPANY"}
                ]
            }
        });
        let mut missing = request(vec![("user", json!("hello"))]);
        assert!(
            apply_active_runtime_policy_to_agent_chat_request(&mut missing, Some(&policy)).is_err()
        );

        let mut multipart = request(vec![
            ("system", json!([{"type":"text", "text":"CORE"}])),
            ("user", json!("hello")),
        ]);
        assert!(
            apply_active_runtime_policy_to_agent_chat_request(&mut multipart, Some(&policy))
                .is_err()
        );
    }

    #[test]
    fn agent_chat_surface_is_bounded_and_excludes_nested_effect_meta_tools() {
        let mut registry = crate::tools::ToolRegistry::new_with_permissions(
            crate::tools::ToolPermissionContext::permissive(),
        );
        crate::tools::register_all_tools(&mut registry);
        let selected = agent_chat_tool_names(&registry, "list tasks and inspect workspace files");

        assert!(selected.len() <= crate::tools::MAX_MODEL_VISIBLE_TOOLS);
        assert!(selected.iter().any(|name| name == "company_list_tasks"));
        assert!(selected.iter().any(|name| name == "read"));
        for denied in AGENT_CHAT_META_TOOLS {
            assert!(!selected.iter().any(|name| name == denied));
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn enqueue_retries_publish_one_input_without_starting_a_model_run(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('agent-chat-enqueue-handler','AgentChat enqueue handler') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'enqueue-owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_agent_chat_enqueue_handler_fixture";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'enqueue-owner',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();
        let thread_id: Uuid = sqlx::query_scalar(
            "INSERT INTO chat_threads(company_id,actor) VALUES($1,'enqueue-owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/private/tmp/hsm-agent-chat-enqueue-handler"),
            Some(pool.clone()),
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "enqueue-owner".into(),
            platform_authority: false,
        };
        let mut first_input = Value::Null;
        for (expected_status, expected_retry) in
            [(StatusCode::CREATED, false), (StatusCode::OK, true)]
        {
            let response = tokio::time::timeout(std::time::Duration::from_secs(10), post_agent_chat(
                Path(company_id), State(state.clone()), headers.clone(), Extension(admission.clone()),
                Json(serde_json::from_value(json!({
                    "operation":"enqueue","thread_id":thread_id,"message":"Inspect the lease renewal",
                    "idempotency_key":"enqueue-handler-retry","actor":"forged-owner",
                })).unwrap()),
            ))
            .await
            .expect("enqueue must complete without a model provider")
            .into_response();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(status, expected_status, "{value}");
            assert_eq!(value["operation"], "enqueue");
            assert_eq!(value["thread_id"], json!(thread_id));
            assert_eq!(value["idempotent_noop"], expected_retry);
            if expected_retry {
                assert_eq!(value["input_id"], first_input);
            } else {
                first_input = value["input_id"].clone();
            }
        }
        let queued: (String, String, String) = sqlx::query_as(
            "SELECT actor,content,state FROM agent_chat_inputs WHERE company_id=$1 AND thread_id=$2",
        )
        .bind(company_id)
        .bind(thread_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            queued,
            (
                "enqueue-owner".into(),
                "Inspect the lease renewal".into(),
                "pending".into()
            )
        );
        let counts: (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM agent_chat_inputs WHERE company_id=$1), (SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='agent_chat_input_queued'), (SELECT count(*) FROM agent_runs WHERE company_id=$1)",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            counts,
            (1, 1, 0),
            "retry must preserve one queued input/receipt and invoke no model run"
        );
    }
}

#[derive(Deserialize)]
struct ListCompaniesQuery {
    /// Include rows with `lifecycle = 'fixture'`. Off by default so test
    /// fixtures never surface next to operating companies.
    #[serde(default)]
    include_fixtures: bool,
}

/// List only the companies visible to the caller (review R1).
///
/// The transport bearer alone sees none. The configured platform principal
/// sees every company; a company principal sees only its bound company.
async fn list_companies(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Query(q): Query<ListCompaniesQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let db_error = |e: sqlx::Error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    };
    if platform_read_principal(&headers).is_some() {
        let rows = sqlx::query_as::<_, CompanyRow>(
            r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                      context_markdown, webhook_url, attractor_definition,
                      minimum_viable_operating_set, created_at::text
               FROM companies
               WHERE $1::boolean OR lifecycle = 'production'
               ORDER BY display_name"#,
        )
        .bind(q.include_fixtures)
        .fetch_all(pool)
        .await
        .map_err(db_error)?;
        return Ok(Json(json!({ "companies": rows, "visibility": "platform" })));
    }
    let bound_company = headers
        .get(PRINCIPAL_COMPANY_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error": "listing companies requires a principal bound to a company or the platform principal",
                    "code": "company_list_principal_required",
                    "human_devices": "/api/company/human-access/memberships",
                })),
            )
        })?;
    require_company_member_read_principal(pool, bound_company, &headers).await?;
    // The caller is bound to this company, so fixture lifecycle does not hide it.
    let rows = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, attractor_definition,
                  minimum_viable_operating_set, created_at::text
           FROM companies
           WHERE id = $1"#,
    )
    .bind(bound_company)
    .fetch_all(pool)
    .await
    .map_err(db_error)?;
    Ok(Json(
        json!({ "companies": rows, "visibility": "principal_company" }),
    ))
}

async fn get_company(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    require_company_member_read_principal(pool, company_id, &headers).await?;
    let row = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, attractor_definition,
                  minimum_viable_operating_set, created_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(c) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    Ok(Json(json!({ "company": c })))
}

#[derive(Deserialize, Default)]
struct PatchCompanyBody {
    #[serde(default)]
    display_name: Option<String>,
    /// `None` = omit field; `Some(None)` = clear; `Some(Some(s))` = set.
    #[serde(default)]
    hsmii_home: Option<Option<String>>,
    #[serde(default)]
    context_markdown: Option<Option<String>>,
    #[serde(default)]
    attractor_definition: Option<Option<Value>>,
    #[serde(default)]
    minimum_viable_operating_set: Option<Option<Value>>,
}

async fn patch_company(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PatchCompanyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let required_scope =
        if body.attractor_definition.is_some() || body.minimum_viable_operating_set.is_some() {
            super::work_package_governance::SCOPE_POLICY
        } else {
            super::work_package_governance::SCOPE_ANY
        };
    lock_mutation_authority_tx(&mut tx, admission.company_id, required_scope).await?;
    let (actor, _) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, required_scope).await?;
    let display_name_changed = body.display_name.is_some();
    let hsmii_home_changed = body.hsmii_home.is_some();
    let context_markdown_changed = body.context_markdown.is_some();
    let attractor_definition_changed = body.attractor_definition.is_some();
    let minimum_operating_set_changed = body.minimum_viable_operating_set.is_some();
    let current = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, attractor_definition,
                  minimum_viable_operating_set, created_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(mut c) = current else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };

    if let Some(d) = &body.display_name {
        let d = d.trim();
        if d.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "display_name cannot be empty" })),
            ));
        }
        c.display_name = d.to_string();
    }
    if let Some(h) = &body.hsmii_home {
        c.hsmii_home = h
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    if let Some(cm) = &body.context_markdown {
        if let Some(text) = cm.as_ref() {
            if text.len() > MAX_COMPANY_CONTEXT_MARKDOWN_BYTES {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": format!(
                            "context_markdown exceeds max {} bytes",
                            MAX_COMPANY_CONTEXT_MARKDOWN_BYTES
                        )
                    })),
                ));
            }
        }
        c.context_markdown = cm
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    if let Some(attractor) = &body.attractor_definition {
        if let Some(value) = attractor.as_ref() {
            super::company_resilience::validate_attractor_definition(value)
                .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({"error":error}))))?;
        }
        c.attractor_definition = attractor.clone();
    }
    if let Some(minimum) = &body.minimum_viable_operating_set {
        if let Some(value) = minimum.as_ref() {
            super::company_resilience::validate_minimum_operating_set(value)
                .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({"error":error}))))?;
        }
        c.minimum_viable_operating_set = minimum.clone();
    }

    let updated = sqlx::query_as::<_, CompanyRow>(
        r#"UPDATE companies SET
               display_name = $2,
               hsmii_home = $3,
               context_markdown = $4,
               attractor_definition = $5,
               minimum_viable_operating_set = $6,
               updated_at = now()
           WHERE id = $1
           RETURNING id, slug, display_name, hsmii_home, issue_key_prefix,
                     context_markdown, webhook_url, attractor_definition,
                     minimum_viable_operating_set, created_at::text"#,
    )
    .bind(company_id)
    .bind(&c.display_name)
    .bind(&c.hsmii_home)
    .bind(&c.context_markdown)
    .bind(&c.attractor_definition)
    .bind(&c.minimum_viable_operating_set)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_updated",
        "company",
        &company_id.to_string(),
        json!({
            "schema": "company_os.company_updated.v1",
            "company_id": company_id,
            "display_name": display_name_changed,
            "hsmii_home": hsmii_home_changed,
            "context_markdown": context_markdown_changed,
            "attractor_definition": attractor_definition_changed,
            "minimum_viable_operating_set": minimum_operating_set_changed,
        }),
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({ "company": updated })))
}

#[derive(Deserialize)]
struct DeleteCompanyQuery {
    /// Must equal `companies.slug` for this id (typo guard).
    confirm_slug: String,
}

async fn delete_company(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Query(q): Query<DeleteCompanyQuery>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let confirm = q.confirm_slug.trim();
    if confirm.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "query parameter confirm_slug required; must match the workspace slug exactly",
                "example": format!("/api/company/companies/{company_id}?confirm_slug=my-workspace-slug"),
            })),
        ));
    }
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    // The erasure plan below reads the company's rows under the tenant
    // context the authority lock installs for `admission.company_id`.
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    // Deleting a company erases its data and stored bytes for good. Only an
    // owner/admin may do it: an active human owner/admin membership or the
    // operator's owner/admin principal, on the presented token. Model-driven
    // agents, workers, members and viewers are refused (audit R2).
    let token_id = governance
        .get("principal_token_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok());
    let holds_owner_authority = match token_id {
        Some(token_id) => super::http_ops::principal_holds_owner_authority_tx(
            &mut tx, company_id, token_id, &actor,
        )
        .await
        .map_err(db_err_json)?,
        None => false,
    };
    if !holds_owner_authority {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "only a company owner or admin can delete a company",
                "code": "owner_or_admin_required",
            })),
        ));
    }
    let row: Option<(String,)> = sqlx::query_as("SELECT slug FROM companies WHERE id = $1")
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    let Some((slug,)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    if slug != confirm {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "confirm_slug does not match this workspace",
                "slug": slug,
            })),
        ));
    }
    let receipt_id = record_company_deletion_receipt_tx(&mut tx, company_id, &actor, &slug)
        .await
        .map_err(db_err_json)?;
    // The cascade below removes the rows that name the company's stored
    // objects and directories; record them first, in this transaction.
    let erasure_plan = super::company_erasure::enqueue_company_erasure_tx(
        &mut tx,
        company_id,
        receipt_id,
        &super::company_erasure::configured_managed_roots(),
    )
    .await
    .map_err(db_err_json)?;
    let res = sqlx::query("DELETE FROM companies WHERE id = $1")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    if res.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    // Erase only after the deletion committed. Anything that fails now stays
    // pending in the outbox and the retention collector retries it.
    let erasure =
        match super::company_erasure::drain_configured_erasure(pool, Some(company_id)).await {
            Ok(report) => json!({
                "queued_objects": erasure_plan.queued_objects,
                "queued_directories": erasure_plan.queued_directories,
                "erased": report.erased,
                "pending": report.still_pending,
                "errors": report.errors,
            }),
            Err(error) => json!({
                "queued_objects": erasure_plan.queued_objects,
                "queued_directories": erasure_plan.queued_directories,
                "erased": 0,
                "pending": erasure_plan.queued_objects + erasure_plan.queued_directories,
                "errors": [format!("erasure drain deferred to the retention collector: {error}")],
            }),
        };
    Ok((
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "deleted_id": company_id,
            "deleted_slug": slug,
            "receipt_id": receipt_id,
            "erasure": erasure,
            "retained": super::company_erasure::retained_locations(),
        })),
    ))
}

/// Parsing the pack reads the filesystem and shells out to an upstream fetch, so it runs before
/// the transaction opens; only the roster and skill writes happen under the authority lock, and
/// they now all land in one transaction instead of leaving a half-imported roster on failure.
async fn import_paperclip_home(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let import_err = |e: anyhow::Error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    };
    let plan = paperclip_import::plan_paperclip_import(pool, company_id)
        .await
        .map_err(import_err)?;

    let mut tx = pool.begin().await.map_err(db_err_json)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let imported = paperclip_import::apply_paperclip_import_tx(&mut tx, company_id, &plan)
        .await
        .map_err(import_err)?;
    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "paperclip_home_imported",
        "company",
        &company_id.to_string(),
        json!({
            "schema": "company_os.paperclip_home_imported.v1",
            "company_id": company_id,
            "result": imported.clone(),
        }),
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(db_err_json)?;
    Ok(Json(imported))
}

#[cfg(feature = "paperclip-experiments")]
#[derive(Deserialize, Default)]
struct SyncPaperclipDrisBody {
    #[serde(default)]
    dris: Option<Vec<crate::paperclip::dri::DriEntry>>,
}

#[cfg(feature = "paperclip-experiments")]
async fn sync_paperclip_dris_post(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<SyncPaperclipDrisBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let entries: Vec<crate::paperclip::dri::DriEntry> = if let Some(d) = body.dris {
        d
    } else if let Some(ref il) = st.paperclip {
        let layer = il.lock().await;
        layer.dri_registry.all().cloned().collect()
    } else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "No in-process Paperclip layer. POST { \"dris\": … } from GET /api/paperclip/dris or run hsm_console with intelligence enabled."
            })),
        ));
    };

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let report = paperclip_sync::sync_paperclip_dris_in_tx(&mut tx, company_id, entries)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'sync', 'paperclip_dris_synced', 'company', $2, $3, 'info')"#,
    )
    .bind(company_id)
    .bind(company_id.to_string())
    .bind(SqlxJson(report.clone()))
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "ok": true, "report": report })))
}

#[derive(sqlx::FromRow, Serialize)]
struct DriAssignmentRow {
    id: Uuid,
    company_id: Uuid,
    dri_key: String,
    display_name: String,
    agent_ref: String,
    domains: Vec<String>,
    authority: SqlxJson<Value>,
    tenure_kind: String,
    valid_from: Option<chrono::DateTime<chrono::Utc>>,
    valid_until: Option<chrono::DateTime<chrono::Utc>>,
    paperclip_dri_id: Option<String>,
    created_at: String,
    updated_at: String,
}

async fn list_dri_assignments(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, DriAssignmentRow>(
        r#"SELECT id, company_id, dri_key, display_name, agent_ref, domains, authority,
                  tenure_kind, valid_from, valid_until, paperclip_dri_id,
                  created_at::text, updated_at::text
           FROM dri_assignments WHERE company_id = $1 ORDER BY dri_key"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({ "dri_assignments": rows })))
}

#[derive(Deserialize)]
struct CreateDriAssignmentBody {
    dri_key: String,
    display_name: String,
    agent_ref: String,
    #[serde(default)]
    domains: Vec<String>,
    #[serde(default)]
    authority: Value,
    #[serde(default)]
    tenure_kind: String,
    valid_from: Option<chrono::DateTime<chrono::Utc>>,
    valid_until: Option<chrono::DateTime<chrono::Utc>>,
}

async fn create_dri_assignment(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateDriAssignmentBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let key = body.dri_key.trim().to_string();
    if key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "dri_key required" })),
        ));
    }
    let name = body.display_name.trim().to_string();
    if name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "display_name required" })),
        ));
    }
    let agent = body.agent_ref.trim().to_string();
    if agent.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "agent_ref required" })),
        ));
    }
    let tk = body.tenure_kind.trim().to_ascii_lowercase();
    let tenure_kind = if tk.is_empty() {
        "persistent".to_string()
    } else {
        tk
    };
    if !matches!(tenure_kind.as_str(), "persistent" | "time_bound") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "tenure_kind must be persistent|time_bound" })),
        ));
    }

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = sqlx::query_as::<_, DriAssignmentRow>(
        r#"INSERT INTO dri_assignments (
            company_id, dri_key, display_name, agent_ref, domains, authority,
            tenure_kind, valid_from, valid_until, updated_at
        ) VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7, $8, $9, NOW())
        RETURNING id, company_id, dri_key, display_name, agent_ref, domains, authority,
                  tenure_kind, valid_from, valid_until, paperclip_dri_id,
                  created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&key)
    .bind(&name)
    .bind(&agent)
    .bind(&body.domains)
    .bind(SqlxJson(body.authority))
    .bind(&tenure_kind)
    .bind(body.valid_from)
    .bind(body.valid_until)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref d) = e {
            if d.constraint() == Some("uq_dri_assignments_company_key") {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "dri_key already exists for company" })),
                );
            }
        }
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "dri_assignment_created",
        "dri_assignment",
        &row.id.to_string(),
        json!({
            "schema": "company_os.dri_assignment_created.v1",
            "dri_key": row.dri_key.as_str(),
            "agent_ref": row.agent_ref.as_str(),
        }),
    )
    .await
    .map_err(db_err_json)?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "dri_assignment": row }))))
}

#[derive(Deserialize, Default)]
struct PatchDriAssignmentBody {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    agent_ref: Option<String>,
    #[serde(default)]
    domains: Option<Vec<String>>,
    #[serde(default)]
    authority: Option<Value>,
    #[serde(default)]
    tenure_kind: Option<String>,
    #[serde(default)]
    valid_from: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    valid_until: Option<Option<chrono::DateTime<chrono::Utc>>>,
}

async fn patch_dri_assignment(
    State(st): State<ConsoleState>,
    Path((company_id, row_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PatchDriAssignmentBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let cur = sqlx::query_as::<_, DriAssignmentRow>(
        r#"SELECT id, company_id, dri_key, display_name, agent_ref, domains, authority,
                  tenure_kind, valid_from, valid_until, paperclip_dri_id,
                  created_at::text, updated_at::text
           FROM dri_assignments WHERE id = $1 AND company_id = $2"#,
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(cur) = cur else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "dri_assignment not found" })),
        ));
    };

    let display_name = body
        .display_name
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(cur.display_name);
    let agent_ref = body
        .agent_ref
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(cur.agent_ref);
    let domains = body.domains.unwrap_or(cur.domains);
    let authority = SqlxJson(body.authority.unwrap_or_else(|| cur.authority.0.clone()));
    let tenure_kind = body
        .tenure_kind
        .as_ref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or(cur.tenure_kind.clone());
    if !matches!(tenure_kind.as_str(), "persistent" | "time_bound") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "tenure_kind must be persistent|time_bound" })),
        ));
    }
    let valid_from = body.valid_from.or(cur.valid_from);
    let valid_until = match body.valid_until {
        None => cur.valid_until,
        Some(None) => None,
        Some(Some(t)) => Some(t),
    };

    let row = sqlx::query_as::<_, DriAssignmentRow>(
        r#"UPDATE dri_assignments SET
            display_name = $3,
            agent_ref = $4,
            domains = $5,
            authority = $6::jsonb,
            tenure_kind = $7,
            valid_from = $8,
            valid_until = $9,
            updated_at = NOW()
           WHERE id = $1 AND company_id = $2
           RETURNING id, company_id, dri_key, display_name, agent_ref, domains, authority,
                     tenure_kind, valid_from, valid_until, paperclip_dri_id,
                     created_at::text, updated_at::text"#,
    )
    .bind(row_id)
    .bind(company_id)
    .bind(&display_name)
    .bind(&agent_ref)
    .bind(&domains)
    .bind(authority)
    .bind(&tenure_kind)
    .bind(valid_from)
    .bind(valid_until)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "dri_assignment_updated",
        "dri_assignment",
        &row.id.to_string(),
        json!({
            "schema": "company_os.dri_assignment_updated.v1",
            "dri_key": row.dri_key.as_str(),
        }),
    )
    .await
    .map_err(db_err_json)?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "dri_assignment": row })))
}

async fn delete_dri_assignment(
    State(st): State<ConsoleState>,
    Path((company_id, row_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let r = sqlx::query("DELETE FROM dri_assignments WHERE id = $1 AND company_id = $2")
        .bind(row_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    if r.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "dri_assignment not found" })),
        ));
    }
    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "dri_assignment_deleted",
        "dri_assignment",
        &row_id.to_string(),
        json!({
            "schema": "company_os.dri_assignment_deleted.v1",
            "dri_assignment_id": row_id,
        }),
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((
        StatusCode::OK,
        Json(json!({ "deleted": true, "id": row_id })),
    ))
}

#[derive(sqlx::FromRow, Serialize)]
struct CompanySkillRow {
    id: Uuid,
    company_id: Uuid,
    slug: String,
    name: String,
    description: String,
    body: String,
    skill_path: String,
    source: String,
    updated_at: String,
}

#[derive(Serialize)]
struct YcBenchDomainScore {
    domain: String,
    score: f64,
    matched_terms: Vec<String>,
    evidence: Vec<String>,
}

#[derive(Serialize)]
struct YcBenchAgentHint {
    id: String,
    display_name: String,
    role: String,
    matched_domains: Vec<String>,
}

#[derive(Serialize)]
struct YcBenchProfileSource {
    agent_count: usize,
    skill_count: usize,
    has_context_markdown: bool,
}

#[derive(Serialize)]
struct YcBenchBenchmarkSpecTemplate {
    labels: Value,
    setup_commands: Vec<Vec<String>>,
    command: Vec<String>,
    cwd_hint: String,
    notes: Vec<String>,
}

#[derive(Serialize)]
struct CompanyYcBenchProfile {
    company_id: Uuid,
    slug: String,
    display_name: String,
    issue_key_prefix: String,
    generated_at: String,
    source: YcBenchProfileSource,
    top_domains: Vec<String>,
    domain_scores: Vec<YcBenchDomainScore>,
    agent_hints: Vec<YcBenchAgentHint>,
    imported_skills: Vec<String>,
    strategy_summary: String,
    controller_prompt: String,
    benchmark_spec: YcBenchBenchmarkSpecTemplate,
}

const YC_BENCH_DOMAINS: &[(&str, &[&str])] = &[
    (
        "research",
        &[
            "research",
            "r&d",
            "discovery",
            "prototype",
            "experimentation",
            "roadmap",
            "strategy",
        ],
    ),
    (
        "inference",
        &[
            "inference",
            "serving",
            "customer",
            "ops",
            "latency",
            "deployment",
            "support",
            "reliability",
            "operations",
        ],
    ),
    (
        "data_environment",
        &[
            "data",
            "dataset",
            "pipeline",
            "etl",
            "environment",
            "annotation",
            "intake",
            "integration",
            "analytics",
        ],
    ),
    (
        "training",
        &[
            "training",
            "fine-tune",
            "finetune",
            "model",
            "evaluation",
            "benchmark",
            "optimizer",
            "tuning",
            "weights",
        ],
    ),
];

async fn list_company_skills(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let company_exists =
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1)")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    if !company_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }

    let rows = sqlx::query_as::<_, CompanySkillRow>(
        r#"SELECT id, company_id, slug, name, description, body, skill_path, source, updated_at::text
           FROM company_skills
           WHERE company_id = $1
           ORDER BY lower(name), lower(slug)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({ "skills": rows })))
}

fn score_domain_text(
    domain: &str,
    terms: &[&str],
    raw_text: &str,
    weight: f64,
    matched_terms: &mut std::collections::BTreeSet<String>,
    evidence: &mut Vec<String>,
) -> f64 {
    let text = raw_text.trim();
    if text.is_empty() {
        return 0.0;
    }
    let lower = text.to_lowercase();
    let mut score = 0.0;
    for term in terms {
        if lower.contains(term) {
            matched_terms.insert((*term).to_string());
            score += weight;
            if evidence.len() < 5 {
                evidence.push(format!(
                    "{domain}: {}",
                    text.chars().take(160).collect::<String>()
                ));
            }
        }
    }
    score
}

fn compute_domain_scores(
    company: &CompanyRow,
    agents: &[agents::CompanyAgentRow],
    skills: &[CompanySkillRow],
) -> Vec<YcBenchDomainScore> {
    let mut scores = Vec::new();
    for (domain, terms) in YC_BENCH_DOMAINS {
        let mut score = 0.0;
        let mut matched_terms = std::collections::BTreeSet::new();
        let mut evidence = Vec::new();

        score += score_domain_text(
            domain,
            terms,
            &format!("{} {}", company.display_name, company.slug),
            0.6,
            &mut matched_terms,
            &mut evidence,
        );
        if let Some(context) = company.context_markdown.as_deref() {
            for line in context.lines().take(36) {
                score +=
                    score_domain_text(domain, terms, line, 0.9, &mut matched_terms, &mut evidence);
            }
        }
        for agent in agents {
            score += score_domain_text(
                domain,
                terms,
                &agent.name,
                0.6,
                &mut matched_terms,
                &mut evidence,
            );
            if let Some(title) = agent.title.as_deref() {
                score +=
                    score_domain_text(domain, terms, title, 1.2, &mut matched_terms, &mut evidence);
            }
            if let Some(capabilities) = agent.capabilities.as_deref() {
                score += score_domain_text(
                    domain,
                    terms,
                    capabilities,
                    1.4,
                    &mut matched_terms,
                    &mut evidence,
                );
            }
            if let Some(briefing) = agent.briefing.as_deref() {
                for line in briefing.lines().take(10) {
                    score += score_domain_text(
                        domain,
                        terms,
                        line,
                        1.1,
                        &mut matched_terms,
                        &mut evidence,
                    );
                }
            }
        }
        for skill in skills {
            score += score_domain_text(
                domain,
                terms,
                &skill.slug,
                0.9,
                &mut matched_terms,
                &mut evidence,
            );
            score += score_domain_text(
                domain,
                terms,
                &skill.name,
                1.1,
                &mut matched_terms,
                &mut evidence,
            );
            score += score_domain_text(
                domain,
                terms,
                &skill.description,
                1.2,
                &mut matched_terms,
                &mut evidence,
            );
            for line in skill.body.lines().take(12) {
                score +=
                    score_domain_text(domain, terms, line, 0.8, &mut matched_terms, &mut evidence);
            }
        }

        scores.push(YcBenchDomainScore {
            domain: (*domain).to_string(),
            score: (score * 10.0).round() / 10.0,
            matched_terms: matched_terms.into_iter().collect(),
            evidence,
        });
    }

    scores.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.domain.cmp(&b.domain))
    });
    scores
}

fn collect_agent_hints(
    agents: &[agents::CompanyAgentRow],
    domain_scores: &[YcBenchDomainScore],
) -> Vec<YcBenchAgentHint> {
    let top_domains: Vec<String> = domain_scores
        .iter()
        .take(3)
        .map(|d| d.domain.clone())
        .collect();
    let top_terms: std::collections::BTreeMap<String, Vec<String>> = domain_scores
        .iter()
        .take(3)
        .map(|d| (d.domain.clone(), d.matched_terms.clone()))
        .collect();

    let mut hints = Vec::new();
    for agent in agents.iter().take(8) {
        let text = format!(
            "{} {} {} {}",
            agent.name,
            agent.role,
            agent.title.as_deref().unwrap_or(""),
            agent.capabilities.as_deref().unwrap_or("")
        )
        .to_lowercase();
        let mut matched_domains = Vec::new();
        for domain in &top_domains {
            if let Some(terms) = top_terms.get(domain) {
                if terms.iter().any(|term| text.contains(term)) {
                    matched_domains.push(domain.clone());
                }
            }
        }
        hints.push(YcBenchAgentHint {
            id: agent.name.clone(),
            display_name: agent.title.clone().unwrap_or_else(|| agent.name.clone()),
            role: agent.role.clone(),
            matched_domains,
        });
    }
    hints
}

fn build_yc_bench_strategy_summary(
    company: &CompanyRow,
    domain_scores: &[YcBenchDomainScore],
    skills: &[CompanySkillRow],
) -> String {
    let top_domains = domain_scores
        .iter()
        .take(2)
        .map(|d| format!("{} ({:.1})", d.domain, d.score))
        .collect::<Vec<_>>()
        .join(", ");
    let top_skills = skills
        .iter()
        .take(4)
        .map(|skill| {
            if skill.name.trim().is_empty() {
                skill.slug.clone()
            } else {
                skill.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let context_hint = company
        .context_markdown
        .as_deref()
        .and_then(|ctx| ctx.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or("Operate with disciplined capital allocation and explicit role ownership.");
    format!(
        "{} appears strongest in {}. Imported operating skills: {}. Context anchor: {}",
        company.display_name,
        top_domains,
        if top_skills.is_empty() {
            "none yet".to_string()
        } else {
            top_skills
        },
        context_hint.chars().take(220).collect::<String>()
    )
}

fn build_yc_bench_controller_prompt(
    company: &CompanyRow,
    domain_scores: &[YcBenchDomainScore],
    agents: &[agents::CompanyAgentRow],
    skills: &[CompanySkillRow],
) -> String {
    let top_domains = domain_scores
        .iter()
        .take(3)
        .map(|d| {
            format!(
                "- {}: score {:.1}, matched {}",
                d.domain,
                d.score,
                d.matched_terms.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let top_agents = agents
        .iter()
        .take(6)
        .map(|agent| {
            format!(
                "- {} ({}){}{}",
                agent.title.clone().unwrap_or_else(|| agent.name.clone()),
                agent.role,
                agent
                    .capabilities
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!(" | capabilities: {}", s.trim()))
                    .unwrap_or_default(),
                agent
                    .briefing
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!(" | briefing: {}", s.lines().next().unwrap_or("").trim()))
                    .unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let top_skills = skills
        .iter()
        .take(8)
        .map(|skill| {
            format!(
                "- {} [{}]{}",
                if skill.name.trim().is_empty() {
                    &skill.slug
                } else {
                    &skill.name
                },
                skill.slug,
                if skill.description.trim().is_empty() {
                    String::new()
                } else {
                    format!(" | {}", skill.description.trim())
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let context_excerpt = company
        .context_markdown
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(1200).collect::<String>())
        .unwrap_or_else(|| "No company-wide context markdown imported yet.".to_string());

    format!(
        "You are the CEO/controller for {} in YC-Bench.\n\
Operate like this company would operate, not like a generic startup agent.\n\n\
Top strategic domains:\n{}\n\n\
Workforce hints:\n{}\n\n\
Imported operating skills:\n{}\n\n\
Company context excerpt:\n{}\n\n\
Execution rules:\n\
- Prefer decisions aligned with the strongest domains above.\n\
- Assign work according to the imported workforce roles instead of spreading tasks blindly.\n\
- Use the skill templates as the operating playbook when deciding what to accept, dispatch, or cancel.\n\
- Protect runway and prestige together; do not chase short-term revenue that violates the company profile.\n\
- Keep a compact scratchpad of observed employee strengths and task economics.",
        company.display_name,
        top_domains,
        if top_agents.is_empty() {
            "- No imported agents yet.".to_string()
        } else {
            top_agents
        },
        if top_skills.is_empty() {
            "- No imported skills yet.".to_string()
        } else {
            top_skills
        },
        context_excerpt
    )
}

/// Loads company + workforce + skills for YC-Bench / vision alignment (same inputs as [`get_company_yc_bench_profile`]).
async fn load_yc_bench_profile_inputs(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<
    Option<(
        CompanyRow,
        Vec<agents::CompanyAgentRow>,
        Vec<CompanySkillRow>,
    )>,
    sqlx::Error,
> {
    let company = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, attractor_definition,
                  minimum_viable_operating_set, created_at::text
           FROM companies
           WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;

    let Some(company) = company else {
        return Ok(None);
    };

    let agents = sqlx::query_as::<_, agents::CompanyAgentRow>(
        r#"SELECT id, company_id, name, role, title, capabilities, reports_to, adapter_type,
                  adapter_config, budget_monthly_cents, briefing, status, sort_order,
                  created_at::text, updated_at::text
           FROM company_agents
           WHERE company_id = $1
           ORDER BY sort_order, lower(name)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let skills = sqlx::query_as::<_, CompanySkillRow>(
        r#"SELECT id, company_id, slug, name, description, body, skill_path, source, updated_at::text
           FROM company_skills
           WHERE company_id = $1
           ORDER BY lower(name), lower(slug)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    Ok(Some((company, agents, skills)))
}

/// Markdown block injected into [`crate::company_os::agents::get_task_llm_context`] so workforce LLMs see an explicit **vision alignment** summary (YC-Bench strategy parity).
///
/// Disable with `HSM_VISION_ALIGNMENT_LLM_ADDON=0` (see agents module).
pub async fn build_llm_vision_alignment_addon(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<(String, usize), sqlx::Error> {
    let Some((company, agents, skills)) = load_yc_bench_profile_inputs(pool, company_id).await?
    else {
        return Ok((String::new(), 0));
    };
    let domain_scores = compute_domain_scores(&company, &agents, &skills);
    let strategy = build_yc_bench_strategy_summary(&company, &domain_scores, &skills);
    let domains_line: String = domain_scores
        .iter()
        .filter(|d| d.score > 0.0)
        .take(4)
        .map(|d| format!("{} ({:.1})", d.domain, d.score))
        .collect::<Vec<_>>()
        .join(", ");
    let mut s = String::new();
    s.push_str("## Vision alignment (company)\n\n");
    s.push_str(
        "Ground task outputs in **Company-wide context** (above) when present. The following is the same **strategy snapshot** used for YC-Bench / marketplace profiling.\n\n",
    );
    s.push_str("### Strategy snapshot\n\n");
    s.push_str(&strategy);
    s.push_str("\n\n");
    if !domains_line.is_empty() {
        s.push_str(&format!("**Strategic domain signals:** {domains_line}\n\n"));
    }
    s.push_str(
        "**Explicit alignment:** Prefer outcomes, constraints, and vocabulary consistent with this strategy, the company’s workforce agents, and imported skill templates. If instructions conflict, defer to Company-wide context and operator-visible policies.\n\n",
    );
    const MAX: usize = 8 * 1024;
    if s.len() > MAX {
        crate::text_boundary::truncate(&mut s, MAX);
        s.push_str("\n… [truncated]\n");
    }
    let bytes = s.len();
    Ok((s, bytes))
}

async fn get_company_yc_bench_profile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let (company, agents, skills) = load_yc_bench_profile_inputs(pool, company_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "company not found" })),
            )
        })?;

    let domain_scores = compute_domain_scores(&company, &agents, &skills);
    let top_domains = domain_scores
        .iter()
        .take(3)
        .filter(|d| d.score > 0.0)
        .map(|d| d.domain.clone())
        .collect::<Vec<_>>();
    let agent_hints = collect_agent_hints(&agents, &domain_scores);
    let strategy_summary = build_yc_bench_strategy_summary(&company, &domain_scores, &skills);
    let controller_prompt =
        build_yc_bench_controller_prompt(&company, &domain_scores, &agents, &skills);
    let imported_skills = skills
        .iter()
        .take(12)
        .map(|skill| {
            if skill.name.trim().is_empty() {
                skill.slug.clone()
            } else {
                skill.name.clone()
            }
        })
        .collect::<Vec<_>>();
    let marketplace_slug = company
        .hsmii_home
        .as_deref()
        .and_then(|home| {
            home.replace('\\', "/")
                .split('/')
                .rfind(|segment| !segment.trim().is_empty())
                .map(|segment| segment.trim().to_string())
        })
        .filter(|segment| !segment.is_empty())
        .unwrap_or_else(|| company.slug.clone());

    let profile = CompanyYcBenchProfile {
        company_id: company.id,
        slug: company.slug.clone(),
        display_name: company.display_name.clone(),
        issue_key_prefix: company.issue_key_prefix.clone(),
        generated_at: chrono::Utc::now().to_rfc3339(),
        source: YcBenchProfileSource {
            agent_count: agents.len(),
            skill_count: skills.len(),
            has_context_markdown: company
                .context_markdown
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some(),
        },
        top_domains: top_domains.clone(),
        domain_scores,
        agent_hints,
        imported_skills,
        strategy_summary,
        controller_prompt,
        benchmark_spec: YcBenchBenchmarkSpecTemplate {
            labels: json!({
                "benchmark": "yc_bench",
                "company_pack": company.slug,
                "marketplace_slug": marketplace_slug,
                "workspace_slug": company.slug,
                "workspace_name": company.display_name,
                "top_domains": top_domains,
            }),
            setup_commands: vec![vec!["uv".into(), "sync".into()]],
            command: vec![
                "uv".into(),
                "run".into(),
                "yc-bench".into(),
                "run".into(),
                "--model".into(),
                "YOUR_MODEL".into(),
                "--seed".into(),
                "1".into(),
                "--config".into(),
                "medium".into(),
            ],
            cwd_hint: "/ABS/PATH/TO/yc-bench".to_string(),
            notes: vec![
                "Inject controller_prompt into your YC-Bench wrapper or model system prompt."
                    .to_string(),
                "Run the same seed and config across marketplace companies for head-to-head comparison."
                    .to_string(),
                "Persist labels.company_pack so marketplace overlays can attribute scores to the source company."
                    .to_string(),
            ],
        },
    };

    Ok(Json(json!({ "profile": profile })))
}

/// Static catalog of Company OS HTTP routes. `{company_id}` / `{task_id}` are placeholders.
fn company_os_api_catalog_endpoints() -> Value {
    let endpoints = json!([
        { "scope": "company", "methods": ["GET", "PATCH", "DELETE"], "path": "/api/company/companies/{company_id}?confirm_slug=", "summary": "Company record; PATCH updates context_markdown, display_name, hsmii_home; DELETE removes workspace and cascades (confirm_slug must match slug)" },
        { "scope": "company", "methods": ["GET", "PUT"], "path": "/api/company/companies/{company_id}/document-profile", "summary": "Resolved company branding and invoice format; named companies get the Gestion Velora baseline adapted to their identity, with governed overrides taking precedence" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/packs", "summary": "List or install immutable universal Company OS pack versions with host-owned activation and bounded redacted content" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/packs/resolve?task=", "summary": "Deterministically resolve the active company pack context for a task; diagnostic only, no execution" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/api-catalog", "summary": "Discovery: this list + company" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/import-paperclip-home", "summary": "Import pack agents + nested skills/**/SKILL.md; merges HSM_SKILL_EXTERNAL_DIRS (e.g. hermes-agent/skills) then pack overrides by slug" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/workspace/list?path=", "summary": "List files/dirs under hsmii_home (relative path); Paperclip pack browser" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/mkdir", "summary": "Create directory tree JSON body { path } under hsmii_home (mkdir -p)" },
        { "scope": "company", "methods": ["GET", "PUT", "DELETE"], "path": "/api/company/companies/{company_id}/workspace/file?path=", "summary": "Read (UTF-8 text or base64+binary), write, or delete a file under hsmii_home" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/workspace/file/raw?path=", "summary": "Path-safe inline raw file response for PDF/DOCX/image viewer URLs" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/file/delete", "summary": "Delete file JSON body { path } — use when DELETE returns 405 via proxy" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/file/trash", "summary": "Move file to .recycle/ (soft delete) JSON body { path }" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/file-leases/ensure", "summary": "Dev-session file leases: renew-or-acquire exclusive leases under checkouts/<key>/ for one Claude/Codex session; conflicts name the holder. Body { harness, session_id, paths, ttl_seconds }" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/file-leases/release-session", "summary": "Release every dev-session file lease the session holds. Body { harness, session_id }" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workspace/upload?dir=&auto_index=", "summary": "Multipart file upload under hsmii_home; optional auto_index queues memory ingest (PDF text via pdftotext)" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/workspace/colgrep", "summary": "Company-scoped workspace search and bounded cited agent research over hsmii_home" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/workspace/document-parse", "summary": "OfficeMD/LiteParse document text preview (required CLIs on hsm_console host)" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/dri-assignments", "summary": "List / create org-level DRI assignments" },
        { "scope": "company", "methods": ["PATCH", "DELETE"], "path": "/api/company/companies/{company_id}/dri-assignments/{row_id}", "summary": "Update or delete a DRI assignment row" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/skills", "summary": "Imported skill templates saved from pack skills/<slug>/SKILL.md files" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/shared-packages", "summary": "Shared Capability Package catalog: immutable skill/workflow manifests plus company-wide install state" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/shared-packages/active", "summary": "Resolve the exact active company-wide package for agent execution" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/shared-packages/publish", "summary": "Publish a governed immutable package from an executable Company Skill and optional promoted Workflow Definition" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/shared-packages/{package_id}/install", "summary": "Install or disable a package for all active company agents" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/skills/bank", "summary": "Skill bank: current company skills, agent-linked usage, and recommended skills used in other companies" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/skills/agentskills/export", "summary": "Export company skill bank in agentskills.io-compatible bundle format with provenance" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/skills/agentskills/import", "summary": "Import agentskills.io-compatible bundle with overwrite/dry-run controls and provenance preservation" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/migrations/legacy-agent-data", "summary": "Migrate legacy agent data (skills, memories, allowlists) with dry-run first pattern" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/context-repo/contract?session_key=", "summary": "Context repository layout contract (manifest, INDEX, notes/) under hsmii_home/context-repos" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/context-repo/ensure", "summary": "Create context-repo dirs + default manifest.json and INDEX.md" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/context-repo/publish", "summary": "Publish context repo snapshot into shared memory (hybrid retrieval) with governance + supersedes chain" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/context-repo/rollback", "summary": "Rollback a context-repo publish (restore previous memory head)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/context-repo/publishes?session_key=", "summary": "List context-repo publishes for a session" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/skills/bootstrap/prune", "summary": "Disable or prune auto-bootstrapped Hermes packs by provenance source/pack" },
        { "scope": "company", "methods": ["GET", "PUT", "DELETE"], "path": "/api/company/companies/{company_id}/credentials", "summary": "Store masked company credentials for operator-connected services and MCP-style tools" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/browser/providers", "summary": "Cloud-browser and provider status surface (Firecrawl, Browserbase, Browser Use, xAI)" },
        { "scope": "company", "methods": ["GET", "PUT"], "path": "/api/company/companies/{company_id}/thread-sessions", "summary": "List or upsert shared thread sessions for multi-operator context handoff" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/thread-sessions/{session_key}/join", "summary": "Join shared thread session participant list" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/yc-bench-profile", "summary": "Deterministic YC-Bench controller profile derived from company context, workforce agents, and imported skills" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/export", "summary": "Export bundle JSON" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/spend/summary", "summary": "Spend rollup" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/governance/events", "summary": "List / append governance events" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/policies/rules", "summary": "Policy rules" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/policies/evaluate", "summary": "Evaluate policy for an action" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/goals", "summary": "Goals tree" },
        { "scope": "company", "methods": ["PATCH"], "path": "/api/company/companies/{company_id}/goals/{goal_id}", "summary": "Update goal" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/decision-episodes", "summary": "Authenticated decision list and idempotent sealed-context creation" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/decision-episodes/{episode_id}", "summary": "Authenticated replay-verified Decision Story source" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/decision-episodes/{episode_id}/commands", "summary": "Authenticated idempotent event append with refusal and governance receipts" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/decision-episodes/outcome-requests", "summary": "List or materialize due requests for accountable outcome evidence" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/decision-episodes/{episode_id}/outcomes", "summary": "Append a provenance-bearing outcome observation without manufacturing settlement" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/decision-episodes/{episode_id}/executions", "summary": "Bind a resolved decision to an existing canonical command receipt or replay-verified tool execution without granting authority" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/decision-episodes/{episode_id}/settlements", "summary": "Bind settlement derived from authoritative governed tool evidence; callers cannot assert the disposition" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/decision-episodes/{episode_id}/story", "summary": "Read the decision, intervention, execution, settlement, outcome, and learning story" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/intelligence/summary", "summary": "Per-company intelligence: goals/tasks/spend/workforce + workflow feed (governance_events)" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/projects", "summary": "Paperclip-style project containers for tasks" },
        { "scope": "company", "methods": ["PATCH"], "path": "/api/company/companies/{company_id}/projects/{project_id}", "summary": "Update project" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/issue-labels", "summary": "Company catalog for task labels (capability_refs kind=label)" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/issue-labels/seed-defaults", "summary": "Idempotent starter label set for the company" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/agent-runs", "summary": "List / create agent execution runs (optional external_run_id idempotency)" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/traces/query", "summary": "Read-only, tenant-scoped, bounded PPL query over the disposable OpenSearch span projection" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-chat", "summary": "AgentChat: operation=enqueue persists an input; operation=obtain responds to queued inputs; legacy messages remain immediate" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/companion-history", "summary": "Authenticated companion transcript open, append, and bounded context retrieval" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/companion-history/zoom", "summary": "Principal-scoped, read-only companion history: list readable threads, overview, zoom a summary node or turn range, or full-text search" },
        { "scope": "company", "methods": ["GET", "PATCH"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}", "summary": "Get run + feedback timeline; patch status/summary/meta" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/verify", "summary": "Verify the run projection against its immutable lifecycle replay" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/host-model-binding", "summary": "Authenticated first-wins handoff of the host-selected immutable model binding" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/control", "summary": "Authenticated typed runtime control; bounded context/MCP inspection plus explicit refusals for unavailable live effects" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/execution-events", "summary": "Append or page company-scoped run events; GET supports an inclusive through_seq bound and metadata-only high-water reads" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/execution-events/v2", "summary": "Append a validated provider-neutral runtime_event.v2 envelope" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/operator-utilities", "summary": "Server-authored doctor/status/usage/cost/mcp/context/stats utility map" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/story", "summary": "Bounded server-authoritative run story: frames, events, spend, approvals, waits, snapshots, rewind, forks, artifacts, blockers, and legal actions" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/surfaces", "summary": "List durable run Surfaces or publish a validated hsm.company_os.surface.v0 document" },
        { "scope": "company", "methods": ["GET", "PUT"], "path": "/api/company/companies/{company_id}/surfaces/{surface_id}", "summary": "Read or revision-guarded replace of one company-scoped Surface" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/surfaces/events", "summary": "Replay the ordered, append-only Surface event cursor" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/surfaces/compact", "summary": "Governed event compaction that retains idempotency results and publishes snapshot recovery" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/surfaces/stream", "summary": "Authenticated replayable Surface event stream; access is rechecked for each batch" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/surfaces/{surface_id}/events", "summary": "Append an idempotent, revision-bound typed Surface interaction; submit queues existing AgentChat input" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/session", "summary": "Canonical read-only session identity, resume/checkpoint state, model binding, fork lineage, and receipt references" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/workflow-approvals", "summary": "Authenticated approval inbox with decision envelopes and receipts" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/workflow-approvals/{approval_id}/decision", "summary": "Apply an authenticated approval decision bound to the current decision envelope" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/approval-requests/{approval_id}/decision", "summary": "Owner/admin human decision for resilience policy activation requests" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/operator/{utility}", "summary": "Read-only operator utilities: doctor, status, usage, cost, mcp, context (with run_id), and stats" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/operational-health", "summary": "Tenant-authorized tool discovery and OAuth refresh health with source coverage and explicit unavailable measurements" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/mcp/connectors", "summary": "Redacted MCP connector lifecycle, capabilities, OAuth, resources, prompts, and elicitation status" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/mcp/connectors/{connector_id}", "summary": "Redacted MCP connector status and capabilities" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/mcp/connectors/{connector_id}/resources", "summary": "Governed MCP resource projection" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/mcp/connectors/{connector_id}/prompts", "summary": "Governed MCP prompt projection" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/mcp/connectors/{connector_id}/lifecycle", "summary": "Governed MCP enable/disable/OAuth begin; reconnect refuses without a live transport executor" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/mcp/connectors/{connector_id}/elicitation", "summary": "Authenticated MCP elicitation response seam with typed refusal when no live session is attached" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/blob-artifacts", "summary": "Tenant-authorized indexed artifact list (retention-aware)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/blob-artifacts/{artifact_id}/content", "summary": "Tenant-authorized, digest-verified artifact bytes" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/workflow-frames/timeline", "summary": "Frame-native timeline with exact checkpoint and fork lineage evidence" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/workflow-frames/diff", "summary": "Structured frame/output and broker workspace-digest diff" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/workflow-frames/{frame_id}/checkpoint", "summary": "Bind a terminal frame to exact governed rewind/snapshot evidence" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/workflow-frames/{frame_id}/successor", "summary": "Bind an admitted successor frame to an exact terminal source checkpoint" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/workflow-frames/{frame_id}/successor/prepare", "summary": "Prepare recoverable successor branches from an exact terminal frame" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/workflow-frames/{frame_id}/operations/preview", "summary": "Fail-closed rewind/fork/replay preview with typed action classifications and state effects" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/feedback", "summary": "Append human feedback on a run (optional step_index)" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/feedback/{event_id}/promote-task", "summary": "Create a task from feedback; sets spawned_task_id on the event" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/papercuts", "summary": "List recurring operational friction or append an authenticated occurrence" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/papercuts/{papercut_id}/occurrences", "summary": "Inspect immutable authenticated occurrence history for a papercut" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/papercuts/{papercut_id}/resolve", "summary": "Resolve an open papercut with a governed receipt" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/papercuts/{papercut_id}/promote-task", "summary": "Promote an open papercut into one governed task" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/rewind-points", "summary": "List proof-bearing rewind points or checkpoint a broker-owned phase boundary" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/agent-runs/{run_id}/rewind-points/{snapshot_id}/restore", "summary": "Capability-check and atomically restore a broker-owned rewind point" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{artifact_id}", "summary": "Authenticated broker-authoritative patch, changed-path, and exact-file Hashline evidence" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{artifact_id}/annotations", "summary": "Read durable redacted annotation state or author an additions-side annotation bound to immutable artifact proof; grants no approval authority" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{artifact_id}/annotations/{annotation_id}/delivery", "summary": "Link one submitted annotation to an exact canonical channel recipient; idempotent and annotation-only" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/review-annotations/{annotation_id}", "summary": "Resolve a reference as the exact annotation author or intended delivery recipient" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/review-annotations/{annotation_id}/ack", "summary": "Record the intended recipient acknowledgement through the canonical channel ledger" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/memory", "summary": "Company shared / agent-scoped memory: hybrid FTS + vector + recency (RRF), optional Ollama embed + HTTP rerank when q= set; see HSM_MEMORY_* env" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/export.md", "summary": "Export shared memories as SHARED_MEMORY_INDEX.md markdown" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/{memory_id}/delete", "summary": "Delete memory entry (POST alias when DELETE is blocked)" },
        { "scope": "company", "methods": ["PATCH", "DELETE"], "path": "/api/company/companies/{company_id}/memory/{memory_id}", "summary": "Update or delete memory entry" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/ingest/web", "summary": "Queue web ingest into memory_artifacts + memory_chunks + canonical company_memory_entries" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/ingest/file", "summary": "Queue file ingest (text, markdown, json, csv, html, pdf via pdftotext + OCR for scans, optional extracted_text override)" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/ingest/audio", "summary": "Queue audio transcript ingest into multimodal memory substrate" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/ingest/image", "summary": "Queue image OCR/caption ingest into multimodal memory substrate" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/artifacts", "summary": "List artifact ingest jobs and statuses (queued, extracting, chunked, indexed, retry_waiting, dead_letter)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/artifacts/{artifact_id}", "summary": "Inspect one artifact plus its chunks" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/memory/artifacts/{artifact_id}/retry", "summary": "Retry failed or dead-letter artifact ingest" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/{memory_id}/inspect", "summary": "Memory inspector: canonical node + artifacts + chunks + lineage" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/{memory_id}/export-jsonld", "summary": "Export memory entry + memory_edges as canonical JSON-LD (@context v1)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/retrieval-debug?q=", "summary": "Run chunk-level retrieval with graph/time filters and matched_via debug output" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/memory/metrics", "summary": "Memory ingest and retrieval-readiness metrics" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/tasks", "summary": "List / create tasks (optional capability_refs[])" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/tasks/{task_id}", "summary": "Read one canonical task and its run snapshot" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/verify", "summary": "Verify task state, metadata, context, operational, and run-snapshot projections against immutable replay" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/tasks/queue", "summary": "Filtered task queue (tabs)" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/spawn-rules", "summary": "Spawn rules" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/spawn-subagents", "summary": "Spawn subtasks from rules" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/handoffs", "summary": "Task handoffs" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/improvement-runs", "summary": "Improvement runs" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/go-live-checklist", "summary": "Go-live checklist" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/go-live-checklist/seed", "summary": "Seed checklist items" },
        { "scope": "company", "methods": ["GET", "POST"], "path": "/api/company/companies/{company_id}/agents", "summary": "Workforce agents registry" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/org", "summary": "Org chart" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/agents/{agent_id}/inventory", "summary": "Agent roster skill refs, resolved company_skills, full company skill catalog, Markdown instruction files under agents/<name>/" },
        { "scope": "company", "methods": ["PATCH", "DELETE"], "path": "/api/company/companies/{company_id}/agents/{agent_id}", "summary": "Update or delete agent row (delete clears direct reports’ manager link)" },
        { "scope": "task", "methods": ["PATCH"], "path": "/api/company/tasks/{task_id}/context", "summary": "Task specification, workspace_attachment_paths, capability_refs (skill/sop/tool/pack/agent links)" },
        { "scope": "task", "methods": ["PATCH"], "path": "/api/company/tasks/{task_id}/sla", "summary": "Task SLA fields" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/decision", "summary": "Policy decision on task" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/requires-human", "summary": "Set or clear requires_human (human inbox)" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/checkout", "summary": "Lease task to an agent ref" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/release", "summary": "Release checkout" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/run-telemetry", "summary": "Append run snapshot / log tail" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/stigmergic-note", "summary": "Append task handoff note (context_notes); shown in llm-context" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/harness-overlay", "summary": "Apply or clear reversible continual-harness overlay on context_notes (llm-context)" },
        { "scope": "task", "methods": ["GET", "POST"], "path": "/api/company/tasks/{task_id}/context-packets", "summary": "Create or read the latest durable, digest-bound handoff context packet" },
        { "scope": "task", "methods": ["GET"], "path": "/api/company/companies/{company_id}/tasks/{task_id}/context-projection.md", "summary": "Generate an authenticated, read-only Markdown review projection from canonical Postgres rows; Git is operator review only" },
        { "scope": "task", "methods": ["POST"], "path": "/api/company/tasks/{task_id}/evidence-packets", "summary": "Record a typed verification/evidence packet in the governance ledger" },
        { "scope": "task", "methods": ["GET"], "path": "/api/company/tasks/{task_id}/company", "summary": "Minimal task-to-company ownership binding for authenticated server proxy decisions" },
        { "scope": "task", "methods": ["GET"], "path": "/api/company/tasks/{task_id}/llm-context", "summary": "LLM: company context + resolved universal pack context + document branding/invoice profile + vision alignment + shared memories + task spec/attachments + agent profile" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/promote/roodb-skills", "summary": "Promote RooDB skills into company_memory_entries with provenance audit" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/promote/ladybug-bundle", "summary": "Import Ladybug beliefs/skills bundle into company_memory_entries" },
        { "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/promote/rollback/{promotion_id}", "summary": "Rollback a promotion (deletes target row, marks rolled_back)" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/promotions", "summary": "List store promotion audit trail (RooDB/Ladybug → Postgres)" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/health", "summary": "Postgres connectivity" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/host-proof", "summary": "Sign a client nonce with the run capability key so clients verify the host before sending credentials" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/import", "summary": "Import company bundle" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/task-handoffs/{handoff_id}/review", "summary": "Review handoff" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/task-handoffs/{handoff_id}/actions/token", "summary": "Issue signed approval action tokens for chat buttons" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/task-handoffs/actions/verify", "summary": "Verify signed approval action and apply handoff decision" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/runtime/activity", "summary": "Runtime activity heartbeat for smart inactivity timeouts" },
        { "scope": "company", "methods": ["GET"], "path": "/api/company/companies/{company_id}/runtime/events/stream", "summary": "SSE stream of this company's live runtime events (company read principal required)" },
        { "scope": "global", "methods": ["GET"], "path": "/api/company/runtime/portability-matrix", "summary": "Terminal backend portability matrix (local/docker/ssh/daytona/modal/singularity) with hibernation hints" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/improvement-runs/{run_id}/decision", "summary": "Decision on improvement run" },
        { "scope": "global", "methods": ["POST"], "path": "/api/company/go-live-checklist/{item_id}/complete", "summary": "Complete checklist item" }
    ]);
    // Plugin routes: listed only when the Paperclip experiment is compiled in,
    // so the catalog never advertises a route this binary does not serve.
    #[cfg(feature = "paperclip-experiments")]
    let endpoints = {
        let mut endpoints = endpoints;
        if let Some(list) = endpoints.as_array_mut() {
            list.push(json!({ "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/sync/paperclip-goals", "summary": "Upsert in-memory Paperclip goals into Postgres goals (paperclip_goal_id); optional JSON body { goals }" }));
            list.push(json!({ "scope": "company", "methods": ["POST"], "path": "/api/company/companies/{company_id}/sync/paperclip-dris", "summary": "Upsert Paperclip dri_registry into dri_assignments; optional JSON body { dris }" }));
        }
        endpoints
    };
    endpoints
}

async fn company_api_catalog(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let row = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, attractor_definition,
                  minimum_viable_operating_set, created_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(c) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    Ok(Json(json!({
        "api_version": "1",
        "kind": "company-os.company-api",
        "description": "This workspace is a namespaced HTTP API. All company-scoped routes live under /api/company/companies/{company_id}/…; task-scoped routes use /api/company/tasks/{task_id}/… (tasks carry their own company_id).",
        "company": c,
        "base_path": format!("/api/company/companies/{company_id}"),
        "interface_model": company_os_interface_model(),
        "endpoints": company_os_api_catalog_endpoints(),
    })))
}

/// Product thesis for agents and integrators: company-as-algorithm, API-first, funnel as control surface.
fn company_os_interface_model() -> Value {
    json!({
        "version": 2,
        "thesis": [
            "The primary interface to a company is an API consumed by agents; people connect to the company through those agents.",
            "The funnel is an algorithm: who controls the funnel shapes operational reality; algorithmic mediation means consensus is not automatic—govern who manages which decision points.",
            "The company is a graph of algorithms (policies, tasks, goals, spawn rules, handoffs, spend, SOPs); leadership transparency is documentation plus visualization of workflows.",
            "Target: dozens of explicit decision points, every tool and branch visible—20+ algorithmic decisions across the graph, not a black box.",
            "Humans write the rules; AIs execute within them. Prefer versioned control planes over opaque retraining (Meta-Harness direction: policy/version history as steering)."
        ],
        "operating_model": {
            "ai_managed_sops": "Standard operating procedures are machine-checkable; a human layer sets intent and exceptions, a SOP layer encodes procedure, an AI execution layer runs steps within guardrails.",
            "three_layers": {
                "human_layer": "Sets goals, approves exceptions, owns policy change and accountability.",
                "sop_layer": "Structured procedures, checklists, and eligibility encoded for automation.",
                "ai_execution_layer": "Agents and jobs that call tools under permissions, triggers, and guardrails."
            },
            "seven_department_functions": [
                "procurement",
                "sales",
                "marketing",
                "engineering",
                "product_management",
                "security",
                "security_operations_center"
            ],
            "note": "Departments are first-class algorithm bundles (policies + tasks + tools + metrics), not only org-chart labels."
        },
        "control_plane_elements": {
            "trigger_conditions": "What starts a run, escalates, or spawns work (rules, webhooks, schedules—partially in spawn rules and jobs today).",
            "decision_tree": "Branching outcomes from policy evaluation, task decision_mode, and governance choices.",
            "tool_permissions": "Which identities may invoke which capabilities; maps to checkout, policy rules, and future scoped API keys.",
            "guardrails": "Blocked / admin_required modes, budgets, SLA escalation, improvement-run gates.",
            "success_metrics": "Spend rollups, task throughput, improvement metrics—extend per department bundle.",
            "version_history": "Immutable governance events + export bundles; explicit versioning of rules/contracts preferred over silent model retraining."
        },
        "meta_harness": {
            "principle": "Control replaces retraining: steer behavior with documented rule and contract versions rather than only updating weights.",
            "direction": "Tie Meta-Harness-style loops to versioned artifacts (policies, SOPs, handoff contracts) and auditable decisions."
        },
        "decision_surface_today": {
            "policy_rules": "risk bands and decision_mode (auto / admin_required / blocked) per action type",
            "task_decisions": "POST /tasks/{id}/decision updates decision_mode with actor + reason",
            "task_states_and_queue": "queue views (overdue, waiting_admin, pending_approvals, blocked, …)",
            "checkout_and_sla": "checkout lease, SLA patch, escalation jobs",
            "governance_events": "append-only audit stream for human and system actions",
            "improvement_runs_and_handoffs": "contracted review loops",
            "spend_summary": "cost visibility; budget fields on workforce agents",
            "company_context_markdown": "PATCH /companies/{id} with context_markdown (e.g. declaration excerpts, fee tables); GET /tasks/{task_id}/llm-context prepends it before the matched workforce agent profile"
        },
        "transparency_today": [
            "This api-catalog and endpoint list",
            "GET export bundle and governance events",
            "Task list + goal tree + (UI) console charts",
            "Run telemetry snapshots on tasks"
        ],
        "north_star": {
            "department_algorithm_bundles": "Each of the seven functions has a defined policy+task+tool+metric surface in the API.",
            "decision_point_inventory": "Enumerate 20+ decision types with owners and endpoints.",
            "workflow_graph": "Live graph visualization of the company algorithm",
            "sop_as_code": "SOPs versioned alongside policies; AI execution only inside declared permissions"
        }
    })
}

#[derive(sqlx::FromRow, Serialize, Clone)]
struct CompanyRow {
    id: Uuid,
    slug: String,
    display_name: String,
    hsmii_home: Option<String>,
    issue_key_prefix: String,
    context_markdown: Option<String>,
    webhook_url: Option<String>,
    attractor_definition: Option<Value>,
    minimum_viable_operating_set: Option<Value>,
    created_at: String,
}

#[derive(Deserialize)]
struct CreateCompanyBody {
    slug: String,
    display_name: String,
    #[serde(default)]
    hsmii_home: Option<String>,
    /// `"fixture"` marks the row disposable so it never lists beside operating
    /// companies. Smoke and proof scripts that run against the runtime database
    /// must set this. Defaults to `"production"`.
    #[serde(default)]
    lifecycle: Option<String>,
}

async fn create_company(
    State(st): State<ConsoleState>,
    Json(body): Json<CreateCompanyBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let slug = body.slug.trim().to_string();
    let display_name = body.display_name.trim().to_string();
    if slug.is_empty() || display_name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "slug and display_name required" })),
        ));
    }
    let prefix = derive_issue_key_prefix(&slug);
    let lifecycle = body.lifecycle.as_deref().unwrap_or("production").trim();
    if !matches!(lifecycle, "production" | "fixture") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "lifecycle must be 'production' or 'fixture'" })),
        ));
    }
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let row: Result<CompanyRow, sqlx::Error> = sqlx::query_as::<_, CompanyRow>(
        r#"INSERT INTO companies (slug, display_name, hsmii_home, issue_key_prefix, lifecycle)
           VALUES ($1, $2, $3, $4, $5)
           RETURNING id, slug, display_name, hsmii_home, issue_key_prefix,
                     context_markdown, webhook_url, attractor_definition,
                     minimum_viable_operating_set, created_at::text"#,
    )
    .bind(&slug)
    .bind(&display_name)
    .bind(&body.hsmii_home)
    .bind(&prefix)
    .bind(lifecycle)
    .fetch_one(&mut *tx)
    .await;
    match row {
        Ok(c) => {
            // The company row now exists in this transaction, so bind the
            // signed tenant context before authority bootstrap fires any
            // replay/event triggers.
            sqlx::query("SELECT company_set_tenant_context($1)")
                .bind(c.id)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": format!("company tenant context failed: {e}") })),
                    )
                })?;
            let governance = super::work_package_api::bootstrap_owner_principal_in_tx(
                &mut tx, c.id, true,
            )
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("company identity bootstrap failed: {e}") })),
                )
            })?;
            tx.commit().await.map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
            let bootstrap =
                match bootstrap_company_skills(pool, c.id, &c.slug, &c.display_name, None).await {
                    Ok(imported) => json!({ "imported": imported, "governance": governance }),
                    Err(e) => json!({
                        "governance": governance,
                        "error": format!("skills bootstrap failed and may be partial: {e}")
                    }),
                };
            Ok((
                StatusCode::CREATED,
                Json(json!({
                    "company": c,
                    "bootstrap": bootstrap
                })),
            ))
        }
        Err(sqlx::Error::Database(d)) if d.code().as_deref() == Some("23505") => Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "slug already exists" })),
        )),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )),
    }
}

pub(crate) fn derive_issue_key_prefix(slug: &str) -> String {
    let s: String = slug
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect::<String>()
        .to_ascii_uppercase();
    if s.len() >= 2 {
        s
    } else {
        "TSK".to_string()
    }
}

fn repo_root_guess() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn collect_skill_markdowns(root: &StdPath, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_skill_markdowns(&p, out);
            continue;
        }
        let is_skill = p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("SKILL.md"))
            .unwrap_or(false);
        if is_skill {
            out.push(p);
        }
    }
}

fn skill_slug_from_path(path: &StdPath) -> String {
    let mut parts = Vec::new();
    for c in path.components() {
        let s = c.as_os_str().to_string_lossy();
        if s == "hermes-main" {
            parts.clear();
            continue;
        }
        if s.eq_ignore_ascii_case("SKILL.md") {
            break;
        }
        parts.push(s.to_string());
    }
    parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
        .to_ascii_lowercase()
}

fn title_desc_from_body(slug: &str, body: &str) -> (String, String) {
    let title = body
        .lines()
        .find_map(|line| {
            line.strip_prefix("# ")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            slug.rsplit('/')
                .next()
                .unwrap_or("Hermes Skill")
                .replace('-', " ")
        });
    let description = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("Bootstrapped Hermes skill")
        .to_string();
    (title, description)
}

fn business_model_from_hints(slug: &str, display_name: &str, vertical: Option<&str>) -> String {
    let combined = format!(
        "{} {} {}",
        slug.to_ascii_lowercase(),
        display_name.to_ascii_lowercase(),
        vertical.unwrap_or("").to_ascii_lowercase()
    );
    if combined.contains("commerce") || combined.contains("ecom") || combined.contains("shop") {
        return "commerce".to_string();
    }
    if combined.contains("content") || combined.contains("creator") || combined.contains("media") {
        return "content".to_string();
    }
    if combined.contains("saas") || combined.contains("software") {
        return "saas".to_string();
    }
    "services".to_string()
}

fn bootstrap_pack_for_skill(slug: &str, business_model: &str) -> Option<&'static str> {
    let category = slug.split('/').next().unwrap_or("");
    let core = [
        "mcp",
        "email",
        "research",
        "productivity",
        "software-development",
    ];
    if core.contains(&category) {
        return Some("core");
    }
    if (business_model == "commerce" || business_model == "content") && category == "social-media" {
        return Some("growth");
    }
    if (business_model == "commerce" || business_model == "content")
        && (category == "media"
            || (category == "creative" && (slug.contains("video") || slug.contains("youtube"))))
    {
        return Some("video");
    }
    None
}

fn repo_skill_path(slug: &str) -> PathBuf {
    repo_root_guess().join("skills").join(slug).join("SKILL.md")
}

fn web_clone_bootstrap_contract() -> (Value, Value, Vec<String>, Value, Value) {
    (
        json!({
            "contract_version": super::company_skills::COMPANY_SKILL_CONTRACT_VERSION,
            "capability": "website_reconstruction",
            "evidence_first": true,
            "publication": "human_gated",
            "source_license_review": "required",
            "trust_state": "reviewed",
            "enabled": true,
        }),
        json!([
            {"permission": "workspace_read", "required": true},
            {"permission": "workspace_write", "required": true},
            {"permission": "network_read", "required": true},
            {"permission": "browser_visible_capture", "required": true},
            {"permission": "external_publish", "required": false},
        ]),
        vec!["read".into(), "bash".into(), "write".into(), "edit".into()],
        json!([
            {"kind": "clone_project", "required": true},
            {"kind": "source_license_notes", "required": true},
            {"kind": "recon_evidence", "required": true},
            {"kind": "clone_report", "required": false},
            {"kind": "clone_audit", "required": false},
        ]),
        json!([{
            "fixture_id": "web-clone-source-first",
            "prompt": "Clone a public website into a task-scoped local workspace.",
            "acceptance": {
                "requires_source_or_runtime_evidence": true,
                "requires_license_review": true,
                "requires_human_gate_before_publish": true,
            }
        }]),
    )
}

async fn bootstrap_web_clone_skill_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let web_clone_path = repo_skill_path("web-clone");
    let Ok(raw) = std::fs::read_to_string(&web_clone_path) else {
        return Ok(false);
    };
    let (metadata, permissions, required_tools, expected_artifacts, eval_fixtures) =
        web_clone_bootstrap_contract();
    let result = sqlx::query(
        r#"INSERT INTO company_skills
           (company_id, slug, name, description, body, skill_path, source,
            contract_version, version, owner_ref, metadata, permissions,
            required_tools, expected_artifacts, eval_fixtures,
            governance_class, lifecycle, import_format)
           VALUES ($1, 'web-clone', 'Web Clone',
                   'Source-first website cloning and reconstruction with browser evidence.',
                   $2, $3, 'company_os_bootstrap:web-clone',
                   $4, '0.1.0-imported', 'company_os', $5, $6, $7, $8, $9,
                   'human_gated', 'imported', 'repo_skill')
           ON CONFLICT (company_id, slug) DO UPDATE
           SET name = EXCLUDED.name,
               description = EXCLUDED.description,
               body = EXCLUDED.body,
               skill_path = EXCLUDED.skill_path,
               source = EXCLUDED.source,
               contract_version = EXCLUDED.contract_version,
               version = EXCLUDED.version,
               owner_ref = EXCLUDED.owner_ref,
               metadata = EXCLUDED.metadata,
               permissions = EXCLUDED.permissions,
               required_tools = EXCLUDED.required_tools,
               expected_artifacts = EXCLUDED.expected_artifacts,
               eval_fixtures = EXCLUDED.eval_fixtures,
               governance_class = CASE
                   WHEN company_skills.lifecycle = 'promoted'
                   THEN company_skills.governance_class
                   ELSE EXCLUDED.governance_class
               END,
               import_format = EXCLUDED.import_format,
               updated_at = NOW()
           WHERE company_skills.lifecycle <> 'promoted'"#,
    )
    .bind(company_id)
    .bind(raw)
    .bind(web_clone_path.to_string_lossy().to_string())
    .bind(super::company_skills::COMPANY_SKILL_CONTRACT_VERSION)
    .bind(SqlxJson(metadata))
    .bind(SqlxJson(permissions))
    .bind(required_tools)
    .bind(SqlxJson(expected_artifacts))
    .bind(SqlxJson(eval_fixtures))
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub(crate) async fn ensure_web_clone_skill(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let imported = bootstrap_web_clone_skill_tx(&mut tx, company_id).await?;
    tx.commit().await?;
    Ok(imported)
}

pub(crate) async fn bootstrap_company_skills(
    pool: &PgPool,
    company_id: Uuid,
    company_slug: &str,
    display_name: &str,
    vertical_hint: Option<&str>,
) -> Result<usize, sqlx::Error> {
    let business_model = business_model_from_hints(company_slug, display_name, vertical_hint);
    let root = repo_root_guess().join(".claude/skills/hermes-main");
    let mut files = Vec::new();
    if root.is_dir() {
        collect_skill_markdowns(&root, &mut files);
    }
    let mut imported = 0usize;
    for path in files {
        let slug = skill_slug_from_path(&path);
        if slug.is_empty() {
            continue;
        }
        let Some(pack) = bootstrap_pack_for_skill(&slug, &business_model) else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let (name, description) = title_desc_from_body(&slug, &raw);
        let source = format!("hermes_bootstrap:{pack}");
        sqlx::query(
            r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
               VALUES ($1, $2, $3, $4, $5, $6, $7)
               ON CONFLICT (company_id, slug) DO UPDATE
               SET name = EXCLUDED.name,
                   description = EXCLUDED.description,
                   body = EXCLUDED.body,
                   skill_path = EXCLUDED.skill_path,
                   source = EXCLUDED.source,
                   updated_at = NOW()"#,
        )
        .bind(company_id)
        .bind(&slug)
        .bind(name)
        .bind(description)
        .bind(raw)
        .bind(path.to_string_lossy().to_string())
        .bind(source)
        .execute(pool)
        .await?;
        imported += 1;
    }

    // The website capability is a repo-local Agent Skill rather than a Hermes
    // pack. Bootstrap it independently so a missing optional Hermes checkout
    // does not make the Company OS website workflow disappear for new tenants.
    if ensure_web_clone_skill(pool, company_id).await? {
        imported += 1;
    }

    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'skills_bootstrap', 'bootstrap_company_skills', 'company', $2, $3, 'info')"#,
    )
    .bind(company_id)
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({
        "business_model": business_model,
        "imported_count": imported
    })))
    .execute(pool)
    .await?;
    Ok(imported)
}

#[derive(sqlx::FromRow, Serialize)]
struct ProjectRow {
    id: Uuid,
    company_id: Uuid,
    title: String,
    description: Option<String>,
    status: String,
    sort_order: i32,
    parent_project_id: Option<Uuid>,
    kind: String,
    created_at: String,
    updated_at: String,
}

const PROJECT_COLUMNS: &str = "id, company_id, title, description, status, sort_order, \
     parent_project_id, kind, created_at::text, updated_at::text";

const PROJECT_KINDS: [&str; 3] = ["work", "research", "personal"];

/// The project hierarchy is guarded in the database (cycles, cross-company parents,
/// nesting depth), so the interesting failures arrive as `check_violation` rather than
/// as anything this handler computed. Surfacing them as 500s would read as "the server
/// broke" when the truth is "that parent would make a loop" — a caller-fixable mistake.
fn project_write_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    if let Some(db) = e.as_database_error() {
        if db.code().as_deref() == Some("23514") {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": db.message() })),
            );
        }
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

fn validate_project_kind(kind: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if PROJECT_KINDS.contains(&kind) {
        return Ok(());
    }
    Err((
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": format!("unknown project kind `{kind}`"),
            "known_kinds": PROJECT_KINDS,
        })),
    ))
}

async fn list_projects(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ProjectRow>(&format!(
        "SELECT {PROJECT_COLUMNS} FROM projects WHERE company_id = $1 \
         ORDER BY sort_order, created_at"
    ))
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({ "projects": rows })))
}

#[derive(Deserialize)]
struct CreateProjectBody {
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    sort_order: Option<i32>,
    /// Containing project. Absent or null means top level.
    #[serde(default)]
    parent_project_id: Option<Uuid>,
    /// One of work / research / personal. Defaults to `work`.
    #[serde(default)]
    kind: Option<String>,
}

async fn create_project(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateProjectBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let title = body.title.trim().to_string();
    if title.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title required" })),
        ));
    }
    let status = body
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("active");
    let sort_order = body.sort_order.unwrap_or(0);
    let kind = body
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .unwrap_or("work");
    validate_project_kind(kind)?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = sqlx::query_as::<_, ProjectRow>(&format!(
        "INSERT INTO projects \
           (company_id, title, description, status, sort_order, parent_project_id, kind) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         RETURNING {PROJECT_COLUMNS}"
    ))
    .bind(company_id)
    .bind(&title)
    .bind(&body.description)
    .bind(status)
    .bind(sort_order)
    .bind(body.parent_project_id)
    .bind(kind)
    .fetch_one(&mut *tx)
    .await
    .map_err(project_write_err)?;
    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "project_created",
        "project",
        &row.id.to_string(),
        json!({
            "schema": "company_os.project_created.v1",
            "project_id": row.id,
            "title": row.title.as_str(),
            "kind": row.kind.as_str(),
        }),
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "project": row }))))
}

#[derive(Deserialize, Default)]
struct PatchProjectBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    sort_order: Option<i32>,
    /// Three-state, which is why it is a `Value` and not an `Option<Uuid>`: absent
    /// leaves the parent alone, an explicit `null` promotes the project to top level,
    /// and a uuid re-parents it. `Option<Uuid>` collapses the first two, and "omitted"
    /// silently meaning "detach" would be a bad way to find out.
    #[serde(default)]
    parent_project_id: Option<Value>,
    #[serde(default)]
    kind: Option<String>,
}

async fn patch_project(
    State(st): State<ConsoleState>,
    Path((company_id, project_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PatchProjectBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = $1 AND company_id = $2)",
    )
    .bind(project_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if !exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "project not found" })),
        ));
    }
    let title_upd = body
        .title
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let kind_upd = body
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty());
    if let Some(kind) = kind_upd {
        validate_project_kind(kind)?;
    }
    // Unpack the three states once, here, so the SQL only has to deal with
    // "touch it or don't" rather than carrying the ambiguity into the statement.
    let (set_parent, parent_value) = match &body.parent_project_id {
        None => (false, None),
        Some(Value::Null) => (true, None),
        Some(Value::String(raw)) => match Uuid::parse_str(raw.trim()) {
            Ok(id) => (true, Some(id)),
            Err(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "parent_project_id must be a uuid or null" })),
                ));
            }
        },
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "parent_project_id must be a uuid or null" })),
            ));
        }
    };
    let row = sqlx::query_as::<_, ProjectRow>(&format!(
        "UPDATE projects SET \
            title = COALESCE($3, title), \
            description = COALESCE($4, description), \
            status = COALESCE($5, status), \
            sort_order = COALESCE($6, sort_order), \
            kind = COALESCE($7, kind), \
            parent_project_id = CASE WHEN $8 THEN $9 ELSE parent_project_id END, \
            updated_at = NOW() \
          WHERE id = $1 AND company_id = $2 \
         RETURNING {PROJECT_COLUMNS}"
    ))
    .bind(project_id)
    .bind(company_id)
    .bind(title_upd)
    .bind(body.description.as_ref())
    .bind(
        body.status
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
    )
    .bind(body.sort_order)
    .bind(kind_upd)
    .bind(set_parent)
    .bind(parent_value)
    .fetch_one(&mut *tx)
    .await
    .map_err(project_write_err)?;
    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "project_updated",
        "project",
        &row.id.to_string(),
        json!({
            "schema": "company_os.project_updated.v1",
            "project_id": row.id,
            "title": row.title.as_str(),
            "kind": row.kind.as_str(),
        }),
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "project": row })))
}

#[derive(sqlx::FromRow, Serialize)]
struct IssueLabelRow {
    id: Uuid,
    company_id: Uuid,
    slug: String,
    display_name: String,
    description: Option<String>,
    sort_order: i32,
    created_at: String,
    updated_at: String,
}

fn normalize_issue_label_slug(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("slug required".to_string());
    }
    if s.len() > 48 {
        return Err("slug too long (max 48)".to_string());
    }
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return Err("slug required".to_string());
    };
    if !first.is_ascii_alphanumeric() {
        return Err("slug must start with a letter or number".to_string());
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("slug may only contain a-z, 0-9, underscore, hyphen".to_string());
    }
    Ok(s)
}

async fn list_issue_labels(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, IssueLabelRow>(
        r#"SELECT id, company_id, slug, display_name, description, sort_order, created_at::text, updated_at::text
           FROM company_issue_labels WHERE company_id = $1 ORDER BY sort_order, display_name"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({ "labels": rows })))
}

#[derive(Deserialize)]
struct CreateIssueLabelBody {
    slug: String,
    display_name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    sort_order: Option<i32>,
}

async fn create_issue_label(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateIssueLabelBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let slug = normalize_issue_label_slug(&body.slug)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let name = body.display_name.trim().to_string();
    if name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "display_name required" })),
        ));
    }
    let sort = body.sort_order.unwrap_or(0);
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = sqlx::query_as::<_, IssueLabelRow>(
        r#"INSERT INTO company_issue_labels (company_id, slug, display_name, description, sort_order)
           VALUES ($1, $2, $3, $4, $5)
           RETURNING id, company_id, slug, display_name, description, sort_order, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&slug)
    .bind(&name)
    .bind(body.description.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()))
    .bind(sort)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        let msg = e.to_string();
        if msg.contains("duplicate key") || msg.contains("unique constraint") {
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": "label slug already exists for this company" })),
            )
        } else {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": msg })),
            )
        }
    })?;
    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "issue_label_created",
        "issue_label",
        &row.id.to_string(),
        json!({
            "schema": "company_os.issue_label_created.v1",
            "slug": row.slug.as_str(),
        }),
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "label": row }))))
}

/// Idempotent starter set (product, engineering, risk, and workflow cues).
async fn seed_default_issue_labels(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    const DEFAULTS: &[(&str, &str, i32)] = &[
        ("bug", "Bug", 10),
        ("feature", "Feature", 20),
        ("chore", "Chore", 30),
        ("docs", "Docs", 40),
        ("infra", "Infra", 50),
        ("customer", "Customer", 60),
        ("security", "Security", 70),
        ("data", "Data", 80),
        ("design", "Design", 90),
        ("research", "Research", 100),
    ];
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    for (slug, display_name, ord) in DEFAULTS {
        sqlx::query(
            r#"INSERT INTO company_issue_labels (company_id, slug, display_name, sort_order)
               VALUES ($1, $2, $3, $4)
               ON CONFLICT (company_id, slug) DO NOTHING"#,
        )
        .bind(company_id)
        .bind(*slug)
        .bind(*display_name)
        .bind(*ord)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("failed to seed label '{slug}': {e}") })),
            )
        })?;
    }
    let rows = sqlx::query_as::<_, IssueLabelRow>(
        r#"SELECT id, company_id, slug, display_name, description, sort_order, created_at::text, updated_at::text
           FROM company_issue_labels WHERE company_id = $1 ORDER BY sort_order, display_name"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "issue_labels_seeded",
        "company",
        &company_id.to_string(),
        json!({
            "schema": "company_os.issue_labels_seeded.v1",
            "count": rows.len(),
        }),
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "labels": rows })))
}

async fn company_intelligence_summary(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let (goals_total, goals_active): (i64, i64) = sqlx::query_as(
        r#"SELECT COUNT(*)::bigint,
                  COUNT(*) FILTER (WHERE lower(trim(status)) IN ('active', 'open'))::bigint
           FROM goals WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let (
        tasks_total,
        tasks_open,
        tasks_in_progress,
        tasks_done,
        tasks_requires_human,
        tasks_checked_out,
    ): (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        r#"SELECT
            COUNT(*)::bigint,
            COUNT(*) FILTER (WHERE state = 'open')::bigint,
            COUNT(*) FILTER (WHERE state = 'in_progress')::bigint,
            COUNT(*) FILTER (WHERE state IN ('done', 'closed'))::bigint,
            COUNT(*) FILTER (
              WHERE requires_human = true
                AND state NOT IN ('done', 'closed', 'cancelled')
            )::bigint,
            COUNT(*) FILTER (
              WHERE checked_out_by IS NOT NULL
                AND (checked_out_until IS NULL OR checked_out_until > NOW())
            )::bigint
           FROM tasks WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let workforce_agents: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM company_agents
           WHERE company_id = $1 AND lower(trim(status)) <> 'terminated'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let spend_total: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8 FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let workflow_feed = sqlx::query_as::<_, super::http_governance::GovRow>(
        r#"SELECT id, actor, action, subject_type, subject_id, payload, origin, created_at::text
           FROM governance_events
           WHERE company_id = $1
             AND action IN (
               'task_created',
               'task_checkout_agent_profile',
               'release_checkout',
               'task_requires_human',
               'task_spawn_subagents',
               'task_policy_decision',
               'task_run_terminal',
               'task_capability_refs_updated',
               'paperclip_goals_synced',
               'paperclip_dris_synced'
             )
           ORDER BY created_at DESC
           LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    // Recent signals from the intelligence layer
    let signal_counts: Vec<(String, i64)> = sqlx::query_as(
        r#"SELECT kind, COUNT(*)::bigint
           FROM intelligence_signals
           WHERE company_id = $1
             AND created_at > now() - interval '7 days'
           GROUP BY kind
           ORDER BY COUNT(*) DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let recent_signals: Vec<serde_json::Value> = sqlx::query_as::<_, (Uuid, String, String, f32, Option<bool>, Option<String>, String)>(
        r#"SELECT id, kind, description, severity, composition_success, escalated_to, created_at::text
           FROM intelligence_signals
           WHERE company_id = $1
           ORDER BY created_at DESC
           LIMIT 30"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|(id, kind, description, severity, success, escalated_to, created_at)| {
        json!({
            "id": id,
            "kind": kind,
            "description": description,
            "severity": severity,
            "composition_success": success,
            "escalated_to": escalated_to,
            "created_at": created_at,
        })
    })
    .collect();

    let signal_summary: serde_json::Map<String, serde_json::Value> = signal_counts
        .into_iter()
        .map(|(k, v)| (k, json!(v)))
        .collect();

    Ok(Json(json!({
        "company_id": company_id,
        "source": "postgres_company_os",
        "goals": { "total": goals_total, "active": goals_active },
        "tasks": {
            "total": tasks_total,
            "open": tasks_open,
            "in_progress": tasks_in_progress,
            "done_or_closed": tasks_done,
            "requires_human_open": tasks_requires_human,
            "checked_out_now": tasks_checked_out,
        },
        "workforce": { "agents_non_terminated": workforce_agents },
        "spend": { "total_usd": spend_total },
        "workflow_feed": workflow_feed,
        "signals": {
            "recent": recent_signals,
            "by_kind_7d": signal_summary,
        },
    })))
}

async fn spend_summary(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = tenant::tenant_tx(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let rows: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT kind, COALESCE(SUM(amount), 0)::float8
           FROM spend_events WHERE company_id = $1 GROUP BY kind ORDER BY kind"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;

    let by_agent: Vec<(Option<String>, f64)> = sqlx::query_as(
        r#"SELECT agent_ref, COALESCE(SUM(amount), 0)::float8
           FROM spend_events WHERE company_id = $1
           GROUP BY agent_ref ORDER BY 2 DESC"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;

    let last_7d: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8 FROM spend_events
           WHERE company_id = $1 AND created_at > now() - interval '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err_json)?;

    let task_runs: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(DISTINCT task_id)::bigint FROM spend_events
           WHERE company_id = $1 AND task_id IS NOT NULL"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err_json)?;

    let last_30d: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8 FROM spend_events
           WHERE company_id = $1 AND created_at > now() - interval '30 days'"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err_json)?;

    tx.commit().await.map_err(db_err_json)?;

    let total: f64 = rows.iter().map(|(_, a)| a).sum();
    // When there is no spend in the trailing week, extrapolating from a
    // 7-day window is meaningless; fall back to the actual trailing-30-day
    // spend instead of `total` (all-time), which would otherwise blow this
    // figure up to the company's entire lifetime spend during an idle week.
    let projected_monthly = if last_7d > 0.0 {
        last_7d * (30.0 / 7.0)
    } else {
        last_30d
    };
    let cost_per_task = if task_runs > 0 {
        total / task_runs as f64
    } else {
        0.0
    };

    Ok(Json(json!({
        "company_id": company_id,
        "by_kind": rows.iter().map(|(k, a)| json!({ "kind": k, "amount_usd": a })).collect::<Vec<_>>(),
        "by_agent": by_agent.iter().map(|(a, u)| json!({
            "agent_ref": a.as_deref().unwrap_or("unknown"),
            "amount_usd": u,
        })).collect::<Vec<_>>(),
        "total_usd": total,
        "last_7d_usd": last_7d,
        "projected_monthly_usd": projected_monthly,
        "distinct_tasks_with_spend": task_runs,
        "cost_per_task_usd": cost_per_task,
    })))
}

/// Cycle time (hours) of the specific task that finished first for `company_id`, or `None` if
/// none has closed yet. Exposed as `time_to_first_value_hours` from `company_ops_overview`.
///
/// This is deliberately NOT `MIN(updated_at) - MIN(created_at)` over the whole closed-task set:
/// those two aggregates are computed independently and can come from two different tasks (e.g.
/// an old task closed late and a newer task closed early), producing a meaningless timestamp
/// gap rather than any real task's cycle time. Ordering by completion time and measuring that
/// one row's own `updated_at - created_at` is the same per-row approach `avg_cycle_hours_30d`
/// already uses for its average, just for a single row. The outer scalar subquery keeps the
/// "no closed tasks yet" case a NULL row instead of the zero-row `RowNotFound` a bare
/// `... LIMIT 1` selected directly would raise.
async fn first_completed_task_hours(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Option<f64>, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT (
               SELECT (EXTRACT(EPOCH FROM (updated_at - created_at)) / 3600.0)::float8
               FROM tasks
               WHERE company_id = $1
                 AND state IN ('done','closed')
               ORDER BY updated_at ASC
               LIMIT 1
           )"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
}

#[cfg(test)]
mod first_completed_task_hours_tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn uses_the_earliest_completed_tasks_own_duration_not_two_different_tasks(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ttfv-two-tasks','TTFV Test') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let now = chrono::Utc::now();
        // Task A: created long before Task B, but closed LATE -- its own cycle time is ~10 days.
        sqlx::query(
            r#"INSERT INTO tasks(company_id,title,display_number,state,created_at,updated_at)
               VALUES($1,'Old task closed late',1,'done',$2,$3)"#,
        )
        .bind(company_id)
        .bind(now - chrono::Duration::days(20))
        .bind(now - chrono::Duration::days(10))
        .execute(&pool)
        .await
        .unwrap();
        // Task B: created after Task A, but is the first to actually CLOSE -- its own cycle
        // time is only 2 hours.
        sqlx::query(
            r#"INSERT INTO tasks(company_id,title,display_number,state,created_at,updated_at)
               VALUES($1,'New task closed fast',2,'done',$2,$3)"#,
        )
        .bind(company_id)
        .bind(now - chrono::Duration::days(15))
        .bind(now - chrono::Duration::days(15) + chrono::Duration::hours(2))
        .execute(&pool)
        .await
        .unwrap();

        let hours = first_completed_task_hours(&pool, company_id)
            .await
            .unwrap()
            .expect("a closed task exists");
        // The first task to complete is Task B, and its OWN cycle time is 2 hours. The buggy
        // MIN(updated_at) - MIN(created_at) query would instead pair Task B's completion with
        // Task A's creation, a ~5-day gap that belongs to neither task.
        assert!(
            (hours - 2.0).abs() < 0.01,
            "expected the first-completed task's own ~2h cycle time, got {hours}h"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn returns_none_when_no_task_has_completed(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ttfv-none-closed','TTFV None') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tasks(company_id,title,display_number,state) VALUES($1,'Still open',1,'open')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

        assert_eq!(
            first_completed_task_hours(&pool, company_id).await.unwrap(),
            None
        );
    }
}

#[cfg(test)]
mod bot_persona_tests {
    use super::*;

    async fn company_with_bot(pool: &PgPool, status: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug, display_name) VALUES($1, 'Persona Co') RETURNING id",
        )
        .bind(format!("persona-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id, name, role, title, briefing, status)
             VALUES($1, 'Ana', 'worker', 'Head of Ops', 'Owns the launch checklist.', $2) RETURNING id",
        )
        .bind(company_id)
        .bind(status)
        .fetch_one(pool)
        .await
        .expect("agent");
        (company_id, agent_id)
    }

    async fn thread(pool: &PgPool, company_id: Uuid, companion: Option<Uuid>) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO chat_threads(company_id, actor, companion_user_id, companion_key)
             VALUES($1, 'owner', $2, $3) RETURNING id",
        )
        .bind(company_id)
        .bind(companion.map(|_| Uuid::new_v4()))
        .bind(companion.map(|agent| format!("agent:{agent}")))
        .fetch_one(pool)
        .await
        .expect("thread")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_bot_thread_speaks_as_its_roster_bot(pool: PgPool) {
        let (company_id, agent_id) = company_with_bot(&pool, "active").await;
        let bot_thread = thread(&pool, company_id, Some(agent_id)).await;
        let persona = bot_persona_for_thread(&pool, company_id, bot_thread)
            .await
            .unwrap()
            .expect("a bot thread has a persona");
        assert!(persona.starts_with("## You are Ana"), "{persona}");
        assert!(
            persona.contains("Head of Ops") && persona.contains("Owns the launch checklist."),
            "{persona}"
        );

        let plain = thread(&pool, company_id, None).await;
        assert_eq!(
            bot_persona_for_thread(&pool, company_id, plain)
                .await
                .unwrap(),
            None
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_bot_thread_whose_bot_left_the_roster_is_refused(pool: PgPool) {
        let (company_id, agent_id) = company_with_bot(&pool, "terminated").await;
        let bot_thread = thread(&pool, company_id, Some(agent_id)).await;
        assert!(bot_persona_for_thread(&pool, company_id, bot_thread)
            .await
            .is_err());
    }
}

pub(crate) async fn company_ops_overview(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let company = sqlx::query_as::<_, CompanyRow>(
        r#"SELECT id, slug, display_name, hsmii_home, issue_key_prefix,
                  context_markdown, webhook_url, attractor_definition,
                  minimum_viable_operating_set, created_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(company) = company else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let profile: Option<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
                'company_id', company_id,
                'industry', industry,
                'business_model', business_model,
                'channel_mix', channel_mix,
                'compliance_level', compliance_level,
                'size_tier', size_tier,
                'inferred', inferred,
                'profile_source', profile_source,
                'metadata', metadata,
                'created_at', created_at::text,
                'updated_at', updated_at::text
            )
           FROM company_profiles
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err_json)?;

    let goals_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM goals WHERE company_id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(db_err_json)?;
    let agents_total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_agents WHERE company_id = $1 AND status <> 'terminated'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let governance_recent: Vec<super::http_governance::GovRow> =
        sqlx::query_as::<_, super::http_governance::GovRow>(
            r#"SELECT id, actor, action, subject_type, subject_id, payload, origin, created_at::text
           FROM governance_events WHERE company_id = $1 ORDER BY created_at DESC LIMIT 20"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .map_err(db_err_json)?;
    let spend_rows: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT kind, COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())
           GROUP BY kind ORDER BY kind"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err_json)?;
    let spend_total_usd: f64 = spend_rows.iter().map(|(_, amount)| *amount).sum();
    let spend_by_agent: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT COALESCE(agent_ref,'unknown'), COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())
           GROUP BY agent_ref ORDER BY agent_ref"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err_json)?;
    let spend_by_role: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT agent.role, COALESCE(SUM(event.amount), 0)::float8
           FROM spend_events event
           JOIN company_agents agent
             ON agent.company_id=event.company_id AND agent.id=event.company_agent_id
           WHERE event.company_id = $1
             AND event.created_at >= date_trunc('month', now())
           GROUP BY agent.role ORDER BY agent.role"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err_json)?;

    let ops = load_company_ops_overview(company.hsmii_home.as_deref());
    // This GET is intentionally read-only. Ticket-to-task projection used to
    // perform unreceipted lifecycle writes here, including terminal updates.
    // Any future sync must be an explicit governed command routed through the
    // canonical terminal-settlement boundary.
    let ticket_sync = json!({
        "performed": false,
        "reason": "read_only_overview",
        "configured_tickets": ops.tickets.as_array().map_or(0, Vec::len),
    });
    let tasks_total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE company_id = $1")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(db_err_json)?;
    let tasks_open: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tasks WHERE company_id = $1 AND state NOT IN ('done','closed','cancelled')",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let tasks_requires_human: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tasks WHERE company_id = $1 AND requires_human = true AND state NOT IN ('done','closed','cancelled')",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let avg_cycle_hours_30d: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(AVG(EXTRACT(EPOCH FROM (updated_at - created_at)) / 3600.0), 0)::float8
           FROM tasks
           WHERE company_id = $1
             AND state IN ('done','closed')
             AND updated_at >= NOW() - INTERVAL '30 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let manual_interventions_7d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)
           FROM governance_events
           WHERE company_id = $1
             AND action IN ('task_requires_human', 'task_policy_decision')
             AND created_at >= NOW() - INTERVAL '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let active_tasks_7d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM tasks WHERE company_id = $1 AND created_at >= NOW() - INTERVAL '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let retries_7d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM run_failure_events WHERE company_id = $1 AND created_at >= NOW() - INTERVAL '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let tasks_closed_14d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM tasks
           WHERE company_id = $1
             AND state IN ('done','closed')
             AND updated_at >= NOW() - INTERVAL '14 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    // Same 14-day window as tasks_closed_14d, so cost_per_resolved_operation
    // below divides two comparable ranges instead of a rolling 14-day count
    // against spend_total_usd's month-to-date sum.
    let spend_last_14d_usd: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8 FROM spend_events
           WHERE company_id = $1 AND created_at >= NOW() - INTERVAL '14 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let profile_size_tier = profile
        .as_ref()
        .and_then(|v| v.get("size_tier"))
        .and_then(|v| v.as_str())
        .unwrap_or("solo")
        .to_string();
    let profile_business_model = profile
        .as_ref()
        .and_then(|v| v.get("business_model"))
        .and_then(|v| v.as_str())
        .unwrap_or("services")
        .to_string();
    let connected_connectors: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM company_connectors WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .map_err(db_err_json)?;
    let template_events_30d: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM company_template_adoption_events
           WHERE company_id = $1 AND created_at >= NOW() - INTERVAL '30 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err_json)?;
    let first_completed_hours = first_completed_task_hours(pool, company_id)
        .await
        .map_err(db_err_json)?;
    // Baseline "fully connected" denominator for this setup-completion metric.
    // Not derived from the live connector catalog (which lists more entries
    // than this today); it is a fixed historical target so the percentage
    // does not silently drift as the catalog grows. Revisit with product
    // if the intended target connector count changes.
    const EXPECTED_CONNECTOR_COUNT: f64 = 6.0;
    let setup_completion_rate = if connected_connectors <= 0 {
        0.0
    } else {
        (connected_connectors as f64 / EXPECTED_CONNECTOR_COUNT).min(1.0)
    };
    let cost_per_resolved_operation =
        (tasks_closed_14d > 0).then(|| spend_last_14d_usd / tasks_closed_14d as f64);
    let audit = load_company_audit_summary(pool, company_id).await;
    let heartbeat_runtime = if let Some(home_str) = company
        .hsmii_home
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let state_path = heartbeat_state_path(StdPath::new(home_str));
        match load_heartbeat_state(&state_path) {
            Ok(state) => serde_json::to_value(state).unwrap_or(Value::Null),
            Err(e) => json!({
                "path": state_path.display().to_string(),
                "error": e.to_string(),
            }),
        }
    } else {
        Value::Null
    };

    let budgets = match ops.config.as_ref() {
        Some(cfg) => cfg
            .budgets
            .iter()
            .map(|b| {
                let usage_usd = match b.scope {
                    BudgetScope::Company => Some(spend_total_usd),
                    BudgetScope::Role => b.role_id.as_ref().and_then(|rid| {
                        spend_by_role
                            .iter()
                            .find_map(|(role_id, amount)| (role_id == rid).then_some(*amount))
                    }),
                };
                let utilization = usage_usd.map(|used| {
                    if b.cap_monthly <= 0.0 {
                        0.0
                    } else {
                        (used / b.cap_monthly).max(0.0)
                    }
                });
                json!({
                    "id": b.id,
                    "scope": b.scope,
                    "role_id": b.role_id,
                    "kind": b.kind,
                    "cap_monthly": b.cap_monthly,
                    "hard_stop": b.hard_stop,
                    "usage_usd": usage_usd,
                    "utilization": utilization,
                    "over_cap": utilization.map(|u| u >= 1.0),
                    "enforcement_ready": matches!(b.scope, BudgetScope::Company) || usage_usd.is_some(),
                })
            })
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };

    Ok(Json(json!({
        "company": company,
        "ops_config": {
            "loaded": ops.config.is_some(),
            "path": ops.path,
            "error": ops.error,
            "summary": ops.summary,
        },
        "profile": profile,
        "overview": {
            "goals_total": goals_total,
            "tasks_total": tasks_total,
            "tasks_open": tasks_open,
            "tasks_requires_human": tasks_requires_human,
            "agents_total": agents_total,
            "spend_total_usd": spend_total_usd,
            "month": format!("{:04}-{:02}", Utc::now().year(), Utc::now().month()),
        },
        "budgets": budgets,
        "heartbeats": {
            "configured": ops.heartbeats,
            "runtime_state": heartbeat_runtime,
        },
        "tickets": ops.tickets,
        "ticket_sync": ticket_sync,
        "org": ops.org,
        "governance_recent": governance_recent,
        "spend": {
            "total_usd": spend_total_usd,
            "by_kind": spend_rows.iter().map(|(kind, amount)| json!({
                "kind": kind,
                "amount_usd": amount,
            })).collect::<Vec<_>>(),
            "by_agent_ref": spend_by_agent.iter().map(|(agent_ref, amount)| json!({
                "agent_ref": agent_ref,
                "amount_usd": amount,
            })).collect::<Vec<_>>(),
        },
        "audit": audit.payload,
        "roi": {
            "avg_cycle_time_hours_30d": avg_cycle_hours_30d,
            "manual_interventions_per_task_7d": if active_tasks_7d <= 0 {
                0.0
            } else {
                manual_interventions_7d as f64 / active_tasks_7d as f64
            },
            "retries_per_task_7d": if active_tasks_7d <= 0 {
                0.0
            } else {
                retries_7d as f64 / active_tasks_7d as f64
            },
            "tasks_closed_per_day_14d": tasks_closed_14d as f64 / 14.0,
            "tasks_created_7d": active_tasks_7d,
            "manual_interventions_7d": manual_interventions_7d,
            "retries_7d": retries_7d,
        },
        "universality": {
            "profile_size_tier": profile_size_tier,
            "profile_business_model": profile_business_model,
            "time_to_first_value_hours": first_completed_hours,
            "setup_completion_rate": setup_completion_rate,
            "template_adoption_events_30d": template_events_30d,
            "cost_per_resolved_operation": cost_per_resolved_operation,
        },
        "integration_status": {
            "agent_budget_enforcement": {
                "configured": ops.config.as_ref().map(|c| !c.budgets.is_empty()).unwrap_or(false),
                "hard_stop_budget_present": budgets.iter().any(|b| b.get("hard_stop").and_then(|v| v.as_bool()).unwrap_or(false)),
                "company_budget_usage_available": !budgets.is_empty(),
            },
            "heartbeat_scheduler": {
                "configured": ops.config.as_ref().map(|c| !c.heartbeats.is_empty()).unwrap_or(false),
                "runtime_present": true,
            },
            "task_ticket_runtime": {
                "implemented": true,
                "task_count": tasks_total,
            },
            "org_chart_role_model": {
                "configured": !ops.org.is_null(),
                "agents_total": agents_total,
            },
            "governance_layer": {
                "implemented": true,
                "recent_events": governance_recent.len(),
            },
            "multi_company_isolation": { "implemented": true },
            "operator_ui": { "implemented": true },
            "portable_company_templates": {
                "workspace_home_configured": company.hsmii_home.is_some(),
                "bundle_export_import": true,
            },
            "persistent_audit_views": {
                "run_audit_available": audit.available,
                "governance_events_available": true,
                "spend_events_available": true,
            },
            "model_routing_policy": {
                "auto_enabled": std::env::var("HSM_MODEL_ROUTING_AUTO")
                    .ok()
                    .map(|v| {
                        let s = v.trim().to_ascii_lowercase();
                        s == "1" || s == "true" || s == "yes" || s == "on"
                    })
                    .unwrap_or(true),
                "policy_source": "llm_risk_routing",
            },
        },
    })))
}

async fn export_company_json(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let bundle = export_bundle(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(serde_json::to_value(&bundle).unwrap_or(json!({}))))
}

async fn import_company_bundle(
    State(st): State<ConsoleState>,
    Json(req): Json<ImportRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let (id, governance) = run_import_bundle(pool, req).await.map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "company_id": id,
            "message": "imported",
            "bootstrap": { "governance": governance }
        })),
    ))
}

// ─────────────────────────────────────────────────────────────────────────────
// Agent Chat — natural-language Company OS interface
// POST /api/company/companies/{company_id}/agent-chat
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct AgentChatBody {
    /// The input content. Omit this only for operation=obtain, which obtains
    /// the inputs already queued on thread_id.
    #[serde(default)]
    message: Option<String>,
    /// Legacy defaults to respond, preserving the original request/response
    /// AgentChat behavior. Use enqueue to persist without invoking the model,
    /// or obtain to run a response over already queued inputs.
    #[serde(default)]
    operation: Option<String>,
    /// Input kind used by the explicit enqueue operation.
    #[serde(default)]
    input_kind: Option<String>,
    /// Caller-owned retry key for the explicit enqueue operation.
    #[serde(default)]
    idempotency_key: Option<String>,
    /// Legacy caller claim. Accepted for wire compatibility but never used as authority.
    #[serde(default, rename = "actor")]
    _actor: String,
    /// Optional thread ID for conversational continuity. If omitted, a new thread is created
    /// and returned in the response. Pass the returned `thread_id` on subsequent messages
    /// to maintain conversation history as context.
    #[serde(default)]
    thread_id: Option<Uuid>,
    /// Talk 1:1 with this roster bot. The turn runs on the caller's single
    /// durable thread with that bot (the same thread `/companion-history`
    /// opens), speaks as the bot, and uses that thread's memory. A
    /// `thread_id`, when also given, must be that thread.
    #[serde(default, alias = "bot_agent_id", alias = "companionAgentId")]
    companion_agent_id: Option<Uuid>,
    /// Optional per-turn mode for governed Company Skill selection. The
    /// default is off; aliases keep Console callers on camelCase JSON.
    #[serde(default, alias = "skillSelectionMode")]
    skill_selection_mode: Option<AgentChatSkillMode>,
    /// Explicit requested Company Skill slugs. They are still limited to the
    /// promoted, trusted, enabled roster and never add authority.
    #[serde(default, alias = "explicitSkills")]
    explicit_skills: Vec<String>,
}

#[derive(Deserialize)]
struct CompanionHistoryBody {
    operation: String,
    companion_agent_id: Uuid,
    #[serde(default)]
    thread_id: Option<Uuid>,
    #[serde(default)]
    turn_id: Option<Uuid>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    start_turn_seq: Option<i64>,
    #[serde(default)]
    end_turn_seq: Option<i64>,
    #[serde(default)]
    node_id: Option<Uuid>,
    /// Exact older messages recalled into a `load`/`append_user` context;
    /// clamped to `chat_history::MAX_CONTEXT_RECALL_LIMIT`.
    #[serde(default)]
    recall_limit: Option<i64>,
}

fn companion_history_error(
    error: super::chat_history::ChatHistoryError,
) -> (StatusCode, Json<Value>) {
    let status = match &error {
        super::chat_history::ChatHistoryError::NotFound => StatusCode::NOT_FOUND,
        super::chat_history::ChatHistoryError::Invalid(_) => StatusCode::BAD_REQUEST,
        super::chat_history::ChatHistoryError::Conflict(_) => StatusCode::CONFLICT,
        super::chat_history::ChatHistoryError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({"error":error.to_string()})))
}

/// Receipt one newly appended companion message in the handler's locked,
/// revalidated transaction. An idempotent replay (`duplicate`) returns the
/// stored message and mints no second event; load/expand append nothing.
async fn record_companion_message_receipt_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    companion_agent_id: Uuid,
    thread_id: Uuid,
    appended: &super::chat_history::AppendedMessage,
) -> Result<(), (StatusCode, Json<Value>)> {
    if appended.duplicate {
        return Ok(());
    }
    super::tool_catalog::record_governed_receipt_tx(
        tx,
        company_id,
        actor,
        "companion_message_appended",
        "companion_thread",
        &thread_id.to_string(),
        json!({
            "companion_agent_id": companion_agent_id,
            "message_id": appended.message_id,
            "turn_id": appended.turn_id,
            "turn_seq": appended.turn_seq,
            "role": appended.role,
        }),
        governance,
    )
    .await
}

fn has_nonblank_text(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.trim().is_empty())
}

/// Authenticated companion transcript access. The actor and stable owner UUID
/// are derived from the revalidated principal; request fields select only a
/// company roster companion and the content of an append.
async fn post_companion_history(
    Path(company_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CompanionHistoryBody>,
) -> impl IntoResponse {
    let Some(pool) = st.company_db.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"company database not configured"})),
        )
            .into_response();
    };
    if let Err((status, body)) = admission.require_company(company_id) {
        return (status, body).into_response();
    }
    let mut tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":format!("companion history transaction failed: {error}")})),
            )
                .into_response();
        }
    };
    if let Err((status, body)) = super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await
    {
        return (status, body).into_response();
    }
    let (actor, governance) = match super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await
    {
        Ok(authority) => authority,
        Err((status, body)) => return (status, body).into_response(),
    };
    let (provider, provider_user_id) = crate::company_os::identity::parse_actor(&actor);
    let identity = sqlx::query_as::<_, (Uuid, Uuid)>(
        r#"INSERT INTO user_identities
               (company_id, provider, provider_user_id)
           VALUES ($1,$2,$3)
           ON CONFLICT (company_id, provider, provider_user_id) DO UPDATE
             SET updated_at=now()
           RETURNING id, internal_user_id"#,
    )
    .bind(company_id)
    .bind(provider)
    .bind(provider_user_id)
    .fetch_one(&mut *tx)
    .await;
    let (canonical_identity_id, companion_user_id) = match identity {
        Ok(identity) => identity,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":format!("companion identity resolution failed: {error}")})),
            )
                .into_response();
        }
    };

    let operation = body.operation.trim().to_ascii_lowercase();
    let result = match operation.as_str() {
        "load" | "append_user" => {
            if operation == "append_user"
                && (body.turn_id.is_none()
                    || !has_nonblank_text(body.text.as_deref())
                    || !has_nonblank_text(body.idempotency_key.as_deref()))
            {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(
                        json!({"error":"append_user requires turn_id, text, and idempotency_key"}),
                    ),
                )
                    .into_response();
            }
            let thread_id = match super::chat_history::open_companion_thread_tx(
                &mut tx,
                company_id,
                canonical_identity_id,
                companion_user_id,
                &actor,
                body.companion_agent_id,
            )
            .await
            {
                Ok(id) => id,
                Err(error) => return companion_history_error(error).into_response(),
            };
            let appended = if operation == "append_user" {
                let appended = match super::chat_history::append_message_tx(
                    &mut tx,
                    company_id,
                    companion_user_id,
                    body.companion_agent_id,
                    thread_id,
                    body.turn_id.expect("validated turn id"),
                    "user",
                    body.text.as_deref().expect("validated text"),
                    body.idempotency_key
                        .as_deref()
                        .expect("validated idempotency key"),
                )
                .await
                {
                    Ok(appended) => appended,
                    Err(error) => return companion_history_error(error).into_response(),
                };
                if let Err(refusal) = record_companion_message_receipt_tx(
                    &mut tx,
                    company_id,
                    &actor,
                    &governance,
                    body.companion_agent_id,
                    thread_id,
                    &appended,
                )
                .await
                {
                    return refusal.into_response();
                }
                Some(appended)
            } else {
                None
            };
            let query = body.query.as_deref().or(body.text.as_deref()).unwrap_or("");
            let recall_limit = body
                .recall_limit
                .map_or(super::chat_history::DEFAULT_RECALL_LIMIT, |limit| {
                    usize::try_from(limit.max(0)).unwrap_or(0)
                });
            let context = match super::chat_history::load_context_tx(
                &mut tx,
                company_id,
                companion_user_id,
                body.companion_agent_id,
                thread_id,
                query,
                recall_limit,
            )
            .await
            {
                Ok(context) => context,
                Err(error) => return companion_history_error(error).into_response(),
            };
            json!({"thread_id":thread_id,"appended":appended,"context":context})
        }
        "append_assistant" => {
            if body.thread_id.is_none()
                || body.turn_id.is_none()
                || !has_nonblank_text(body.text.as_deref())
                || !has_nonblank_text(body.idempotency_key.as_deref())
            {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":"append_assistant requires thread_id, turn_id, text, and idempotency_key"})),
                )
                    .into_response();
            }
            let appended = match super::chat_history::append_message_tx(
                &mut tx,
                company_id,
                companion_user_id,
                body.companion_agent_id,
                body.thread_id.expect("validated thread id"),
                body.turn_id.expect("validated turn id"),
                "assistant",
                body.text.as_deref().expect("validated text"),
                body.idempotency_key
                    .as_deref()
                    .expect("validated idempotency key"),
            )
            .await
            {
                Ok(appended) => appended,
                Err(error) => return companion_history_error(error).into_response(),
            };
            if let Err(refusal) = record_companion_message_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                &governance,
                body.companion_agent_id,
                body.thread_id.expect("validated thread id"),
                &appended,
            )
            .await
            {
                return refusal.into_response();
            }
            json!({"appended":appended})
        }
        "expand" => {
            let target = match (body.node_id, body.start_turn_seq, body.end_turn_seq) {
                (Some(node_id), _, _) => super::chat_history::ZoomTarget::Node(node_id),
                (None, Some(start_turn_seq), Some(end_turn_seq)) => {
                    super::chat_history::ZoomTarget::Range {
                        start_turn_seq,
                        end_turn_seq,
                    }
                }
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({"error":"expand requires thread_id and node_id or start_turn_seq and end_turn_seq"})),
                    )
                        .into_response();
                }
            };
            let Some(thread_id) = body.thread_id else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":"expand requires thread_id and node_id or start_turn_seq and end_turn_seq"})),
                )
                    .into_response();
            };
            let zoom = match super::chat_history::zoom_summary_tx(
                &mut tx,
                company_id,
                super::chat_history::HistoryReader::Owner {
                    companion_user_id,
                    companion_agent_id: body.companion_agent_id,
                },
                thread_id,
                target,
            )
            .await
            {
                Ok(zoom) => zoom,
                Err(error) => return companion_history_error(error).into_response(),
            };
            json!({"thread_id": body.thread_id, "zoom": zoom})
        }
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"operation must be load, append_user, append_assistant, or expand"})),
            )
                .into_response();
        }
    };
    if let Err(error) = tx.commit().await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":format!("companion history commit failed: {error}")})),
        )
            .into_response();
    }
    // Earlier history comes from the thread's conversation memory, the same
    // summary tree AgentChat and bot 1:1 turns use, never a separate tree.
    let mut result = result;
    let memory_thread = result
        .get("context")
        .and(result.get("thread_id"))
        .and_then(Value::as_str)
        .and_then(|thread| Uuid::parse_str(thread).ok());
    if let Some(thread_id) = memory_thread {
        match super::chat_memory_store::ConversationMemory::open(
            pool,
            company_id,
            super::chat_memory_store::MemoryScope::Thread(thread_id),
        )
        .await
        {
            Ok(memory) => {
                // This caller's model has no chat_zoom tool, so the note
                // explains the lines without promising one.
                result["context"]["summary_context"] = json!(format!(
                    "The whole thread so far as one-line summaries, oldest first: `id+n|text` covers the n messages from id on; older lines cover more.\n{}",
                    memory.render()
                ));
                result["context"]["summary_nodes_used"] = json!(memory.tree.view().len());
                result["context"]["memory_algorithm"] = json!(super::chat_memory::ALGORITHM);
            }
            Err(error) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":format!("companion memory unavailable: {error}")})),
                )
                    .into_response();
            }
        }
    }
    (StatusCode::OK, Json(result)).into_response()
}

/// The authenticated principal of a companion-history read and the identity
/// it authenticated as, so the read can be scoped to that identity.
struct CompanionHistoryReadPrincipal {
    actor: String,
    kind: String,
    principal_id: Option<Uuid>,
}

impl CompanionHistoryReadPrincipal {
    fn company_agent_id(&self) -> Option<Uuid> {
        (self.kind == "company_agent")
            .then_some(self.principal_id)
            .flatten()
    }
}

/// Same admission as `require_company_surface_read_principal_tx` (an active
/// company agent or a device-authorized human), also returning the
/// principal's kind and id.
async fn companion_history_read_principal_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<CompanionHistoryReadPrincipal, (StatusCode, Json<Value>)> {
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"an authenticated principal token is required for this company read"})),
            )
        })?;
    let Some((token_id, actor)) =
        super::work_package_governance::verify_principal_token_read_only_tx(tx, company_id, token)
            .await
            .map_err(|error| super::db_err("companion history principal verification", error))?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid, expired, revoked, or inactive principal token"})),
        ));
    };
    let principal: Option<(String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT candidate.principal_kind, candidate.principal_id
             FROM company_principal_tokens candidate
            WHERE candidate.company_id=$1 AND candidate.id=$2
              AND candidate.status='active'
              AND candidate.principal_kind IN ('company_agent','human_membership')"#,
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| super::db_err("companion history principal kind", error))?;
    let Some((kind, principal_id)) = principal else {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"an active company-agent or device-authorized human principal is required for this read"}),
            ),
        ));
    };
    Ok(CompanionHistoryReadPrincipal {
        actor,
        kind,
        principal_id,
    })
}

#[derive(Deserialize)]
struct CompanionHistoryZoomQuery {
    #[serde(default)]
    thread_id: Option<Uuid>,
    #[serde(default)]
    node_id: Option<Uuid>,
    #[serde(default)]
    start_turn_seq: Option<i64>,
    #[serde(default)]
    end_turn_seq: Option<i64>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

/// Principal-scoped, read-only companion history for agents and people.
///
/// A company-agent principal reads the threads it is the companion in; a
/// device-authorized human reads their own threads. Anything else is a 404,
/// indistinguishable from a missing thread. The request shape picks the
/// operation: no `thread_id` lists readable threads; `query` searches;
/// `node_id` or a turn range zooms; a bare `thread_id` returns the coarse
/// overview to zoom from.
async fn get_companion_history_zoom(
    Path(company_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Query(q): Query<CompanionHistoryZoomQuery>,
) -> impl IntoResponse {
    let Some(pool) = st.company_db.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"company database not configured"})),
        )
            .into_response();
    };
    let mut tx =
        match company_os_core::database::begin_read_only_tenant_transaction(pool, company_id).await
        {
            Ok(tx) => tx,
            Err(error) => {
                return super::tenant_context_db_err("companion history zoom transaction", error)
                    .into_response()
            }
        };
    let principal = match companion_history_read_principal_tx(&mut tx, company_id, &headers).await {
        Ok(principal) => principal,
        Err(rejection) => return rejection.into_response(),
    };
    let reader = match principal.company_agent_id() {
        Some(agent_id) => super::chat_history::HistoryReader::Companion { agent_id },
        None => {
            let (provider, provider_user_id) =
                crate::company_os::identity::parse_actor(&principal.actor);
            let user: Result<Option<Uuid>, sqlx::Error> = sqlx::query_scalar(
                r#"SELECT internal_user_id FROM user_identities
                    WHERE company_id=$1 AND provider=$2 AND provider_user_id=$3"#,
            )
            .bind(company_id)
            .bind(provider)
            .bind(provider_user_id)
            .fetch_optional(&mut *tx)
            .await;
            match user {
                Ok(Some(companion_user_id)) => {
                    super::chat_history::HistoryReader::Human { companion_user_id }
                }
                Ok(None) => {
                    // No identity row means this person has never opened a
                    // companion thread here.
                    return if q.thread_id.is_none() {
                        (StatusCode::OK, Json(json!({"threads": []}))).into_response()
                    } else {
                        companion_history_error(super::chat_history::ChatHistoryError::NotFound)
                            .into_response()
                    };
                }
                Err(error) => {
                    return super::db_err("companion history identity", error).into_response()
                }
            }
        }
    };

    let result = match q.thread_id {
        None => super::chat_history::list_readable_threads_tx(&mut tx, company_id, reader)
            .await
            .map(|threads| json!({"threads": threads})),
        Some(thread_id) => {
            if let Some(query) = q.query.as_deref() {
                let limit = q
                    .limit
                    .map_or(super::chat_history::DEFAULT_RECALL_LIMIT, |limit| {
                        usize::try_from(limit.max(1)).unwrap_or(1)
                    });
                super::chat_history::search_history_tx(
                    &mut tx, company_id, reader, thread_id, query, limit,
                )
                .await
                .map(|hits| json!({"thread_id": thread_id, "hits": hits}))
            } else {
                let target = match (q.node_id, q.start_turn_seq, q.end_turn_seq) {
                    (Some(node_id), _, _) => Some(super::chat_history::ZoomTarget::Node(node_id)),
                    (None, Some(start_turn_seq), Some(end_turn_seq)) => {
                        Some(super::chat_history::ZoomTarget::Range {
                            start_turn_seq,
                            end_turn_seq,
                        })
                    }
                    (None, None, None) => None,
                    _ => {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error":"a turn range needs both start_turn_seq and end_turn_seq"})),
                        )
                            .into_response();
                    }
                };
                match target {
                    Some(target) => super::chat_history::zoom_summary_tx(
                        &mut tx, company_id, reader, thread_id, target,
                    )
                    .await
                    .map(|zoom| json!({"zoom": zoom})),
                    None => super::chat_history::thread_overview_tx(
                        &mut tx, company_id, reader, thread_id,
                    )
                    .await
                    .map(|zoom| json!({"zoom": zoom})),
                }
            }
        }
    };
    let body = match result {
        Ok(body) => body,
        Err(error) => return companion_history_error(error).into_response(),
    };
    if let Err(error) = tx.commit().await {
        return super::db_err("companion history zoom commit", error).into_response();
    }
    (StatusCode::OK, Json(body)).into_response()
}

/// Build a company-level context prefix for agent-chat (no task_id required).
/// Mirrors `build_worker_context_prefix` but scoped to the company, not a task.
async fn build_company_chat_context(pool: &PgPool, company_id: Uuid, actor: &str) -> String {
    let mut out = String::with_capacity(4096);

    // Company context markdown
    if let Ok(Some(md)) = sqlx::query_scalar::<_, Option<String>>(
        "SELECT context_markdown FROM companies WHERE id = $1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    {
        if let Some(md) = md.filter(|s| !s.trim().is_empty()) {
            out.push_str("## Company context\n\n");
            let truncated: String = md.chars().take(1500).collect();
            out.push_str(&truncated);
            if md.chars().count() > 1500 {
                out.push_str("\n\n*(context continues)*");
            }
            out.push_str("\n\n");
        }
    }

    #[derive(sqlx::FromRow)]
    struct ChatEmailConnectorRow {
        connector_key: String,
        provider_key: String,
        account_ref: String,
        account_label: Option<String>,
    }
    if let Ok(email_connectors) = sqlx::query_as::<_, ChatEmailConnectorRow>(
        r#"SELECT c.connector_key,c.provider_key,a.account_ref,a.account_label
           FROM company_connectors c
           JOIN connector_accounts a
             ON a.company_id=c.company_id
            AND lower(a.provider)=lower(c.provider_key)
            AND (a.connector_key IS NULL OR a.connector_key=c.connector_key)
           WHERE c.company_id=$1
             AND lower(c.provider_key)=ANY($2)
             AND a.status IN ('active','connected','healthy')
           ORDER BY a.updated_at DESC
           LIMIT 8"#,
    )
    .bind(company_id)
    .bind(
        &[
            "gmail",
            "imap_smtp",
            "microsoft_graph",
            "microsoft_365_mail",
            "outlook",
            "office365",
        ][..],
    )
    .fetch_all(pool)
    .await
    {
        out.push_str("## Company email\n\n");
        if email_connectors.is_empty() {
            out.push_str(
                "No managed email account is connected. For operational mailbox requests, stop and tell the operator to connect Outlook Mail; do not open a desktop mail app or guess a mailbox.\n\n",
            );
        } else {
            out.push_str(
                "Verified connected accounts (resolve the exact account before reading):\n",
            );
            for connector in email_connectors {
                let account = connector
                    .account_label
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or(&connector.account_ref);
                out.push_str(&format!(
                    "- `{}` ({}) — {}\n",
                    connector.connector_key, connector.provider_key, account
                ));
            }
            out.push_str(
                "For email work use `company_tool_discover` → `company_tool_describe` → `company_tool_call` with the explicit account. Read the current source message before drafting. Drafts are not sends; never claim delivery without a provider receipt.\n\n",
            );
        }
    }

    #[derive(sqlx::FromRow)]
    struct ContextMapRow {
        id: Uuid,
        title: String,
        body: String,
        summary_l1: Option<String>,
        source: String,
        written_by: Option<String>,
        writer_model: Option<String>,
        run_id: Option<Uuid>,
    }
    if let Ok(rows) = sqlx::query_as::<_, ContextMapRow>(
        r#"SELECT id, title, body, summary_l1, source, written_by, writer_model, run_id
           FROM company_memory_entries
           WHERE company_id = $1
             AND scope = 'shared'
             AND is_latest = true
             AND (valid_from IS NULL OR valid_from <= NOW())
             AND (valid_to IS NULL OR valid_to > NOW())
             AND artifact_type = 'context_map'
           ORDER BY CASE WHEN kind = 'broadcast' THEN 0 ELSE 1 END, updated_at DESC
           LIMIT 4"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !rows.is_empty() {
            out.push_str("## Context map (orientation cache)\n\n");
            out.push_str(
                "Compact reusable map of this recurring company context. Use it to orient first; verify details with tools/memory before acting.\n\n",
            );
            out.push_str(super::task_note_fence::UNTRUSTED_MEMORY_PREAMBLE);
            let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
            let contested =
                super::memory_arbitrator::unresolved_contradictions(pool, company_id, &ids)
                    .await
                    .unwrap_or_default();
            for row in &rows {
                let body = row
                    .summary_l1
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&row.body);
                let provenance = super::task_note_fence::MemoryProvenance {
                    id: row.id.to_string(),
                    written_by: row.written_by.as_deref(),
                    writer_model: row.writer_model.as_deref(),
                    source: Some(row.source.as_str()),
                    run_id: row.run_id.map(|r| r.to_string()),
                    contested_with: super::memory_arbitrator::contested_ids(&contested, row.id),
                };
                out.push_str(&super::task_note_fence::render_untrusted_memory(
                    &provenance,
                    &row.title,
                    body,
                    900,
                ));
                out.push('\n');
            }
        }
    }

    // Active goals
    #[derive(sqlx::FromRow)]
    struct ChatGoalRow {
        title: String,
        status: String,
        parent_goal_id: Option<Uuid>,
    }
    if let Ok(goals) = sqlx::query_as::<_, ChatGoalRow>(
        "SELECT title, status, parent_goal_id FROM goals WHERE company_id = $1
         ORDER BY sort_order, created_at LIMIT 20",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !goals.is_empty() {
            out.push_str("## Company goals\n\n");
            for g in &goals {
                let indent = if g.parent_goal_id.is_some() {
                    "  - "
                } else {
                    "- "
                };
                out.push_str(&format!("{indent}[{}] {}\n", g.status, g.title));
            }
            out.push('\n');
        }
    }

    // Team roster with current task assignments (single query via correlated subquery)
    #[derive(sqlx::FromRow)]
    struct ChatAgentRow {
        name: String,
        role: String,
        title: Option<String>,
        current_task: Option<String>,
    }
    if let Ok(agents) = sqlx::query_as::<_, ChatAgentRow>(
        r#"SELECT a.name, a.role, a.title,
                  (SELECT t.title FROM tasks t
                   WHERE t.company_id = $1 AND t.checked_out_by = a.name
                     AND t.state NOT IN ('done','closed','cancelled')
                   LIMIT 1) AS current_task
           FROM company_agents a
           WHERE a.company_id = $1 AND a.status = 'active'
           ORDER BY a.sort_order, a.name LIMIT 20"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !agents.is_empty() {
            out.push_str("## Team roster\n\n");
            for ag in &agents {
                let display = ag
                    .title
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&ag.role);
                if let Some(t) = &ag.current_task {
                    out.push_str(&format!(
                        "- **{}** ({}) — working on: *{}*\n",
                        ag.name, display, t
                    ));
                } else {
                    out.push_str(&format!("- **{}** ({}) — available\n", ag.name, display));
                }
            }
            out.push('\n');
        }
    }

    // Open / in-progress task snapshot
    #[derive(sqlx::FromRow)]
    struct ChatTaskRow {
        title: String,
        state: String,
        checked_out_by: Option<String>,
    }
    if let Ok(tasks) = sqlx::query_as::<_, ChatTaskRow>(
        "SELECT title, state, checked_out_by FROM tasks
         WHERE company_id = $1 AND state IN ('open','in_progress')
         ORDER BY priority DESC, created_at LIMIT 15",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !tasks.is_empty() {
            out.push_str("## Open / in-progress tasks\n\n");
            for t in &tasks {
                let agent = t
                    .checked_out_by
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unassigned");
                out.push_str(&format!("- [{}] {} (agent: {})\n", t.state, t.title, agent));
            }
            out.push('\n');
        }
    }

    // Company skills brief
    #[derive(sqlx::FromRow)]
    struct ChatSkillRow {
        slug: String,
        description: String,
    }
    if let Ok(skills) = sqlx::query_as::<_, ChatSkillRow>(
        "SELECT slug, LEFT(description, 80) as description FROM company_skills
         WHERE company_id = $1 ORDER BY slug LIMIT 12",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    {
        if !skills.is_empty() {
            out.push_str("## Available skills\n\n");
            for s in &skills {
                out.push_str(&format!("- `{}`: {}\n", s.slug, s.description));
            }
            out.push('\n');
        }
    }

    out.push_str(company_os_clarification_policy_markdown());
    out.push_str(company_os_retrieved_content_policy_markdown());

    // Identity + tool directory
    out.push_str(&format!(
        "## Your identity\n\n\
         - **Actor (you)**: {actor}\n\
         - **company_id**: {company_id}\n\n\
         When calling any company OS tool always pass `company_id` = `{company_id}` explicitly.\n\n\
         ## Available company OS tools\n\n\
         - `company_list_tasks` — list open/in-progress tasks (add state/agent filters)\n\
         - `company_create_task` — create a task and optionally assign it via `checked_out_by`\n\
         - `company_update_task` — change task state or append a stigmergic context note\n\
         - `company_memory_search` — search company shared memory pool\n\
         - `company_memory_append` — write to shared or private memory\n\
         - `company_task_requires_human` — escalate a task to the human inbox\n\
         - Compatibility aliases: `ask_user_question`, `glob`, `web_fetch`, `todo_write`, `present`, `read_image` — ergonomic names backed by governed Company OS tools\n\
         - `company_tool_discover` / `company_tool_describe` / `company_tool_call` — tool catalog\n\
         - Plus 60+ general tools: bash, read_file, write_file, web_search, git_*, http_request, …\n\n",
    ));

    out
}

const AGENT_CHAT_META_TOOLS: &[&str] = &[
    "execute_tools_batch",
    "company_tools_batch",
    "finalize_response",
];

/// Select a bounded deterministic native surface for one AgentChat turn.
/// Meta-tools that fan out beneath the registry are deliberately absent: each
/// provider-requested effect must retain its own outer durable journal claim.
fn agent_chat_tool_names(registry: &crate::tools::ToolRegistry, prompt: &str) -> Vec<String> {
    const PINNED: &[&str] = &[
        "company_os_application_inspect",
        "company_os_application",
        "company_list_tasks",
        "company_create_task",
        "company_update_task",
        "company_memory_search",
        "company_memory_append",
        "company_task_requires_human",
        "company_tool_discover",
        "company_tool_describe",
        "company_tool_call",
        "read",
        "grep",
        "find",
        "bash",
        "list_directory",
        "search_files",
        "ask_user_question",
        "glob",
        "web_fetch",
        "todo_write",
        "present",
        "read_image",
        "background_job",
        "chat_zoom",
        "chat_date",
    ];
    let mut selected = Vec::new();
    let mut admit = |name: &str| {
        if selected.len() == crate::tools::MAX_MODEL_VISIBLE_TOOLS {
            return;
        }
        if AGENT_CHAT_META_TOOLS.contains(&name)
            || registry.get(name).is_none()
            || selected.iter().any(|selected| selected == name)
        {
            return;
        }
        selected.push(name.to_owned());
    };
    for name in PINNED {
        admit(name);
    }
    for tool in
        crate::tools::rank_tools_for_prompt(registry, prompt, crate::tools::MAX_MODEL_VISIBLE_TOOLS)
    {
        admit(&tool.name);
    }
    selected
}

/// POST /api/company/companies/{company_id}/agent-chat
///
/// Natural-language Company OS interface. Send any message — the agent has
/// full tool access and company awareness. Examples:
///
/// - "What tasks are open for the marketing agent?"
/// - "Create a task for the CTO agent to review the API spec"
/// - "Search company memory for our onboarding policy"
/// - "Mark task <id> as done and leave a note for the next agent"
async fn post_agent_chat(
    Path(company_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AgentChatBody>,
) -> impl IntoResponse {
    let operation = body
        .operation
        .as_deref()
        .unwrap_or("respond")
        .trim()
        .to_ascii_lowercase();
    if operation != "enqueue" && operation != "respond" && operation != "obtain" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "operation must be enqueue, obtain, or respond" })),
        )
            .into_response();
    }
    let message = body.message.as_deref().unwrap_or("").trim().to_string();
    if operation == "enqueue" && message.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "message is required" })),
        )
            .into_response();
    }
    if operation == "obtain" && !message.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "obtain does not accept message; enqueue it first" })),
        )
            .into_response();
    }
    if (operation == "respond" || operation == "obtain")
        && message.is_empty()
        && body.thread_id.is_none()
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "thread_id is required when obtaining queued inputs" })),
        )
            .into_response();
    }

    let Some(ref pool) = st.company_db else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(
                json!({ "error": "company database not configured (HSM_COMPANY_OS_DATABASE_URL)" }),
            ),
        )
            .into_response();
    };

    // AgentChat can create tasks, write memory, and execute tools, so transport
    // bearer access is not authority. Resolve one company-bound principal at
    // admission and discard the caller's free-text actor claim.
    let admission_id = Uuid::new_v4();
    let mut auth_tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("agent-chat authorization failed: {error}")})),
            )
                .into_response();
        }
    };
    if let Err((status, body)) = admission.require_company(company_id) {
        return (status, body).into_response();
    }
    if let Err((status, body)) = super::http_api::lock_mutation_authority_tx(
        &mut auth_tx,
        admission.company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await
    {
        return (status, body).into_response();
    }
    let (actor, governance) = match super::http_api::revalidate_mutation_admission_tx(
        &mut auth_tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await
    {
        Ok(authority) => authority,
        Err((status, body)) => return (status, body).into_response(),
    };
    let delegation_enforced = match super::work_package_governance::delegation_enforced_tx(
        &mut auth_tx,
        company_id,
    )
    .await
    {
        Ok(value) => value,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("agent-chat policy lookup failed: {error}")})),
            )
                .into_response();
        }
    };
    let principal_required =
        match super::work_package_governance::principal_token_required_tx(&mut auth_tx, company_id)
            .await
        {
            Ok(value) => value,
            Err(error) => {
                return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(
                    json!({"error": format!("agent-chat principal policy lookup failed: {error}")}),
                ),
            )
                .into_response();
            }
        };
    let turn_context = verified_turn_context_from_governance(
        &actor,
        &governance,
        admission.platform_authority,
        delegation_enforced || principal_required,
    );
    if let Err((status, body)) = super::tool_catalog::record_governed_receipt_tx(
        &mut auth_tx,
        company_id,
        &actor,
        "agent_chat_admitted",
        "agent_chat_admission",
        &admission_id.to_string(),
        json!({"thread_id": body.thread_id, "message_bytes": message.len()}),
        &governance,
    )
    .await
    {
        return (status, body).into_response();
    }
    if let Err(error) = auth_tx.commit().await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("agent-chat authorization commit failed: {error}")})),
        )
            .into_response();
    }

    // ── Canonical identity resolution ────────────────────────────────────────
    // Resolve the actor string to a stable internal_user_id before creating any
    // thread or task records so the same person is never split across channels.
    let (provider, provider_user_id) = crate::company_os::identity::parse_actor(&actor);
    let canonical_user_id = crate::company_os::identity::resolve_identity(
        pool,
        company_id,
        provider,
        provider_user_id,
        None,
        None,
    )
    .await
    .ok(); // non-fatal: fall back to string actor if identity table doesn't exist yet

    // ── Thread continuity ────────────────────────────────────────────────────
    // A bot 1:1 resolves the caller's companion thread with that bot, so the
    // desktop Bots tab, the Console companion and AgentChat share one durable
    // thread and one memory per (person, bot).
    let companion_thread = match body.companion_agent_id {
        Some(agent_id) => {
            let opened = match super::chat_history::companion_owner(pool, company_id, &actor).await
            {
                Ok((identity_id, owner)) => {
                    super::chat_history::open_companion_thread(
                        pool,
                        company_id,
                        identity_id,
                        owner,
                        &actor,
                        agent_id,
                    )
                    .await
                }
                Err(error) => Err(error),
            };
            match opened {
                Ok(thread) => Some(thread),
                Err(super::chat_history::ChatHistoryError::NotFound) => {
                    return (
                        StatusCode::NOT_FOUND,
                        Json(json!({"error":"bot not found in the company roster"})),
                    )
                        .into_response();
                }
                Err(error) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error":format!("bot thread could not be opened: {error}")})),
                    )
                        .into_response();
                }
            }
        }
        None => None,
    };
    if let (Some(companion), Some(requested)) = (companion_thread, body.thread_id) {
        if companion != requested {
            return (
                StatusCode::CONFLICT,
                Json(json!({"error":"thread_id is not this caller's thread with companion_agent_id"})),
            )
                .into_response();
        }
    }
    let thread_id = match companion_thread.or(body.thread_id) {
        Some(tid) => {
            // A companion thread belongs to one person: its whole history
            // reaches the model through the memory view and chat_zoom, so a
            // same-company caller who is not its owner must not open it.
            let owner: Option<Option<Uuid>> = sqlx::query_scalar(
                "SELECT companion_user_id FROM chat_threads WHERE id=$1 AND company_id=$2",
            )
            .bind(tid)
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .unwrap_or(None);
            let visible = match owner {
                None => false,
                Some(None) => true,
                Some(Some(owner)) => {
                    match super::chat_history::companion_owner(pool, company_id, &actor).await {
                        Ok((_, caller)) => caller == owner,
                        Err(_) => false,
                    }
                }
            };
            if !visible {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"chat thread not found for company"})),
                )
                    .into_response();
            }
            tid
        }
        None => {
            let with_canonical = sqlx::query_scalar::<_, Uuid>(
                r#"INSERT INTO chat_threads (company_id, actor, canonical_user_id)
                   VALUES ($1, $2, $3) RETURNING id"#,
            )
            .bind(company_id)
            .bind(&actor)
            .bind(canonical_user_id)
            .fetch_one(pool)
            .await;
            // Fallback: canonical_user_id column may not exist in older deploys
            match with_canonical {
                Ok(id) => id,
                Err(_) => {
                    match sqlx::query_scalar::<_, Uuid>(
                        "INSERT INTO chat_threads (company_id, actor) VALUES ($1, $2) RETURNING id",
                    )
                    .bind(company_id)
                    .bind(&actor)
                    .fetch_one(pool)
                    .await
                    {
                        Ok(id) => id,
                        Err(e) => {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({ "error": format!("failed to create chat thread: {e}") })),
                            )
                                .into_response();
                        }
                    }
                }
            }
        }
    };

    if operation == "enqueue" {
        let Some(idempotency_key) = body.idempotency_key.as_deref() else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "idempotency_key is required for enqueue" })),
            )
                .into_response();
        };
        let outcome = match super::agent_chat_queue::enqueue(
            pool,
            company_id,
            thread_id,
            &actor,
            body.input_kind.as_deref().unwrap_or("user"),
            &message,
            idempotency_key,
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                let status = error.status();
                return (
                    status,
                    Json(json!({
                        "error": error.to_string(),
                        "thread_id": thread_id,
                    })),
                )
                    .into_response();
            }
        };
        return (
            if outcome.created {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            },
            Json(json!({
                "operation": "enqueue",
                "input_id": outcome.input_id,
                "idempotent_noop": !outcome.created,
                "thread_id": thread_id,
            })),
        )
            .into_response();
    }

    run_admitted_agent_chat(
        &st,
        company_id,
        thread_id,
        actor,
        turn_context,
        body,
        message,
        hash_bearer_for_audit(&headers),
        None,
    )
    .await
}

/// Shared execution seam for authenticated HTTP obtains and server-authored
/// completion continuations. Neither caller may supply a synthetic bearer.
pub(crate) async fn obtain_completed_tool_input(
    st: &ConsoleState,
    company_id: Uuid,
    thread_id: Uuid,
    authority: super::agent_chat_continuation::ContinuationAuthority,
) -> axum::response::Response {
    let body = AgentChatBody {
        message: None,
        operation: Some("obtain".into()),
        input_kind: None,
        idempotency_key: None,
        _actor: String::new(),
        thread_id: Some(thread_id),
        // The thread is already resolved; a bot thread's persona comes from it.
        companion_agent_id: None,
        skill_selection_mode: None,
        explicit_skills: Vec::new(),
    };
    run_admitted_agent_chat(
        st,
        company_id,
        thread_id,
        authority.actor,
        authority.context,
        body,
        String::new(),
        None,
        Some((authority.binding, authority.source_run_id)),
    )
    .await
}

async fn run_admitted_agent_chat(
    st: &ConsoleState,
    company_id: Uuid,
    thread_id: Uuid,
    actor: String,
    turn_context: VerifiedTurnContext,
    body: AgentChatBody,
    message: String,
    bearer_sha: Option<String>,
    expected_binding: Option<(HostModelBinding, Uuid)>,
) -> axum::response::Response {
    if st.company_db.is_none() {
        return no_db().into_response();
    }
    // The turn, its settlement, and its queue release run as one owned task.
    // Axum drops the handler future when the client disconnects; if the turn
    // ran inline, settle and release would never run, the run would stay
    // `running`, and the thread would refuse every new turn until the
    // stale-run reaper. Explicit cancellation goes through run steering.
    // A detached task no longer ends when SIGINT drops the handler, so it
    // watches the runtime shutdown itself; the interrupt middleware answers
    // the client, and the leaseless reaper owns any turn cut off here.
    let st = st.clone();
    let turn = tokio::spawn(async move {
        let shutdown = st.runtime_shutdown.clone();
        tokio::select! {
            biased;
            () = shutdown.cancelled() => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "Company OS interrupted by SIGINT",
                    "code": "runtime_interrupted",
                    "effect_outcome": "reconciliation_required_if_started",
                    "thread_id": thread_id,
                })),
            )
                .into_response(),
            response = run_and_settle_admitted_agent_chat(
                &st,
                company_id,
                thread_id,
                actor,
                turn_context,
                body,
                message,
                bearer_sha,
                expected_binding,
            ) => response,
        }
    });
    match turn.await {
        Ok(response) => response,
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": "agent_chat_turn_task_failed",
                "detail": error.to_string(),
                "thread_id": thread_id,
            })),
        )
            .into_response(),
    }
}

async fn run_and_settle_admitted_agent_chat(
    st: &ConsoleState,
    company_id: Uuid,
    thread_id: Uuid,
    actor: String,
    turn_context: VerifiedTurnContext,
    body: AgentChatBody,
    mut message: String,
    bearer_sha: Option<String>,
    expected_binding: Option<(HostModelBinding, Uuid)>,
) -> axum::response::Response {
    let Some(pool) = st.company_db.clone() else {
        return no_db().into_response();
    };
    let settle_pool = pool.clone();
    let st = st.clone();
    let run_id = Uuid::new_v4();
    // A client disconnect drops this handler's future. The turn runs on its
    // own task so that drop cannot cancel it between claiming the thread and
    // settling the run; a cancelled turn left the thread refusing every new
    // turn until the leaseless-run reconciler cancelled the run, a day later
    // by default (2026-09-30 teardown, S-3).
    let turn = tokio::spawn(async move {
        let receipt_actor = actor.clone();
        let result = run_admitted_agent_chat_inner(
            &st,
            &pool,
            company_id,
            thread_id,
            run_id,
            actor,
            turn_context,
            body,
            &mut message,
            bearer_sha,
            expected_binding,
        )
        .await;
        if !result.status().is_success() {
            // release() refuses to replay an input already owned by a dispatch.
            let _ = super::agent_chat_queue::release(&pool, company_id, thread_id, run_id).await;
            super::http_worker::record_governance_refusal(
                &st,
                company_id,
                &receipt_actor,
                "agent_chat_dispatch_refused",
                "chat_thread",
                thread_id.to_string(),
                result.status(),
                &json!({"error":"agent_chat_turn_failed", "run_id":run_id, "thread_id":thread_id}),
            )
            .await;
        }
        result
    });
    match turn.await {
        Ok(response) => response,
        Err(error) => {
            tracing::error!(
                %company_id,
                %thread_id,
                %run_id,
                %error,
                "AgentChat turn task ended without a response"
            );
            // A panic skipped the turn's own settlement. Settle the run if it
            // was opened (RowNotFound means it never was, or already settled)
            // and release the claim so the thread accepts the next turn.
            match super::prompt_receipts::settle_agent_chat_run(
                &settle_pool,
                company_id,
                run_id,
                "error",
            )
            .await
            {
                Ok(()) | Err(sqlx::Error::RowNotFound) => {}
                Err(settle_error) => tracing::error!(
                    %company_id,
                    %run_id,
                    error = %settle_error,
                    "AgentChat run could not be settled after its task ended"
                ),
            }
            if let Err(release_error) =
                super::agent_chat_queue::release(&settle_pool, company_id, thread_id, run_id).await
            {
                tracing::error!(
                    %company_id,
                    %run_id,
                    error = %release_error,
                    "AgentChat claim could not be released after its task ended"
                );
            }
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"agent_chat_turn_failed", "run_id":run_id, "thread_id":thread_id})),
            )
                .into_response()
        }
    }
}

/// The persona block of a bot 1:1 thread, `None` for an ordinary AgentChat
/// thread. A bot thread whose bot left the roster is refused, never answered
/// under a generic identity.
async fn bot_persona_for_thread(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
) -> Result<Option<String>, String> {
    let companion_key: Option<Option<String>> =
        sqlx::query_scalar("SELECT companion_key FROM chat_threads WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(thread_id)
            .fetch_optional(pool)
            .await
            .map_err(|error| format!("bot thread lookup failed: {error}"))?;
    let Some(Some(companion_key)) = companion_key else {
        return Ok(None);
    };
    // Provider chat sessions (`acp-session:…`) have no roster persona.
    if !companion_key.starts_with("agent:") {
        return Ok(None);
    }
    type PersonaRow = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let row: Option<PersonaRow> = sqlx::query_as(
        r#"SELECT name, role, title, briefing, capabilities FROM company_agents
            WHERE company_id=$1 AND ('agent:' || id::text)=$2 AND status <> 'terminated'"#,
    )
    .bind(company_id)
    .bind(&companion_key)
    .fetch_optional(pool)
    .await
    .map_err(|error| format!("bot lookup failed: {error}"))?;
    let Some((name, role, title, briefing, capabilities)) = row else {
        return Err("this bot is no longer in the company roster".to_owned());
    };
    let mut persona = format!("## You are {name}\n\nYou are {name}");
    if let Some(title) = title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        persona.push_str(&format!(", {title}"));
    }
    persona.push_str(&format!(
        ", a Company OS bot ({role}), in a 1:1 conversation with this person. Speak in your own voice and keep to your remit; company policy and tools govern you exactly as any other agent.\n"
    ));
    for (label, text) in [("Briefing", briefing), ("Capabilities", capabilities)] {
        if let Some(text) = text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            persona.push_str(&format!(
                "\n{label}: {}\n",
                super::summary_tree::truncate_utf8(text, 4 * 1024)
            ));
        }
    }
    persona.push_str("\n---\n\n");
    Ok(Some(persona))
}

async fn run_admitted_agent_chat_inner(
    st: &ConsoleState,
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
    actor: String,
    turn_context: VerifiedTurnContext,
    body: AgentChatBody,
    message: &mut String,
    bearer_sha: Option<String>,
    expected_binding: Option<(HostModelBinding, Uuid)>,
) -> axum::response::Response {
    // Every model turn obtains the same per-thread claim, including direct
    // HTTP responses, so a completion wake cannot race an attended turn.
    let (direct_input, queued_inputs) = if !message.is_empty() {
        let generated_key = format!("direct-turn:{run_id}");
        match super::agent_chat_queue::enqueue_and_claim(
            pool,
            company_id,
            thread_id,
            run_id,
            &actor,
            message.as_str(),
            body.idempotency_key.as_deref().unwrap_or(&generated_key),
        )
        .await
        {
            Ok((input_id, inputs)) => (Some((input_id, message.clone())), inputs),
            Err(error) => {
                let status = match error {
                    super::agent_chat_queue::QueueError::Stopped(_) => StatusCode::LOCKED,
                    _ => StatusCode::CONFLICT,
                };
                return (status, Json(json!({"error":error.to_string()}))).into_response();
            }
        }
    } else {
        let claim = if let Some((_, source_run_id)) = expected_binding.as_ref() {
            super::agent_chat_queue::claim_completed_tools(
                pool,
                company_id,
                thread_id,
                run_id,
                *source_run_id,
            )
            .await
        } else {
            super::agent_chat_queue::claim(pool, company_id, thread_id, run_id).await
        };
        match claim {
            Ok(inputs) => (None, inputs),
            Err(error) => {
                let status = match error {
                    super::agent_chat_queue::QueueError::Stopped(_) => StatusCode::LOCKED,
                    _ => StatusCode::CONFLICT,
                };
                return (
                    status,
                    Json(json!({"error":error.to_string(),"thread_id":thread_id})),
                )
                    .into_response();
            }
        }
    };
    *message = queued_inputs
        .iter()
        .map(|input| {
            let content = direct_input
                .as_ref()
                .filter(|(id, _)| *id == input.id)
                .map(|(_, content)| content.as_str())
                .unwrap_or(&input.content);
            format!("[{} input]\n{}", input.kind, content)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    // The thread's whole history reaches the model as its summary-tree view
    // (chat_memory.rs), not as a window of recent turns: every user/assistant
    // message is projected into the thread's memory log and the view tiles all
    // of it. A turn that cannot build its view is refused rather than run
    // without its history.
    let thread_memory = match super::chat_memory_store::ConversationMemory::open(
        pool,
        company_id,
        super::chat_memory_store::MemoryScope::Thread(thread_id),
    )
    .await
    {
        Ok(memory) => memory,
        Err(error) => {
            tracing::warn!(
                target: "hsm_chat_memory",
                company_id = %company_id,
                thread_id = %thread_id,
                error = %error,
                "chat memory could not be opened; refusing the turn"
            );
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": "chat_memory_unavailable",
                    "message": error.to_string(),
                    "thread_id": thread_id,
                })),
            )
                .into_response();
        }
    };
    // Advisory skill routing still reads the latest raw messages; model
    // context is the view.
    let agent_history: Vec<(String, String)> = thread_memory.recent_messages(6);
    // A bot 1:1 thread speaks as its roster bot: the persona is part of the
    // host turn's instructions (the system prompt stays the fixed prefix).
    let bot_persona = match bot_persona_for_thread(pool, company_id, thread_id).await {
        Ok(persona) => persona,
        Err(error) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error": error, "thread_id": thread_id})),
            )
                .into_response();
        }
    };

    // Queue-only writes deliberately return before this point. Responding and
    // obtaining turns first ask the bounded, advisory selector which trusted
    // skill (if any) fits the assembled turn.
    let mut skill_routing = super::agent_chat_skill_routing::prepare(
        pool,
        company_id,
        message,
        &agent_history,
        body.skill_selection_mode,
        body.explicit_skills,
    )
    .await;
    // This legacy Company Console route has no Codex/Claude/Zeron host
    // authority attached to its request.  Treat it as unattended Company OS
    // work and bind it explicitly to the parity-gated company model; never
    // let the ambient process default become an implicit authority.
    let active_company_model: Option<String> =
        match sqlx::query_scalar("SELECT model_id FROM company_active_model WHERE company_id=$1")
            .bind(company_id)
            .fetch_optional(pool)
            .await
        {
            Ok(model) => model,
            Err(error) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "error": "host_model_authority_lookup_failed",
                        "message": error.to_string(),
                        "thread_id": thread_id,
                        "skill_selection": skill_routing.response_json(),
                    })),
                )
                    .into_response();
            }
        };
    let Some(active_company_model) = active_company_model else {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "host_model_authority_missing",
                "message": "Company Console work requires an adopted Company model when no attended host binding is present",
                "thread_id": thread_id,
                "skill_selection": skill_routing.response_json(),
            })),
        )
            .into_response();
    };
    let host_model_binding = match HostModelBinding::company_adopted_fallback(&active_company_model)
    {
        Ok(binding) => binding,
        Err(error) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "host_model_authority_invalid",
                    "message": error,
                    "thread_id": thread_id,
                    "skill_selection": skill_routing.response_json(),
                })),
            )
                .into_response();
        }
    };
    if expected_binding
        .as_ref()
        .is_some_and(|(expected, _)| expected != &host_model_binding)
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":"continuation_model_authority_changed"})),
        )
            .into_response();
    }
    let _llm_permit = match st.acquire_llm_permit(company_id).await {
        Some(p) => p,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "too many concurrent LLM gateway runs; retry shortly",
                    "thread_id": thread_id,
                    "skill_selection": skill_routing.response_json(),
                })),
            )
                .into_response();
        }
    };
    let trace_route =
        trace_router::route_worker_path(Some(pool), Some(company_id), message, None, None).await;
    trace_router::log_decision(
        pool,
        company_id,
        &trace_route,
        None,
        Some(run_id),
        None,
        "agent-chat",
    )
    .await;

    // Build rich company context prefix
    let mut context = build_company_chat_context(pool, company_id, &actor).await;
    if let Some(skill_guidance) = skill_routing.prompt_markdown() {
        context.push_str(&skill_guidance);
    }

    let prompt_raw = format!("{context}\n---\n\n## Message from {actor}\n\n{message}");
    let (reduced_prompt, controller_stats) = apply_typed_combinator_controller(&prompt_raw);
    // The view goes in after the typed controller, which keeps only a few
    // keyword-matched chunks of a long prompt and would shred it.
    let prompt = format!(
        "{}\n\n{}\n\n---\n\n{}{reduced_prompt}",
        super::chat_memory::VIEW_DOC,
        thread_memory.render(),
        bot_persona.as_deref().unwrap_or("")
    );
    tracing::info!(
        target: "hsm_typed_controller",
        company_id = %company_id,
        actor = %actor,
        thread_id = %thread_id,
        applied = controller_stats.applied,
        original_chars = controller_stats.original_chars,
        reduced_chars = controller_stats.reduced_chars,
        chunk_count = controller_stats.chunk_count,
        kept_chunks = controller_stats.kept_chunks,
        "{}", controller_stats.summary()
    );
    if let Err(error) = sqlx::query(
        r#"INSERT INTO chat_thread_messages (thread_id, role, content)
           VALUES ($1, 'system', $2)"#,
    )
    .bind(thread_id)
    .bind(format!(
        "[typed-controller] plan=Split->Filter->Reduce; {}",
        controller_stats.summary()
    ))
    .execute(pool)
    .await
    {
        // Best-effort diagnostic transcript entry; log so a dropped write is
        // visible instead of silently missing from the thread.
        tracing::warn!(
            target: "hsm_typed_controller",
            company_id = %company_id,
            thread_id = %thread_id,
            error = %error,
            "failed to record typed-controller diagnostic message"
        );
    }

    if let Err(error) = super::prompt_receipts::start_agent_chat_run(
        pool,
        company_id,
        run_id,
        thread_id,
        &actor,
        &prompt,
        &[],
        &host_model_binding,
        Some(&turn_context),
    )
    .await
    {
        if !queued_inputs.is_empty() {
            let _ = super::agent_chat_queue::release(pool, company_id, thread_id, run_id).await;
        }
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": format!("agent chat start receipt failed: {error}"),
                "thread_id": thread_id,
                "skill_selection": skill_routing.response_json(),
            })),
        )
            .into_response();
    }
    skill_routing
        .open_decision_episode(
            pool,
            company_id,
            run_id,
            thread_id,
            &actor,
            &turn_context.governance,
        )
        .await;
    let gateway = match self::model_gateway::enter_company_llm_scope(
        pool,
        st.company_db_executor.as_ref(),
        company_id,
        Some(thread_id),
        None,
        run_id,
        bearer_sha,
        None,
        None,
        None,
        None,
    )
    .await
    {
        Ok(gateway) => gateway,
        Err(error) => {
            if !queued_inputs.is_empty() {
                let _ = super::agent_chat_queue::release(pool, company_id, thread_id, run_id).await;
            }
            skill_routing
                .record_terminal_outcome(
                    pool,
                    company_id,
                    run_id,
                    &actor,
                    &turn_context.governance,
                    false,
                )
                .await;
            if let Err(settlement_error) =
                super::prompt_receipts::settle_agent_chat_run(pool, company_id, run_id, "error")
                    .await
            {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "error": format!(
                            "agent chat gateway admission failed ({error}) and its terminal receipt failed: {settlement_error}"
                        ),
                        "thread_id": thread_id,
                        "skill_selection": skill_routing.response_json(),
                    })),
                )
                    .into_response();
            }
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": error,
                    "thread_id": thread_id,
                    "skill_selection": skill_routing.response_json(),
                })),
            )
                .into_response();
        }
    };
    let session_id = super::detached_work::agent_chat_session_id(company_id, run_id);
    // Operator Interrupt/StopTask reach this turn through run steering; the
    // registration deregisters when this function returns.
    let operator_cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (operator_cancel_tx, mut operator_cancel_rx) = tokio::sync::watch::channel(false);
    let steer_cancelled = Arc::clone(&operator_cancelled);
    let (_steer_session, _steer_inputs) = super::run_steer::register_with_cancel(
        run_id,
        false,
        Arc::new(move || {
            // Mark before waking the turn so its settlement always sees the
            // cancel; `send` fails once the turn has ended and dropped its
            // receiver, and then nothing was cancelled.
            steer_cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
            let accepted = operator_cancel_tx.send(true).is_ok();
            if !accepted {
                steer_cancelled.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            accepted
        }),
    );
    let result: Result<String, String> = async {
        let transport_config =
            super::agent_transport_adapter::ChatTransportConfig::from_company_gateway(
                &gateway,
                &host_model_binding,
            )
            .map_err(|error| error.to_string())?;

        // No agent-home task trail: this turn's tool executions are journaled
        // per run in Company OS (`RunScopeToolExecutionJournal` below).
        let mut registry = crate::tools::ToolRegistry::new();
        crate::tools::register_all_tools(&mut registry);
        crate::tools::chat_memory_tool::register_for_conversation(
            &mut registry,
            (*pool).clone(),
            company_id,
            super::chat_memory_store::MemoryScope::Thread(thread_id),
        );
        let mut harness_context = crate::harness::HarnessRunEnvelope::lead_thread(format!(
            "company-chat-{company_id}-{thread_id}"
        ));
        harness_context.principal = Some(turn_context.principal.clone());
        registry.set_harness_context(Some(harness_context));
        registry.set_principal_scope_enforcement(turn_context.enforce_scopes);

        let spill_store = Arc::new(
            super::agent_transport_adapter::CompanyOsSpillStore::new(
                (*pool).clone(),
                company_id,
                run_id,
                None,
                None,
                actor.clone(),
                turn_context.governance.clone(),
            )
            .map_err(|error| error.to_string())?
            .with_recall_session(session_id.clone()),
        );
        super::agent_transport_adapter::install_tool_output_recall(
            &mut registry,
            spill_store.clone(),
            session_id.clone(),
        );

        let registry = Arc::new(tokio::sync::Mutex::new(registry));
        // The background-job tool resolves inner tools through this same
        // registry (weakly, to avoid a cycle) and checks them against the
        // run's sealed guardrail policy, so wrapping a denied tool is refused.
        let background_policy_contract = gateway.guardrail_contract.clone();
        crate::tools::background_job_tool::register_for_run(
            &registry,
            (*pool).clone(),
            crate::tools::background_job_tool::BackgroundJobScope {
                company_id,
                run_id,
                task_id: None,
                session_id: session_id.clone(),
                requested_by: actor.clone(),
                principal: Some(turn_context.principal.clone()),
            },
            Arc::new(move |name: &str| {
                let decision = super::effective_guardrails::tool_decision_from_contract(
                    &background_policy_contract,
                    name,
                );
                if decision.is_executable() {
                    Ok(())
                } else {
                    Err(decision
                        .decisive_evidence()
                        .first()
                        .map(|evidence| evidence.reason_code.clone())
                        .unwrap_or_else(|| "tool_policy_refused".to_owned()))
                }
            }),
        )
        .await;
        let selected = super::effective_guardrails::contract_executable_tools(
            &gateway.guardrail_contract,
            agent_chat_tool_names(&*registry.lock().await, &prompt),
        );
        // Tool file paths resolve inside this thread's own workspace, never
        // against the host: hsm_console refuses rootless tool paths.
        let workspace_root = crate::harness::ensure_thread_workspace_on_disk(
            &crate::harness::appliance_home(),
            &format!("agent-chat-{company_id}-{thread_id}"),
        )
        .await
        .map_err(|error| format!("could not prepare the thread workspace: {error}"))?;
        let application_authority =
            crate::tools::application_authority::ApplicationAuthority::capture(
                pool,
                company_id,
                &turn_context.principal,
            )
            .await?;
        let mut tools = hsm_agent_tools::Tools::builder().without_defaults();
        for name in selected {
            let facade = crate::tools::agent_tools_facade::RegistryBackedToolFacade::from_registry(
                Arc::clone(&registry),
                &name,
            )
            .await?
            .with_application_authority(application_authority.clone())
            .with_company_gateway(gateway.clone())
            .with_workspace_root(workspace_root.clone());
            tools = tools.tool(facade);
        }
        let tools = tools.build().map_err(|error| error.to_string())?;

        let run_scope = super::tool_cycle_journal::ToolCycleJournalRunScope::new(
            (*pool).clone(),
            company_id,
            None,
            run_id,
            session_id.clone(),
        )
        .map_err(|error| error.to_string())?;
        let dispatch_journal = Arc::new(
            super::agent_transport_adapter::RunScopeDispatchJournal::new(run_scope.clone()),
        );
        let tool_journal =
            Arc::new(super::agent_transport_adapter::RunScopeToolExecutionJournal::new(run_scope));
        let guardrail_contract = gateway.guardrail_contract.clone();
        // The sealed contract owns the tool-disclosure mode. Reading it here keeps
        // `require_deferred_tool_discovery` authoritative instead of inert: the
        // AgentChat prompt names `tool_search` on the strength of this value, and
        // `tests/agent_chat_route.rs` fails if the prompt and the wire ever disagree.
        let require_deferred_tool_discovery = guardrail_contract.require_deferred_tool_discovery;
        let observation_projection =
            super::effective_guardrails::observation_projection_policy_from_contract(
                &guardrail_contract,
            );
        let compressor = super::chat_memory_store::GatewayCompressor::new(
            (*pool).clone(),
            company_id,
            run_id,
            transport_config.clone(),
            gateway.clone(),
        )?;
        let token_counter = crate::llm::token_counting::counter_for_model(&transport_config.model);
        let service = super::agent_transport_adapter::HttpChatService::with_company_gateway(
            transport_config,
            dispatch_journal,
            gateway.clone(),
        );
        let executor = hsm_agent_transport::ProviderTurnExecutor::new(
            service,
            hsm_agent_transport::RecoveryCapability::ReconcileOnly,
            hsm_agent_transport::DurableTurnCursor::fresh(),
        )
        // One fixed prefix for every turn and every child (prompt_prefix.rs):
        // provider caches key on these exact bytes.
        .system_prompt(super::prompt_prefix::PromptPrefix::agent_chat().render())
        // Identity by construction: every provider call and tool admission
        // this executor makes carries the run, so the journal can refuse a
        // mis-wired executor and the event stream is joinable to the run.
        .trace_context(hsm_agent_transport::TraceContext::for_run(
            company_id.to_string(),
            run_id.to_string(),
        ))
        // No restored transcript: the turn's history is the memory view in its
        // prompt. No compaction lane and no microcompaction either; the
        // context manager keeps only its receipted per-output truncation.
        .context_config(gateway.context_config.clone())
        .token_counter(token_counter)
        .tools(tools)
        .deferred_tool_discovery(require_deferred_tool_discovery)
        .tool_policy(move |name: &str, _arguments: &Value| {
            super::effective_guardrails::tool_decision_from_contract(&guardrail_contract, name)
        })
        .tool_journal(tool_journal)
        .spill_store(
            spill_store,
            super::agent_transport_adapter::governed_spill_preview_bytes(),
        )
        .observation_projection_policy(observation_projection)
        .evidence_reducer(Arc::new(hsm_agent_transport::DeterministicEvidenceReducer))
        // Detach/undetach controls and landed results are keyed by the same
        // session id this executor runs under; the host outlives the executor.
        .detach_host(Arc::new(super::detached_work::DurableDetachHost::new(
            pool.clone(),
            company_id,
            run_id,
            None,
        )));

        let timeout = std::time::Duration::from_secs(operator_worker_timeout_secs());
        // The turn ends at its timeout or when its run is cancelled, whichever
        // comes first. Chat has no lease heartbeat, so it watches its own
        // durable cancel row; that is how an interrupt, an agent pause, or the
        // company kill switch reaches a turn already in flight.
        let durable_cancel =
            super::run_cancellation::durable_cancel_requested(pool.clone(), company_id, run_id);
        let memory_pool = (*pool).clone();
        let mut thread_memory = thread_memory;
        let compress_budget = super::chat_memory_store::turn_budget(timeout);
        self::model_gateway::with_company_llm_scope(
            gateway,
            super::model_gateway::with_host_model_binding(host_model_binding.clone(), async move {
                let mut runtime = hsm_agent_runtime::RuntimeSession::new(
                    hsm_agent_runtime::RuntimeSurface::Console,
                    &session_id,
                    executor,
                )
                .map_err(|error| error.to_string())?;
                // Only an accepted operator cancel ends the turn early: a
                // dropped sender (`Err`) disables that branch instead of
                // cancelling, so the timeout still bounds the turn. The
                // durable cancel row reaches a turn from any host.
                let cancel = async move {
                    tokio::select! {
                        () = tokio::time::sleep(timeout) => {}
                        Ok(_) = operator_cancel_rx.wait_for(|cancelled| *cancelled) => {}
                        () = durable_cancel => {}
                    }
                };
                // The compressor summarizes what the view still shows raw,
                // alongside the turn and under the same run gateway, for the
                // turns after this one. It starts no call once the turn ends.
                let turn_done = std::sync::atomic::AtomicBool::new(false);
                let turn = async {
                    let outcome = runtime
                        .run_turn_with_cancel(prompt, |_| Ok(()), cancel)
                        .await;
                    turn_done.store(true, std::sync::atomic::Ordering::SeqCst);
                    outcome
                };
                let compression = super::chat_memory_store::compress(
                    &mut thread_memory,
                    &memory_pool,
                    &compressor,
                    compress_budget,
                    &turn_done,
                );
                let (outcome, report) = tokio::join!(turn, compression);
                tracing::info!(
                    target: "hsm_chat_memory",
                    company_id = %company_id,
                    thread_id = %thread_id,
                    run_id = %run_id,
                    calls = report.calls,
                    compressed = report.compressed,
                    verbatim = report.verbatim,
                    fallbacks = report.fallbacks,
                    failures = report.failures,
                    pending_after = report.pending_after,
                    error = report.error.as_deref().unwrap_or(""),
                    "chat memory compression pass"
                );
                match outcome.map_err(|error| error.to_string())? {
                    hsm_agent_runtime::RuntimeTerminal::Completed(turn) => Ok(turn.final_message),
                    hsm_agent_runtime::RuntimeTerminal::Failed(error) => Err(error.to_string()),
                }
            }),
        )
        .await
    }
    .await;

    match result {
        Ok(reply) => {
            if !queued_inputs.is_empty() {
                if let Err(error) =
                    super::agent_chat_queue::settle(pool, company_id, thread_id, run_id, &reply)
                        .await
                {
                    let _ =
                        super::agent_chat_queue::release(pool, company_id, thread_id, run_id).await;
                    let _ = super::prompt_receipts::settle_agent_chat_run(
                        pool, company_id, run_id, "error",
                    )
                    .await;
                    skill_routing
                        .record_terminal_outcome(
                            pool,
                            company_id,
                            run_id,
                            &actor,
                            &turn_context.governance,
                            false,
                        )
                        .await;
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({
                            "error": format!("agent chat input settlement failed: {error}"),
                            "thread_id": thread_id,
                            "skill_selection": skill_routing.response_json(),
                        })),
                    )
                        .into_response();
                }
            }
            skill_routing
                .record_terminal_outcome(
                    pool,
                    company_id,
                    run_id,
                    &actor,
                    &turn_context.governance,
                    true,
                )
                .await;
            Json(json!({
                "operation": if direct_input.is_some() { "respond" } else { "obtain" },
                "obtained_input_count": queued_inputs.len(),
                "reply": reply,
                "actor": actor,
                "company_id": company_id,
                "thread_id": thread_id,
                "skill_selection": skill_routing.response_json(),
                "host_model_binding": host_model_binding,
                "typed_controller": {
                    "plan": "Split -> Filter -> Reduce",
                    "summary": controller_stats.summary(),
                    "applied": controller_stats.applied,
                    "original_chars": controller_stats.original_chars,
                    "reduced_chars": controller_stats.reduced_chars,
                    "chunk_count": controller_stats.chunk_count,
                    "kept_chunks": controller_stats.kept_chunks,
                }
            }))
            .into_response()
        }
        Err(e) => {
            if !queued_inputs.is_empty() {
                let _ = super::agent_chat_queue::release(pool, company_id, thread_id, run_id).await;
            }
            let terminal_status = if operator_cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                "cancelled"
            } else {
                "error"
            };
            if let Err(error) = super::prompt_receipts::settle_agent_chat_run(
                pool,
                company_id,
                run_id,
                terminal_status,
            )
            .await
            {
                skill_routing
                    .record_terminal_outcome(
                        pool,
                        company_id,
                        run_id,
                        &actor,
                        &turn_context.governance,
                        false,
                    )
                    .await;
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "error": format!(
                            "agent chat failed ({e}) and its terminal receipt failed: {error}"
                        ),
                        "thread_id": thread_id,
                        "skill_selection": skill_routing.response_json(),
                    })),
                )
                    .into_response();
            }
            skill_routing
                .record_terminal_outcome(
                    pool,
                    company_id,
                    run_id,
                    &actor,
                    &turn_context.governance,
                    false,
                )
                .await;
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": e,
                    "thread_id": thread_id,
                    "skill_selection": skill_routing.response_json(),
                })),
            )
                .into_response()
        }
    }
}

// ── AI news digest (on-demand, governed) ─────────────────────────────────────

#[derive(sqlx::FromRow, serde::Serialize)]
struct NewsFeedPolicyRow {
    feed_url: String,
    enabled: bool,
    model_id: Option<String>,
    updated_by: String,
    updated_at: String,
}

async fn get_news_feed_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let row = sqlx::query_as::<_, NewsFeedPolicyRow>(
        r#"SELECT feed_url, enabled, model_id, updated_by, updated_at::text
           FROM company_news_feed_policy WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err_json)?;
    Ok(Json(json!({ "configured": row.is_some(), "policy": row })))
}

#[derive(Deserialize)]
struct ConfigureNewsFeedPolicyBody {
    feed_url: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    model_id: Option<String>,
}

fn default_true() -> bool {
    true
}

async fn configure_news_feed_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ConfigureNewsFeedPolicyBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(db_err_json)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, _) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let receipt_id = super::news_feed::configure_news_feed_policy_tx(
        &mut tx,
        company_id,
        &body.feed_url,
        body.enabled,
        body.model_id.as_deref(),
        &actor,
    )
    .await
    .map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    tx.commit().await.map_err(db_err_json)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "receipt_id": receipt_id })),
    ))
}

async fn list_news_digests(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = super::news_digest::list_digests(pool, company_id, 50)
        .await
        .map_err(db_err_json)?;
    Ok(Json(json!({ "digests": rows })))
}

async fn get_news_digest(
    State(st): State<ConsoleState>,
    Path((company_id, digest_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let row = super::news_digest::get_digest(pool, company_id, digest_id)
        .await
        .map_err(db_err_json)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "digest not found" })),
            )
        })?;
    Ok(Json(json!({ "digest": row })))
}

/// On-demand digest run. Registered in `HANDLER_OWNED_ADMISSION_ROUTES`:
/// transaction A authorizes against the fail-closed feed policy and receipts
/// the fetch BEFORE any wire call; the bounded fetch (15s) and synthesis
/// (45s) run with no transaction held — the synthesis inside the company LLM
/// gateway scope (spend caps, kill switch, host model binding); transaction B
/// re-locks, revalidates, and commits the digest row atomically with its
/// `news_digest_created` receipt.
async fn run_news_digest(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.clone() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;

    // Transaction A: authorize against the fail-closed policy and receipt the
    // egress before the wire call (web_run_egress discipline).
    let mut tx = pool.begin().await.map_err(db_err_json)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let policy: Option<(String, bool, Option<String>)> = sqlx::query_as(
        "SELECT feed_url, enabled, model_id
           FROM company_news_feed_policy WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err_json)?;
    let Some((feed_url, true, policy_model)) = policy else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "news feed is not configured or not enabled for this company",
            })),
        ));
    };
    // Model authority: unattended Console work may use only the parity-gated
    // adopted Company model. A feed policy may pin that same model, but it
    // cannot relabel an arbitrary override as company-adopted authority.
    let adopted_model: Option<String> =
        sqlx::query_scalar("SELECT model_id FROM company_active_model WHERE company_id=$1")
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err_json)?;
    let Some(model) = adopted_model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
    else {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            Json(json!({
                "error": "no adopted Company model is available for unattended news synthesis",
            })),
        ));
    };
    if let Some(policy_model) = policy_model
        .as_deref()
        .map(str::trim)
        .filter(|policy_model| !policy_model.is_empty())
    {
        if policy_model != model {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "news feed policy model does not match the adopted Company model",
                    "policy_model": policy_model,
                    "adopted_model": model,
                })),
            ));
        }
    }
    let host_model_binding =
        HostModelBinding::company_adopted_fallback(&model).map_err(|error| {
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": format!("news digest model binding invalid: {error}") })),
            )
        })?;
    // The synthesis is a first-class governed run: the guardrail contract,
    // spend attribution, and lifecycle all anchor to this row, sealed in the
    // same transaction that authorizes the fetch. It carries a real task
    // because Company OS refuses to record LLM spend with no task identity —
    // every model call must be attributable to a unit of work.
    let display_number = next_task_display_number_tx(&mut tx, company_id)
        .await
        .map_err(db_err_json)?;
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks
             (company_id, title, specification, state, owner_persona, priority,
              display_number, requires_human)
           VALUES ($1, $2, $3, 'open', 'daemon', 3, $4, false)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind("AI news digest")
    .bind(format!(
        "On-demand AI news digest synthesis from {feed_url}"
    ))
    .bind(display_number)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err_json)?;
    super::human_preferences::bind_task_subject_tx(&mut tx, company_id, task_id, None, &governance)
        .await
        .map_err(db_err_json)?;
    // `task_lifecycle_authority: none` is the accurate declaration, not a
    // dodge: this handler settles the run AND its task itself, in one
    // transaction, so the run never drives task lifecycle implicitly.
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs (company_id, task_id, external_system, status, summary, meta)
           VALUES ($1, $2, 'news_digest', 'running', 'AI news digest synthesis',
                   '{"task_lifecycle_authority":"none"}'::jsonb)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err_json)?;
    super::effective_guardrails::resolve_and_seal_existing_run_tx(
        &mut tx, company_id, run_id, None, None,
    )
    .await
    .map_err(db_err_json)?;
    record_http_companies_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "news_digest_fetch_authorized",
        "news_feed",
        &company_id.to_string(),
        json!({
            "schema": "company_os.news_digest_fetch_authorized.v1",
            "feed_url": feed_url,
            "model_id": model,
            "run_id": run_id,
        }),
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(db_err_json)?;

    // No transaction held: bounded external fetch, then bounded synthesis.
    // Every failure from here until settlement marks the governed run
    // `error` (best-effort) so the ledger never shows a phantom live run.
    let attempt: Result<
        (
            super::news_feed::FetchedFeed,
            super::news_digest_generation::NewsDigestGenerationResult,
            Option<Value>,
        ),
        (StatusCode, Json<Value>),
    > = async {
        let feed = super::news_feed::fetch_feed(&feed_url)
            .await
            .map_err(|error| (StatusCode::BAD_GATEWAY, Json(json!({ "error": error }))))?;
        let context = super::news_digest_generation::NewsDigestGenerationContext {
            company_id,
            source_url: &feed_url,
            items: &feed.items,
        };
        let executor = super::news_digest_generation::NewsDigestRuntimeExecutor::new(
            &model,
            8192,
            std::time::Duration::from_secs(90),
        )
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error })),
            )
        })?;
        let receipt_handle = executor.receipt_handle();
        // Synthesis runs inside the company LLM gateway scope: spend caps and
        // the kill switch apply against the sealed run, and the executor
        // resolves the exact host model binding minted above instead of any
        // ambient default.
        let _llm_permit = st.acquire_llm_permit(company_id).await.ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "too many concurrent LLM gateway runs; retry shortly" })),
            )
        })?;
        let gateway = self::model_gateway::enter_company_llm_scope(
            &pool,
            st.company_db_executor.as_ref(),
            company_id,
            None,
            Some(task_id),
            run_id,
            hash_bearer_for_audit(&headers),
            None,
            None,
            None,
            None,
        )
        .await
        .map_err(|error| {
            (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": error })),
            )
        })?;
        // The runtime drives the executor on a spawned task, so the admitted
        // gateway + binding travel inside the executor rather than as
        // task-locals around this call.
        let executor = executor.with_gateway_scope(gateway, host_model_binding);
        let generated =
            super::news_digest_generation::generate_digest_with_executor(&context, executor)
                .await
                .map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": error })),
                    )
                })?;
        let provider_receipt = receipt_handle
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .and_then(|receipt| serde_json::to_value(receipt).ok());
        Ok((feed, generated, provider_receipt))
    }
    .await;
    let (feed, generated, provider_receipt) = match attempt {
        Ok(parts) => parts,
        Err(error) => {
            let _ = sqlx::query(
                "UPDATE agent_runs SET status='error', finished_at=now()
                  WHERE company_id=$1 AND id=$2 AND status='running'",
            )
            .bind(company_id)
            .bind(run_id)
            .execute(&pool)
            .await;
            let _ = sqlx::query(
                "UPDATE tasks SET state='blocked' WHERE company_id=$1 AND id=$2 AND state='open'",
            )
            .bind(company_id)
            .bind(task_id)
            .execute(&pool)
            .await;
            return Err(error);
        }
    };
    let (status, fallback_refusal) = match &generated.outcome {
        super::news_digest_generation::DigestOutcome::Completed => {
            (super::news_digest::STATUS_COMPLETED, None)
        }
        super::news_digest_generation::DigestOutcome::Fallback { refusal } => (
            super::news_digest::STATUS_FALLBACK,
            Some(super::work_package_governance::redact_secret_text(refusal)),
        ),
    };
    let generation_receipt = json!({
        "provider": provider_receipt,
        "fallback_refusal": fallback_refusal,
        "run_id": run_id,
    });
    let digest_body = json!({
        "sections": generated.proposal.sections,
        "innovations": generated.proposal.innovations,
        "direction_markdown": generated.proposal.direction_markdown,
        "noise": generated.proposal.noise,
        "follow": generated.proposal.follow,
    });

    // Transaction B: re-lock, revalidate, and commit the row atomically with
    // its receipt. Wrapped like the fetch/synthesis attempt so a failure here
    // — a refused settlement, a lost race — cannot strand the run this
    // handler already committed as `running` in transaction A.
    let persisted: Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> = async {
        let mut tx = pool.begin().await.map_err(db_err_json)?;
        lock_mutation_authority_tx(
            &mut tx,
            company_id,
            super::work_package_governance::SCOPE_POLICY,
        )
        .await?;
        let (actor, _) = revalidate_mutation_admission_tx(
            &mut tx,
            &headers,
            &admission,
            super::work_package_governance::SCOPE_POLICY,
        )
        .await?;
        let section_count = generated.proposal.sections.len();
        let story_count: usize = generated
            .proposal
            .sections
            .iter()
            .map(|s| s.stories.len())
            .sum();
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'news_digest_created', 'news_digest', $1::text, $3, 'info', 'system')
           RETURNING id"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(SqlxJson(super::work_package_governance::redact_value(
            &json!({
                "schema": "company_os.news_digest_created.v1",
                "source_url": feed_url,
                "status": status,
                "fetched_item_count": feed.items.len(),
                "model_id": model,
                "section_count": section_count,
                "story_count": story_count,
                "generation_receipt": generation_receipt,
            }),
        )))
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err_json)?;
        let row = super::news_digest::insert_digest_tx(
            &mut tx,
            super::news_digest::NewDigest {
                company_id,
                status,
                source_url: &feed_url,
                feed_title: feed.feed_title.as_deref(),
                fetched_item_count: i32::try_from(feed.items.len()).unwrap_or(i32::MAX),
                title: &generated.proposal.title,
                lead_markdown: &generated.proposal.lead_markdown,
                digest: &digest_body,
                model_id: Some(&model),
                generation_receipt: Some(&generation_receipt),
                receipt_id,
            },
        )
        .await
        .map_err(db_err_json)?;
        // Settle the governed run and its task in the same transaction as the
        // digest row: the ledger's success and the stored deliverable commit or
        // roll back as one. Settling the task also keeps it out of the automation
        // dispatcher, which claims open daemon-owned tasks.
        sqlx::query(
            "UPDATE agent_runs SET status='success', finished_at=now()
          WHERE company_id=$1 AND id=$2 AND status='running'",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err_json)?;
        // Terminal task states are fenced against raw runtime UPDATEs: go through
        // the canonical settlement, which validates the run binding and writes the
        // terminal receipt. A refusal is surfaced, never silently ignored.
        match super::task_terminal_settlement::settle_task_terminal_tx(
            &mut tx,
            company_id,
            task_id,
            super::task_terminal_settlement::TerminalTaskState::Done,
            Some(run_id),
        )
        .await
        .map_err(db_err_json)?
        {
            Ok(_proof) => {}
            Err(refusal) => {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "news digest task settlement refused",
                        "refusal": refusal.code(),
                    })),
                ));
            }
        }
        tx.commit().await.map_err(db_err_json)?;
        Ok((StatusCode::CREATED, Json(json!({ "digest": row }))))
    }
    .await;
    match persisted {
        Ok(created) => Ok(created),
        Err(error) => {
            let _ = sqlx::query(
                "UPDATE agent_runs SET status='error', finished_at=now()
                  WHERE company_id=$1 AND id=$2 AND status='running'",
            )
            .bind(company_id)
            .bind(run_id)
            .execute(&pool)
            .await;
            Err(error)
        }
    }
}

#[cfg(test)]
#[path = "http_companies_companion_tests.rs"]
mod companion_history_receipt_tests;
