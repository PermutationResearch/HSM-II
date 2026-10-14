//! Company-scoped projection of effective agent capabilities and global safe mode.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

pub(crate) const CAPABILITY_HOME_SCHEMA_V1: &str = "hsm.company_os.capability_home.v1";

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/capability-home",
            get(get_capability_home),
        )
        .route(
            "/api/company/companies/:company_id/capability-home/safe-mode",
            post(set_safe_mode),
        )
}

#[derive(Debug, Deserialize)]
struct SetSafeModeRequest {
    enabled: bool,
    #[serde(default)]
    reason: Option<String>,
}

fn normalize_reason(reason: Option<String>) -> Result<Option<String>, (StatusCode, Json<Value>)> {
    let reason = reason
        .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|value| !value.is_empty());
    if reason
        .as_ref()
        .is_some_and(|value| value.chars().count() > 500)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "safe mode reason must contain at most 500 characters" })),
        ));
    }
    Ok(reason)
}

fn capability_surface(tool_id: &str) -> &'static str {
    if tool_id.starts_with("browser_") || tool_id.contains("browser") {
        "browser"
    } else if tool_id.starts_with("git_") || tool_id.contains("worktree") {
        "version_control"
    } else if tool_id.contains("mcp") {
        "core_mcp"
    } else if tool_id.starts_with("company_") {
        "company_os"
    } else if ["read", "write", "edit", "grep", "find", "bash"].contains(&tool_id)
        || tool_id.contains("file")
        || tool_id.contains("directory")
    {
        "workspace"
    } else {
        "runtime"
    }
}

fn risk_class(effect: &str) -> &'static str {
    match effect {
        "read_only" => "low",
        "network_request" => "medium",
        "file_modification" | "code_execution" | "notification" => "high",
        "external_mutation" | "database_mutation" | "unclassified_mutation" => "critical",
        _ => "critical",
    }
}

fn safe_mode_denies(effect: &str) -> bool {
    effect != "read_only"
}

async fn get_capability_home(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(super::no_db());
    };
    super::verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("capability home begin", error))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| super::db_err("capability home tenant context", error))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let control: Option<(
        bool,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<Uuid>,
    )> = sqlx::query_as(
        r#"SELECT safe_mode,safe_mode_generation,reason,changed_by,
                      changed_at::text,last_receipt_id
               FROM company_runtime_controls WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("capability home control", error))?;
    let active_policy: Option<(String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT version,policy
           FROM runtime_policy_versions
           WHERE company_id=$1 AND is_active=true
           ORDER BY activated_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("capability home runtime policy", error))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("capability home commit", error))?;
    let enabled = control.as_ref().is_some_and(|row| row.0);
    let composition = super::runtime_composition::current();
    let configured_providers = composition
        .manifest
        .providers
        .iter()
        .filter_map(|provider| provider.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    let contract = super::effective_guardrails::resolve_admission_contract(
        super::effective_guardrails::AdmissionGuardrailEvidence {
            runtime_composition_digest: &composition.digest,
            configured_providers,
            active_runtime_policy: active_policy
                .as_ref()
                .map(|(version, policy)| (version.as_str(), &policy.0)),
            task_id: None,
            task_policy: None,
            requested_provider: None,
        },
    )
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("capability policy projection failed: {error}") })),
        )
    })?;
    let capabilities = composition
        .manifest
        .tools
        .iter()
        .filter_map(|tool| {
            let id = tool.get("id")?.as_str()?;
            let effect = tool
                .get("effect")
                .and_then(Value::as_str)
                .unwrap_or("unclassified_mutation");
            let matched_rule = if contract.tool_policy.contains_key(id) {
                id
            } else {
                "*"
            };
            let policy_disposition = contract
                .tool_policy
                .get(matched_rule)
                .copied()
                .unwrap_or(company_os_core::guardrail_contract::ToolDisposition::Deny);
            let denied_by_safe_mode = enabled && safe_mode_denies(effect);
            Some(json!({
                "id": id,
                "surface": capability_surface(id),
                "effect": effect,
                "risk_class": risk_class(effect),
                "configured": true,
                "readiness": {
                    "status": "registered",
                    "evidence": "effective_runtime_composition",
                    "composition_digest": &composition.digest,
                },
                "effective_disposition": if denied_by_safe_mode {
                    json!("deny")
                } else {
                    serde_json::to_value(policy_disposition).unwrap_or_else(|_| json!("deny"))
                },
                "source_policy": {
                    "contract_digest": &contract.digest,
                    "matched_rule": matched_rule,
                    "sources": &contract.sources,
                },
                "safe_mode_effect": if denied_by_safe_mode { "denied" } else { "unchanged" },
            }))
        })
        .collect::<Vec<_>>();
    // Live coverage and freshness: what Company OS knows, which connector or
    // source last synchronized, and what cannot be performed right now. An
    // additive sibling key; consumers destructure the existing keys by name.
    let coverage = super::company_navigator::coverage_map(pool, company_id).await?;

    Ok(Json(json!({
        "schema": CAPABILITY_HOME_SCHEMA_V1,
        "company_id": company_id,
        "safe_mode": {
            "enabled": enabled,
            "generation": control.as_ref().map_or(0, |row| row.1),
            "effect": if enabled { "deny_mutations" } else { "none" },
            "reason": control.as_ref().and_then(|row| row.2.clone()),
            "changed_by": control.as_ref().and_then(|row| row.3.clone()),
            "changed_at": control.as_ref().and_then(|row| row.4.clone()),
            "receipt_id": control.as_ref().and_then(|row| row.5),
        },
        "policy": {
            "effective_guardrail_schema": &contract.schema,
            "effective_guardrail_digest": &contract.digest,
            "sources": &contract.sources,
        },
        "capabilities": capabilities,
        "coverage": coverage,
    })))
}

async fn set_safe_mode(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<SetSafeModeRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(super::no_db());
    };
    super::verify_company(pool, company_id).await?;
    let reason = normalize_reason(request.reason)?;
    if request.enabled && reason.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "enabling safe mode requires a reason" })),
        ));
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("set safe mode begin", error))?;
    super::http_ops::lock_mutation_authority_unchecked_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, auth) =
        super::http_governance::require_policy_admin_tx(&mut tx, company_id, &headers, "").await?;
    let current: Option<(
        bool,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<Uuid>,
    )> = sqlx::query_as(
        r#"SELECT safe_mode,safe_mode_generation,reason,changed_by,
                      changed_at::text,last_receipt_id
               FROM company_runtime_controls WHERE company_id=$1 FOR UPDATE"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("set safe mode current", error))?;

    if current.as_ref().is_some_and(|row| row.0 == request.enabled)
        || (current.is_none() && !request.enabled)
    {
        tx.commit()
            .await
            .map_err(|error| super::db_err("set safe mode replay commit", error))?;
        let enabled = current.as_ref().is_some_and(|row| row.0);
        return Ok(Json(json!({
            "schema": CAPABILITY_HOME_SCHEMA_V1,
            "company_id": company_id,
            "safe_mode": {
                "enabled": enabled,
                "generation": current.as_ref().map_or(0, |row| row.1),
                "effect": if enabled { "deny_mutations" } else { "none" },
                "reason": current.as_ref().and_then(|row| row.2.clone()),
                "changed_by": current.as_ref().and_then(|row| row.3.clone()),
                "changed_at": current.as_ref().and_then(|row| row.4.clone()),
                "receipt_id": current.as_ref().and_then(|row| row.5),
            },
            "changed": false,
        })));
    }

    let generation = current.as_ref().map_or(1, |row| row.1 + 1);
    let governance = super::work_package_governance::governance_context_tx(
        &mut tx,
        company_id,
        &actor,
        super::work_package_governance::SCOPE_POLICY,
        auth.as_ref(),
    )
    .await
    .map_err(|error| super::db_err("set safe mode governance", error))?;
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "global_safe_mode_changed",
        "company_runtime_control",
        &company_id.to_string(),
        json!({
            "schema": "hsm.company_os.global_safe_mode_change.v1",
            "enabled": request.enabled,
            "generation": generation,
            "reason": reason,
            "effect": if request.enabled { "deny_mutations" } else { "none" },
        }),
        &governance,
    )
    .await?;
    let changed_at: String = sqlx::query_scalar(
        r#"INSERT INTO company_runtime_controls
             (company_id,safe_mode,safe_mode_generation,reason,changed_by,changed_at,last_receipt_id)
           VALUES($1,$2,$3,$4,$5,clock_timestamp(),$6)
           ON CONFLICT(company_id) DO UPDATE SET
             safe_mode=EXCLUDED.safe_mode,
             safe_mode_generation=EXCLUDED.safe_mode_generation,
             reason=EXCLUDED.reason,
             changed_by=EXCLUDED.changed_by,
             changed_at=EXCLUDED.changed_at,
             last_receipt_id=EXCLUDED.last_receipt_id
           RETURNING changed_at::text"#,
    )
    .bind(company_id)
    .bind(request.enabled)
    .bind(generation)
    .bind(&reason)
    .bind(&actor)
    .bind(receipt_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| super::db_err("set safe mode write", error))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("set safe mode commit", error))?;

    Ok(Json(json!({
        "schema": CAPABILITY_HOME_SCHEMA_V1,
        "company_id": company_id,
        "safe_mode": {
            "enabled": request.enabled,
            "generation": generation,
            "effect": if request.enabled { "deny_mutations" } else { "none" },
            "reason": reason,
            "changed_by": actor,
            "changed_at": changed_at,
            "receipt_id": receipt_id,
        },
        "changed": true,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn capability_home_reports_safe_mode_disabled_by_default(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('capability-home-default','Capability Home Default') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'capability-owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_capability_home_default";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'capability-owner',$2,'test','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();

        let response = router()
            .with_state(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-capability-home-default"),
                Some(pool),
            ))
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/company/companies/{company_id}/capability-home"
                    ))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["schema"], CAPABILITY_HOME_SCHEMA_V1);
        assert_eq!(body["company_id"], company_id.to_string());
        assert_eq!(body["safe_mode"]["enabled"], false);
        assert_eq!(body["safe_mode"]["effect"], "none");
        let capabilities = body["capabilities"].as_array().expect("capability array");
        assert!(!capabilities.is_empty());
        assert!(capabilities.iter().all(|capability| {
            capability["effective_disposition"].is_string()
                && capability["source_policy"]["contract_digest"].is_string()
                && capability["risk_class"].is_string()
                && capability["safe_mode_effect"] == "unchanged"
        }));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn owner_can_toggle_safe_mode_and_canonical_mutations_fail_closed(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('capability-safe-mode','Capability Safe Mode') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'safe-mode-owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_capability_safe_mode";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'safe-mode-owner',$2,'test','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-capability-safe-mode"),
            Some(pool.clone()),
        );

        async fn set_mode(
            state: ConsoleState,
            company_id: Uuid,
            token: &str,
            enabled: bool,
        ) -> (StatusCode, Value) {
            let response = router()
                .with_state(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!(
                            "/api/company/companies/{company_id}/capability-home/safe-mode"
                        ))
                        .header("content-type", "application/json")
                        .header(
                            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                            token,
                        )
                        .body(Body::from(
                            json!({
                                "enabled": enabled,
                                "reason": enabled.then_some("Incident containment"),
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, serde_json::from_slice(&body).unwrap())
        }

        let (status, first) = set_mode(state.clone(), company_id, token, true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["changed"], true);
        assert_eq!(first["safe_mode"]["enabled"], true);
        assert_eq!(first["safe_mode"]["generation"], 1);
        assert_eq!(first["safe_mode"]["effect"], "deny_mutations");
        assert_eq!(first["safe_mode"]["reason"], "Incident containment");
        let receipt_id = first["safe_mode"]["receipt_id"]
            .as_str()
            .expect("receipt id")
            .to_owned();

        let mut blocked_tx = pool.begin().await.unwrap();
        let (blocked_status, blocked_body) = super::super::http_ops::lock_mutation_authority_tx(
            &mut blocked_tx,
            company_id,
            super::super::work_package_governance::SCOPE_TASKS,
        )
        .await
        .expect_err("safe mode must reject canonical mutation admission");
        assert_eq!(blocked_status, StatusCode::LOCKED);
        assert_eq!(blocked_body.0["error"], "company_global_safe_mode");
        assert_eq!(blocked_body.0["generation"], 1);
        assert_eq!(blocked_body.0["receipt_id"], receipt_id);
        blocked_tx.rollback().await.unwrap();

        let (status, replay) = set_mode(state.clone(), company_id, token, true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replay["changed"], false);
        assert_eq!(replay["safe_mode"]["generation"], 1);
        assert_eq!(replay["safe_mode"]["receipt_id"], receipt_id);

        let (status, disabled) = set_mode(state, company_id, token, false).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(disabled["changed"], true);
        assert_eq!(disabled["safe_mode"]["enabled"], false);
        assert_eq!(disabled["safe_mode"]["generation"], 2);

        let mut admitted_tx = pool.begin().await.unwrap();
        super::super::http_ops::lock_mutation_authority_tx(
            &mut admitted_tx,
            company_id,
            super::super::work_package_governance::SCOPE_TASKS,
        )
        .await
        .expect("disabling safe mode must restore policy-owned mutation admission");
        admitted_tx.rollback().await.unwrap();

        let receipts: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM governance_events
               WHERE company_id=$1 AND action='global_safe_mode_changed'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 2);
    }
}
