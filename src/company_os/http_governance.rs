//! Governance events and policy rules HTTP handlers.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::work_package_governance::{
    governance_context_tx, redact_value, resolve_admin_principal_tx, with_governance, SCOPE_POLICY,
};

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/governance/events",
            get(list_governance).post(post_governance),
        )
        .route(
            "/api/company/companies/:company_id/policies/rules",
            get(list_policy_rules).post(post_policy_rule),
        )
        .route(
            "/api/company/companies/:company_id/policies/evaluate",
            post(evaluate_policy),
        )
}

#[derive(sqlx::FromRow, Serialize)]
pub(crate) struct GovRow {
    id: Uuid,
    actor: String,
    action: String,
    subject_type: String,
    subject_id: String,
    payload: SqlxJson<Value>,
    /// Provenance: 'system' (trusted internal writer) or 'external'
    /// (caller-posted). Surfaced so operators can tell receipts from claims.
    origin: String,
    created_at: String,
}

#[derive(sqlx::FromRow, Serialize)]
struct PolicyRuleRow {
    id: Uuid,
    company_id: Uuid,
    action_type: String,
    risk_level: String,
    amount_min: Option<f64>,
    amount_max: Option<f64>,
    decision_mode: String,
    created_at: String,
    updated_at: String,
}

#[derive(Default, Deserialize)]
struct ListGovernanceQuery {
    action: Option<String>,
    subject_id: Option<String>,
    limit: Option<i64>,
    /// Keyset cursor from a previous page's `next_before`
    /// (`<created_at>|<id>`); returns strictly older events.
    before: Option<String>,
}

/// Parse a `next_before` cursor into its (created_at, id) key.
fn parse_before_cursor(
    cursor: Option<&str>,
) -> Result<Option<(chrono::DateTime<chrono::Utc>, Uuid)>, (StatusCode, Json<Value>)> {
    let Some(cursor) = cursor.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let invalid = || {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"before must be a next_before cursor from a previous page"})),
        )
    };
    let (at, id) = cursor.rsplit_once('|').ok_or_else(invalid)?;
    let at = chrono::DateTime::parse_from_rfc3339(at)
        .map_err(|_| invalid())?
        .with_timezone(&chrono::Utc);
    let id = Uuid::parse_str(id).map_err(|_| invalid())?;
    Ok(Some((at, id)))
}

async fn list_governance(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListGovernanceQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = query.limit.unwrap_or(200);
    if !(1..=200).contains(&limit) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"limit must be between 1 and 200"})),
        ));
    }
    let action = query
        .action
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let subject_id = query
        .subject_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let before = parse_before_cursor(query.before.as_deref())?;
    // Keyset paging over (created_at, id): an auditor can walk the whole
    // ledger page by page instead of seeing only the newest 200 events.
    let rows = sqlx::query_as::<_, GovRow>(
        r#"SELECT id, actor, action, subject_type, subject_id, payload, origin,
                  to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS created_at
           FROM governance_events
           WHERE company_id = $1
             AND ($2::text IS NULL OR action = $2)
             AND ($3::text IS NULL OR subject_id = $3)
             AND ($5::timestamptz IS NULL OR (created_at, id) < ($5, $6))
           ORDER BY created_at DESC, id DESC LIMIT $4"#,
    )
    .bind(company_id)
    .bind(action)
    .bind(subject_id)
    .bind(limit)
    .bind(before.map(|(at, _)| at))
    .bind(before.map(|(_, id)| id))
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let next_before = (rows.len() as i64 == limit)
        .then(|| {
            rows.last()
                .map(|row| format!("{}|{}", row.created_at, row.id))
        })
        .flatten();
    Ok(Json(json!({
        "events": rows,
        "next_before": next_before,
        "filters": {"action": action, "subject_id": subject_id, "limit": limit},
    })))
}

#[derive(Deserialize)]
struct PostGovBody {
    actor: String,
    action: String,
    subject_type: String,
    subject_id: String,
    #[serde(default)]
    payload: Value,
}

fn redact_caller_text(value: &str) -> String {
    redact_value(&json!({ "value": value.trim() }))
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or("[redacted]")
        .to_string()
}

async fn post_governance(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PostGovBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.actor.trim().is_empty() || body.action.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "actor and action required" })),
        ));
    }
    // Defense in depth alongside the origin='system' gate filters: the
    // `authored_*` receipt namespace (and internal receipt actions) belong to
    // trusted internal writers only. Rejecting them here keeps caller-posted
    // rows from even resembling receipts.
    let requested_action = body.action.trim().to_ascii_lowercase();
    if requested_action.starts_with("authored_") || requested_action == "policy_rule_created" {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "the authored_* receipt namespace is reserved for internal governance writers"
            })),
        ));
    }
    let action = redact_caller_text(&body.action);
    let subject_type = redact_caller_text(&body.subject_type);
    let subject_id = redact_caller_text(&body.subject_id);
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_POLICY,
    )
    .await?;
    if body.actor.trim() != actor {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "actor does not match authenticated principal" })),
        ));
    }
    let mut payload = redact_value(&body.payload);
    if let Some(map) = payload.as_object_mut() {
        map.remove("governance");
    }
    let payload = with_governance(payload, &governance);
    // `origin = 'external'` is stamped by the endpoint and cannot be overridden
    // by the caller. This is what lets a caller post any action name (even one a
    // system path also uses) without ever being read back as a system-authored
    // receipt — the fail-closed replacement for a maintained action denylist.
    let row = sqlx::query_as::<_, GovRow>(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, $3, $4, $5, $6, 'external')
           RETURNING id, actor, action, subject_type, subject_id, payload, origin, created_at::text"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "event": row }))))
}

#[derive(Deserialize)]
struct PostPolicyRuleBody {
    action_type: String,
    risk_level: String,
    #[serde(default)]
    amount_min: Option<f64>,
    #[serde(default)]
    amount_max: Option<f64>,
    decision_mode: String,
    /// Claimed principal; honored only during pre-token bootstrap, otherwise
    /// validated against the authenticated principal token.
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Deserialize)]
struct EvaluatePolicyBody {
    action_type: String,
    risk_level: String,
    #[serde(default)]
    amount: Option<f64>,
}

pub(crate) async fn require_policy_admin_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed: &str,
) -> Result<(String, Option<Value>), (StatusCode, Json<Value>)> {
    let (actor, auth) =
        resolve_admin_principal_tx(tx, company_id, headers, claimed, "operator").await?;
    // Authority principals are humans: a row wired to a model adapter carries
    // no owner/admin authority whatever its `role` says (review finding AG-3,
    // same predicate as `http_ops::admit_company_mutation_guard`).
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if !is_admin {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({ "error": "active owner/admin principal required for policy rule changes" }),
            ),
        ));
    }
    Ok((actor, auth))
}

pub(crate) fn normalize_risk(v: &str) -> Option<&'static str> {
    match v.trim().to_ascii_lowercase().as_str() {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "critical" => Some("critical"),
        _ => None,
    }
}

pub(crate) fn normalize_decision(v: &str) -> Option<&'static str> {
    match v.trim().to_ascii_lowercase().as_str() {
        "auto" => Some("auto"),
        "admin_required" => Some("admin_required"),
        "blocked" => Some("blocked"),
        _ => None,
    }
}

async fn list_policy_rules(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, PolicyRuleRow>(
        r#"SELECT id, company_id, action_type, risk_level,
                  amount_min::float8 as amount_min, amount_max::float8 as amount_max,
                  decision_mode, created_at::text, updated_at::text
           FROM policy_rules
           WHERE company_id = $1
           ORDER BY action_type, risk_level, amount_min NULLS FIRST, created_at"#,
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
    Ok(Json(json!({ "rules": rows })))
}

async fn post_policy_rule(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PostPolicyRuleBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let action = body.action_type.trim().to_ascii_lowercase();
    if action.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "action_type required" })),
        ));
    }
    let Some(risk) = normalize_risk(&body.risk_level) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "risk_level must be low|medium|high|critical" })),
        ));
    };
    let Some(decision) = normalize_decision(&body.decision_mode) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "decision_mode must be auto|admin_required|blocked" })),
        ));
    };
    if let (Some(min), Some(max)) = (body.amount_min, body.amount_max) {
        if min > max {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "amount_min must be <= amount_max" })),
            ));
        }
    }

    // Policy rules directly steer policy evaluation (including prioritized
    // "blocked" decisions), so creating one is authority administration: it
    // must resolve an authenticated admin principal and leave a receipt.
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let claimed = body.actor.as_deref().unwrap_or("").trim();
    let (actor, auth) = require_policy_admin_tx(&mut tx, company_id, &headers, claimed).await?;

    let row = sqlx::query_as::<_, PolicyRuleRow>(
        r#"INSERT INTO policy_rules (company_id, action_type, risk_level, amount_min, amount_max, decision_mode)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING id, company_id, action_type, risk_level,
                     amount_min::float8 as amount_min, amount_max::float8 as amount_max,
                     decision_mode, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&action)
    .bind(risk)
    .bind(body.amount_min)
    .bind(body.amount_max)
    .bind(decision)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_POLICY, auth.as_ref())
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, 'policy_rule_created', 'policy_rule', $3, $4, 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(row.id.to_string())
    .bind(SqlxJson(with_governance(
        redact_value(&json!({
            "action_type": action,
            "risk_level": risk,
            "decision_mode": decision,
            "amount_min": body.amount_min,
            "amount_max": body.amount_max,
        })),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "rule": row, "governance": governance })),
    ))
}

async fn evaluate_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<EvaluatePolicyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let action = body.action_type.trim().to_ascii_lowercase();
    if action.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "action_type required" })),
        ));
    }
    let Some(risk) = normalize_risk(&body.risk_level) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "risk_level must be low|medium|high|critical" })),
        ));
    };

    let matched = sqlx::query_as::<_, PolicyRuleRow>(
        r#"SELECT id, company_id, action_type, risk_level,
                  amount_min::float8 as amount_min, amount_max::float8 as amount_max,
                  decision_mode, created_at::text, updated_at::text
           FROM policy_rules
           WHERE company_id = $1
             AND action_type = $2
             AND risk_level = $3
             AND ($4::float8 IS NULL OR amount_min IS NULL OR amount_min <= $4::float8)
             AND ($4::float8 IS NULL OR amount_max IS NULL OR amount_max >= $4::float8)
           ORDER BY
             CASE decision_mode
               WHEN 'blocked' THEN 0
               WHEN 'admin_required' THEN 1
               ELSE 2
             END,
             amount_min DESC NULLS LAST,
             created_at
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(action.clone())
    .bind(risk)
    .bind(body.amount)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    if let Some(rule) = matched {
        return Ok(Json(json!({
            "decision_mode": rule.decision_mode,
            "matched_rule": rule,
            "reason": "matched_company_rule"
        })));
    }

    Ok(Json(json!({
        "decision_mode": "admin_required",
        "matched_rule": Value::Null,
        "reason": "no_matching_rule_default_admin_required",
        "action_type": action,
        "risk_level": risk,
    })))
}

#[cfg(test)]
mod governance_boundary_tests {

    /// tbh.1 fail-closed default: seed a governed principal (agent + token +
    /// scoped delegation) so mutating handlers are reachable in tests.
    async fn governed_headers_for(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        name: &str,
        scope: &str,
    ) -> HeaderMap {
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_gov_{}_{}", name, Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
        .bind(agent_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(scope)
        .bind(grantor_id)
        .bind(agent_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }
    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    async fn direct_governance_event_redacts_caller_payload_before_persistence(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('gov-boundary-redaction', 'Governance Boundary') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let governed = governed_headers_for(
            &pool,
            company_id,
            "operator",
            crate::company_os::work_package_governance::SCOPE_POLICY,
        )
        .await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-governance-boundary-test"),
            Some(pool.clone()),
        );

        let (_, response) = post_governance(
            State(state),
            Path(company_id),
            governed.clone(),
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "operator".into(),
                platform_authority: false,
            }),
            Json(PostGovBody {
                actor: "operator".to_string(),
                action: "boundary_test".to_string(),
                subject_type: "test".to_string(),
                subject_id: "redaction".to_string(),
                payload: json!({
                    "api_key": "must-not-land",
                    "innocent": "aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY",
                    "safe": "keep me",
                    "governance": {"auth_mode":"forged","identity":{"actor_kind":"registered_agent"}}
                }),
            }),
        )
        .await
        .expect("event accepted");

        assert_eq!(response["event"]["payload"]["api_key"], json!("[redacted]"));
        assert_eq!(
            response["event"]["payload"]["innocent"],
            json!("[redacted]")
        );
        assert_eq!(response["event"]["payload"]["safe"], json!("keep me"));
        assert_ne!(
            response["event"]["payload"]["governance"]["auth_mode"],
            json!("forged")
        );
        // tbh.1 fail-closed default: posting a governance event now requires a
        // governed principal, so the receipt names a registered agent. The
        // "unverified" actor_kind was only reachable while a tokenless caller
        // could still write — that posture is gone. The forgery guard above
        // (auth_mode != "forged") is what this test actually protects.
        assert_eq!(
            response["event"]["payload"]["governance"]["identity"]["actor_kind"],
            json!("registered_agent")
        );
        let stored: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id = $1 AND action = 'boundary_test'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("stored event");
        assert_eq!(stored.0, response["event"]["payload"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn caller_posted_events_are_marked_external_not_system(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('gov-forgery', 'Governance Forgery') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let governed = governed_headers_for(
            &pool,
            company_id,
            "operator",
            crate::company_os::work_package_governance::SCOPE_POLICY,
        )
        .await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-governance-forgery-test"),
            Some(pool.clone()),
        );
        // A caller may post any action name — even one a system path also uses
        // (`task_created`). We no longer maintain a denylist to forbid this.
        let (status, _) = post_governance(
            State(state),
            Path(company_id),
            governed.clone(),
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "operator".into(),
                platform_authority: false,
            }),
            Json(PostGovBody {
                actor: "operator".into(),
                action: "task_created".into(),
                subject_type: "task".into(),
                subject_id: "forged".into(),
                payload: json!({}),
            }),
        )
        .await
        .expect("caller event accepted");
        assert_eq!(status, StatusCode::CREATED);
        // But it is stamped origin='external' by the endpoint, so a
        // system-trusting lookup (origin='system') can never read it back as a
        // genuine receipt. This is fail-closed: the caller cannot set origin.
        let origin: String = sqlx::query_scalar(
            "SELECT origin FROM governance_events WHERE company_id=$1 AND action='task_created'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("stored event");
        assert_eq!(origin, "external");
        let forged_as_system: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM governance_events WHERE company_id=$1 AND action='task_created' AND origin='system'",
        )
        .bind(company_id)
        .fetch_optional(&pool)
        .await
        .unwrap();
        assert!(
            forged_as_system.is_none(),
            "caller-posted event must not be readable as a system receipt"
        );
    }
}

#[cfg(test)]
mod authority_hardening_tests {
    use super::*;
    use axum::extract::{Path, State};

    #[sqlx::test(migrations = "./migrations")]
    async fn caller_posts_cannot_use_the_receipt_namespace(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('gov-reserved-ns', 'Gov Reserved NS') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-gov-reserved-ns-test"),
            Some(pool.clone()),
        );
        let denied = post_governance(
            State(state),
            Path(company_id),
            HeaderMap::new(),
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "attacker".into(),
                platform_authority: false,
            }),
            Json(PostGovBody {
                actor: "attacker".to_string(),
                action: "authored_halo_trace_report".to_string(),
                subject_type: "halo".to_string(),
                subject_id: "forged".to_string(),
                payload: json!({ "report": { "diagnoses": [] } }),
            }),
        )
        .await;
        let (status, _) = denied.expect_err("receipt namespace must be rejected");
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn policy_rules_require_admin_authority_and_leave_receipts(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('policy-rule-auth', 'Policy Rule Auth') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-policy-rule-auth-test"),
            Some(pool.clone()),
        );

        // Without an owner/admin the claimed actor is refused.
        let denied = post_policy_rule(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PostPolicyRuleBody {
                action_type: "spend".to_string(),
                risk_level: "high".to_string(),
                amount_min: None,
                amount_max: None,
                decision_mode: "blocked".to_string(),
                actor: Some("nobody".to_string()),
            }),
        )
        .await;
        let (status, _) = denied.expect_err("non-admin cannot create policy rules");
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Pre-token bootstrap: an active owner may create a rule; it leaves a receipt.
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role, status) VALUES ($1, 'owner', 'owner', 'active')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed owner");
        let (status, Json(resp)) = post_policy_rule(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PostPolicyRuleBody {
                action_type: "spend".to_string(),
                risk_level: "high".to_string(),
                amount_min: None,
                amount_max: None,
                decision_mode: "blocked".to_string(),
                actor: Some("owner".to_string()),
            }),
        )
        .await
        .expect("owner creates rule");
        assert_eq!(status, StatusCode::CREATED);
        assert!(
            resp["rule"]["id"].is_string()
                || resp["rule"]["id"].is_number()
                || !resp["rule"]["id"].is_null()
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='policy_rule_created' AND actor='owner' AND origin='system'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("receipt count");
        assert_eq!(receipts, 1, "rule creation must leave an authored receipt");
        let scope: String = sqlx::query_scalar(
            "SELECT payload#>>'{governance,scope}' FROM governance_events WHERE company_id=$1 AND action='policy_rule_created'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("policy receipt scope");
        assert_eq!(scope, SCOPE_POLICY);

        // Once a principal token exists, an unauthenticated claim is refused.
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
                .await
                .expect("mint token");
        assert_eq!(bootstrap["seeded"], json!(true));
        let denied = post_policy_rule(
            State(state),
            Path(company_id),
            HeaderMap::new(),
            Json(PostPolicyRuleBody {
                action_type: "spend".to_string(),
                risk_level: "low".to_string(),
                amount_min: None,
                amount_max: None,
                decision_mode: "auto".to_string(),
                actor: Some("owner".to_string()),
            }),
        )
        .await;
        let (status, _) = denied.expect_err("claimed actor refused once tokens exist");
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// Review finding AG-3: a model-backed agent's `role` is a job title. An
    /// authenticated agent wired to an adapter whose role reads `admin` must not
    /// pass `require_policy_admin_tx`, the gate every policy-rule write uses.
    #[sqlx::test(migrations = "./migrations")]
    async fn model_backed_admin_cannot_create_policy_rules(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('policy-rule-model-admin', 'Policy Rule Model Admin') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id, name, role, status, adapter_type) VALUES ($1, 'model-admin', 'admin', 'active', 'claude_code') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed model-backed admin");
        let token = "hsm_pt_policy_rule_model_admin";
        sqlx::query(
            "INSERT INTO company_principal_tokens (company_id, principal, token_hash, created_by, principal_kind, principal_id) VALUES ($1, 'model-admin', $2, 'test', 'company_agent', $3)",
        )
        .bind(company_id)
        .bind(crate::company_os::work_package_governance::hash_principal_token(token))
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("seed principal token");
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-policy-rule-model-admin-test"),
            Some(pool.clone()),
        );

        let denied = post_policy_rule(
            State(state),
            Path(company_id),
            headers,
            Json(PostPolicyRuleBody {
                action_type: "spend".to_string(),
                risk_level: "high".to_string(),
                amount_min: None,
                amount_max: None,
                decision_mode: "auto".to_string(),
                actor: Some("model-admin".to_string()),
            }),
        )
        .await;
        let (status, _) = denied.expect_err("a model-backed agent carries no admin authority");
        assert_eq!(status, StatusCode::FORBIDDEN);
        let rules: i64 =
            sqlx::query_scalar("SELECT count(*) FROM policy_rules WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("rule count");
        assert_eq!(rules, 0, "a refused caller must not have written a rule");
    }
}
