//! Company OS-owned email management contract.
//!
//! Providers and plugins transport/authenticate mail. This module owns the
//! connected-state projection and the selectable execution hint that Company
//! OS attaches to email work. It deliberately stores no provider secret and
//! does not create a second email ledger.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::adapter_protocol::{adapter_manifest, HSM_NATIVE_WORKER_ID};
use super::work_package_governance::SCOPE_CONNECTORS;
use super::{db_err, no_db, verify_company};

pub const EMAIL_MANAGEMENT_CONTRACT_VERSION: &str = "hsm.company_os.email_management.v1";

const EMAIL_PROVIDERS: &[&str] = &[
    "gmail",
    "imap_smtp",
    "microsoft_graph",
    "microsoft_365_mail",
    "outlook",
    "office365",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedEmailManagement {
    pub connector_id: Uuid,
    pub connector_key: String,
    pub provider_key: String,
    pub connected: bool,
    pub inbound_enabled: bool,
    pub outbound_enabled: bool,
    pub worker_backend: String,
    pub worker_cli: Option<String>,
    pub worker_persona: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ConfigureEmailManagementBody {
    #[serde(default)]
    worker_backend: Option<String>,
    #[serde(default)]
    worker_cli: Option<String>,
    #[serde(default)]
    worker_persona: Option<String>,
    #[serde(default)]
    inbound_enabled: Option<bool>,
    /// This only enables the governed Company OS outbox. Provider sends still
    /// require the existing email approval path.
    #[serde(default)]
    outbound_enabled: Option<bool>,
}

#[derive(Debug, sqlx::FromRow)]
struct EmailConnectorRow {
    id: Uuid,
    connector_key: String,
    provider_key: String,
    status: String,
    policy: SqlxJson<Value>,
    metadata: SqlxJson<Value>,
    account_connected: bool,
    account_ref: Option<String>,
    account_label: Option<String>,
}

fn normalized(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

pub fn is_email_provider(provider: &str) -> bool {
    EMAIL_PROVIDERS.contains(&provider.trim().to_ascii_lowercase().as_str())
}

fn connected(row: &EmailConnectorRow) -> bool {
    row.account_connected
        || matches!(
            row.status.trim().to_ascii_lowercase().as_str(),
            "connected" | "active" | "healthy"
        )
}

fn worker_config(metadata: &Value) -> (String, Option<String>, Option<String>) {
    let config = metadata.get("email_management").unwrap_or(&Value::Null);
    let backend = normalized(config.get("worker_backend").and_then(Value::as_str))
        .unwrap_or_else(|| HSM_NATIVE_WORKER_ID.to_string());
    let cli = normalized(config.get("worker_cli").and_then(Value::as_str));
    let persona = normalized(config.get("worker_persona").and_then(Value::as_str));
    (backend, cli, persona)
}

fn resolved(row: &EmailConnectorRow) -> ResolvedEmailManagement {
    let (worker_backend, worker_cli, worker_persona) = worker_config(&row.metadata.0);
    ResolvedEmailManagement {
        connector_id: row.id,
        connector_key: row.connector_key.clone(),
        provider_key: row.provider_key.clone(),
        connected: connected(row),
        inbound_enabled: row
            .policy
            .0
            .get("inbound_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        outbound_enabled: row
            .policy
            .0
            .get("outbound_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        worker_backend,
        worker_cli,
        worker_persona,
    }
}

async fn email_connector_rows(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    connector_key: Option<&str>,
) -> Result<Vec<EmailConnectorRow>, sqlx::Error> {
    sqlx::query_as::<_, EmailConnectorRow>(
        r#"SELECT c.id, c.connector_key, c.provider_key, c.status, c.policy, c.metadata,
                  EXISTS(
                    SELECT 1 FROM connector_accounts a
                    WHERE a.company_id = c.company_id
                      AND lower(a.provider) = lower(c.provider_key)
                      AND (a.connector_key IS NULL OR a.connector_key = c.connector_key)
                      AND a.status IN ('active','connected','healthy')
                  ) AS account_connected,
                  (SELECT a.account_ref FROM connector_accounts a
                   WHERE a.company_id = c.company_id
                     AND lower(a.provider) = lower(c.provider_key)
                     AND (a.connector_key IS NULL OR a.connector_key = c.connector_key)
                     AND a.status IN ('active','connected','healthy')
                   ORDER BY a.updated_at DESC LIMIT 1) AS account_ref,
                  (SELECT a.account_label FROM connector_accounts a
                   WHERE a.company_id = c.company_id
                     AND lower(a.provider) = lower(c.provider_key)
                     AND (a.connector_key IS NULL OR a.connector_key = c.connector_key)
                     AND a.status IN ('active','connected','healthy')
                   ORDER BY a.updated_at DESC LIMIT 1) AS account_label
           FROM company_connectors c
           WHERE c.company_id = $1
             AND lower(c.provider_key) = ANY($2)
             AND ($3::text IS NULL OR c.connector_key = $3)
           ORDER BY lower(c.connector_key)"#,
    )
    .bind(company_id)
    .bind(EMAIL_PROVIDERS)
    .bind(connector_key)
    .fetch_all(pool)
    .await
}

pub async fn resolve_for_gateway(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    connector_key: Option<&str>,
) -> Result<Option<ResolvedEmailManagement>, sqlx::Error> {
    let rows = sqlx::query_as::<_, EmailConnectorRow>(
        r#"SELECT c.id, c.connector_key, c.provider_key, c.status, c.policy, c.metadata,
                  EXISTS(
                    SELECT 1 FROM connector_accounts a
                    WHERE a.company_id = c.company_id
                      AND lower(a.provider) = lower(c.provider_key)
                      AND (a.connector_key IS NULL OR a.connector_key = c.connector_key)
                      AND a.status IN ('active','connected','healthy')
                  ) AS account_connected,
                  NULL::text AS account_ref, NULL::text AS account_label
           FROM company_connectors c
           WHERE c.company_id = $1
             AND lower(c.provider_key) = ANY($2)
             AND ($3::text IS NULL OR c.connector_key = $3)
           ORDER BY CASE WHEN c.connector_key = $3 THEN 0 ELSE 1 END,
                    c.updated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(EMAIL_PROVIDERS)
    .bind(
        connector_key
            .map(str::trim)
            .filter(|value| !value.is_empty()),
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(rows.map(|row| resolved(&row)).filter(|item| item.connected))
}

fn validate_worker(
    backend: Option<&str>,
    cli: Option<&str>,
) -> Result<(String, Option<String>), String> {
    let requested = backend
        .unwrap_or(HSM_NATIVE_WORKER_ID)
        .trim()
        .to_ascii_lowercase();
    let (canonical, default_cli) = match requested.as_str() {
        "native" | "hsm_native_worker" | "native_hermes" | "hermes" => {
            (HSM_NATIVE_WORKER_ID.to_string(), None)
        }
        "openclaw" | "openclaw_2" | "openclaw_2.0" | "vendor_cli:openclaw" => (
            "vendor_cli:openclaw".to_string(),
            Some("openclaw".to_string()),
        ),
        "daemon_cli" | "remote_daemon" => {
            let cli = normalized(cli).ok_or("worker_cli is required for daemon_cli")?;
            ("remote_daemon".to_string(), Some(cli))
        }
        value if value.starts_with("vendor_cli:") => {
            if adapter_manifest(&value).is_none() {
                return Err(format!("unknown Company OS vendor adapter {value}"));
            }
            (value.to_string(), normalized(cli))
        }
        _ => return Err(
            "worker_backend must be native, openclaw, daemon_cli, or a known vendor_cli:<provider>"
                .to_string(),
        ),
    };
    let selected_cli = normalized(cli).or(default_cli);
    if canonical == "vendor_cli:openclaw"
        && selected_cli
            .as_deref()
            .is_some_and(|value| value != "openclaw")
    {
        return Err("vendor_cli:openclaw must execute the openclaw CLI".to_string());
    }
    if selected_cli
        .as_deref()
        .is_some_and(|value| value.len() > 128)
    {
        return Err("worker_cli must be at most 128 characters".to_string());
    }
    Ok((canonical, selected_cli))
}

fn public_projection(row: &EmailConnectorRow) -> Value {
    let item = resolved(row);
    json!({
        "connector_id": item.connector_id,
        "connector_key": item.connector_key,
        "provider_key": item.provider_key,
        "connector_status": row.status,
        "connected": item.connected,
        "managed": item.connected && item.inbound_enabled,
        "account_ref": row.account_ref,
        "account_label": row.account_label,
        "worker": {
            "backend": item.worker_backend,
            "cli": item.worker_cli,
            "persona": item.worker_persona,
        },
        "capabilities": ["read", "triage", "summarize", "task_create", "draft_reply", "thread_follow_up", "label", "archive", "delete", "send"],
        "safety": {
            "company_os_owns": ["task_identity", "thread_identity", "policy", "approval", "outbox", "receipts"],
            "provider_supplies": ["authentication", "mail_transport", "message_store"],
            "send_archive_delete_require_approval": true,
        },
    })
}

async fn get_management(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let rows = email_connector_rows(pool, company_id, None)
        .await
        .map_err(|e| db_err("email_management.list", e))?;
    Ok(Json(json!({
        "schema": EMAIL_MANAGEMENT_CONTRACT_VERSION,
        "ownership": "company_os",
        "connected_provider_is_managed_by_company_os": rows.iter().any(|row| connected(row)),
        "connectors": rows.iter().map(public_projection).collect::<Vec<_>>(),
    })))
}

async fn configure_management(
    State(st): State<ConsoleState>,
    Path((company_id, connector_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
    axum::extract::Extension(admission): axum::extract::Extension<
        super::http_api::VerifiedMutationAdmission,
    >,
    Json(body): Json<ConfigureEmailManagementBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    let connector_key = connector_key.trim().to_ascii_lowercase();
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("email_management.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CONNECTORS).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_CONNECTORS,
    )
    .await?;
    let current = sqlx::query_as::<_, EmailConnectorRow>(
        r#"SELECT c.id, c.connector_key, c.provider_key, c.status, c.policy, c.metadata,
                  EXISTS(SELECT 1 FROM connector_accounts a
                    WHERE a.company_id=c.company_id AND lower(a.provider)=lower(c.provider_key)
                      AND (a.connector_key IS NULL OR a.connector_key=c.connector_key)
                      AND a.status IN ('active','connected','healthy')) AS account_connected,
                  NULL::text AS account_ref, NULL::text AS account_label
           FROM company_connectors c
           WHERE c.company_id=$1 AND c.connector_key=$2"#,
    )
    .bind(company_id)
    .bind(&connector_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("email_management.connector", e))?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"email connector not found"})),
        )
    })?;
    if !is_email_provider(&current.provider_key) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"connector is not an email provider"})),
        ));
    }
    let (worker_backend, worker_cli) =
        validate_worker(body.worker_backend.as_deref(), body.worker_cli.as_deref())
            .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({"error":error}))))?;
    let worker_persona = normalized(body.worker_persona.as_deref());
    if worker_persona
        .as_deref()
        .is_some_and(|value| value.len() > 128)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"worker_persona must be at most 128 characters"})),
        ));
    }
    if worker_backend != HSM_NATIVE_WORKER_ID && worker_persona.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"worker_persona is required for an external email worker"})),
        ));
    }
    let config = json!({
        "contract": EMAIL_MANAGEMENT_CONTRACT_VERSION,
        "worker_backend": worker_backend,
        "worker_cli": worker_cli,
        "worker_persona": worker_persona,
        "inbound_enabled": body.inbound_enabled.unwrap_or(true),
        "outbound_mode": "approval_required",
    });
    let policy = json!({
        "inbound_enabled": body.inbound_enabled.unwrap_or(true),
        "outbound_enabled": body.outbound_enabled.unwrap_or(false),
        "send_requires_approval": true,
        "archive_requires_approval": true,
        "delete_requires_approval": true,
    });
    let row = sqlx::query_as::<_, EmailConnectorRow>(
        r#"UPDATE company_connectors
           SET metadata=metadata || jsonb_build_object('email_management',$3::jsonb),
               policy=policy || $4::jsonb,
               updated_at=NOW()
           WHERE company_id=$1 AND connector_key=$2
           RETURNING id, connector_key, provider_key, status, policy, metadata,
                     EXISTS(SELECT 1 FROM connector_accounts a
                       WHERE a.company_id=company_connectors.company_id
                         AND lower(a.provider)=lower(company_connectors.provider_key)
                         AND (a.connector_key IS NULL OR a.connector_key=company_connectors.connector_key)
                         AND a.status IN ('active','connected','healthy')) AS account_connected,
                     NULL::text AS account_ref, NULL::text AS account_label"#,
    )
    .bind(company_id)
    .bind(&connector_key)
    .bind(SqlxJson(config))
    .bind(SqlxJson(policy))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("email_management.configure", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx, company_id, &actor, "email_management_configured", "connector", &row.id.to_string(),
        json!({"connector_key":row.connector_key,"worker_backend":resolved(&row).worker_backend,"worker_cli":resolved(&row).worker_cli}), &governance,
    ).await?;
    tx.commit()
        .await
        .map_err(|e| db_err("email_management.commit", e))?;
    Ok(Json(
        json!({"schema":EMAIL_MANAGEMENT_CONTRACT_VERSION,"connector":public_projection(&row)}),
    ))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/email/management",
            get(get_management),
        )
        .route(
            "/api/company/companies/:company_id/email/management/:connector_key",
            put(configure_management),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    async fn seed_read_principal(pool: &sqlx::PgPool, company_id: Uuid, name: &str) -> String {
        let principal_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_agents(company_id,name,role,status)
               VALUES($1,$2,'owner','active') RETURNING id"#,
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let raw = format!("hsmp_email_read_{name}_{company_id}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens(
                   company_id,principal,token_hash,created_by,principal_kind,principal_id
               ) VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(
            &raw,
        ))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        raw
    }

    #[test]
    fn recognizes_outlook_and_imap_provider_keys() {
        assert!(is_email_provider("microsoft_graph"));
        assert!(is_email_provider("IMAP_SMTP"));
        assert!(!is_email_provider("slack"));
    }

    #[test]
    fn worker_selector_keeps_openclaw_and_custom_daemon_distinct() {
        assert_eq!(
            validate_worker(Some("openclaw_2.0"), None).unwrap(),
            ("vendor_cli:openclaw".into(), Some("openclaw".into()))
        );
        assert_eq!(
            validate_worker(Some("daemon_cli"), Some("my-company-daemon")).unwrap(),
            ("remote_daemon".into(), Some("my-company-daemon".into()))
        );
        assert!(validate_worker(Some("daemon_cli"), None).is_err());
    }

    #[test]
    fn unknown_vendor_adapters_fail_closed() {
        assert!(validate_worker(Some("vendor_cli:not-installed"), None).is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn email_management_read_requires_a_company_bound_principal(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('email-read-auth','Email Read Auth') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('email-read-foreign','Email Read Foreign') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let valid_token = seed_read_principal(&pool, company_id, "email-reader").await;
        let foreign_token =
            seed_read_principal(&pool, other_company_id, "foreign-email-reader").await;
        let app = router().with_state(ConsoleState::new("/tmp/email-read-auth".into(), Some(pool)));
        let uri = format!("/api/company/companies/{company_id}/email/management");

        let missing = app
            .clone()
            .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);

        let foreign = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        foreign_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(foreign.status(), StatusCode::UNAUTHORIZED);

        let valid = app
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        valid_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(valid.status(), StatusCode::OK);
    }
}
