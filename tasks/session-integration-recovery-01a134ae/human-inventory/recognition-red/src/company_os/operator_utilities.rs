//! Read-only operator utilities for Company OS.
//!
//! These are intentionally thin adapters over canonical projections.  They do
//! not create a second task/run ledger and they never claim that a provider
//! command executed.  The single route keeps the vocabulary stable for CLI,
//! MCP, and Console clients while each utility returns a typed payload.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

pub const OPERATOR_UTILITY_SCHEMA_V1: &str = "hsm.company_os.operator_utility.v1";

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/operator/:utility",
            get(get_operator_utility),
        )
        .route(
            "/api/company/companies/:company_id/operator/canary",
            post(post_operator_canary),
        )
}

#[derive(Debug, Deserialize)]
struct UtilityQuery {
    #[serde(default)]
    run_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
}

fn internal(label: &str, error: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":format!("{label}: {error}")})),
    )
}

fn redact(value: Value) -> Value {
    super::work_package_governance::redact_value(&value)
}

/// The single source of truth for which utility names `get_operator_utility`
/// will dispatch. Shared with the unit test below so a change to this
/// whitelist cannot silently drift from what the test asserts is covered.
fn is_known_utility(utility: &str) -> bool {
    matches!(
        utility,
        "doctor" | "status" | "usage" | "cost" | "mcp" | "context" | "stats"
    )
}

async fn get_operator_utility(
    State(st): State<ConsoleState>,
    Path((company_id, utility)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Query(query): Query<UtilityQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db_read_only.as_ref().or(st.company_db.as_ref()) else {
        return Err(no_db());
    };
    let actor = super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let utility = utility.trim().to_ascii_lowercase();
    if utility == "canary" {
        return Err((
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({"error":"the canary utility mutates receipt state and requires POST"})),
        ));
    }
    if !is_known_utility(&utility) {
        return Err((
            StatusCode::NOT_FOUND,
            Json(
                json!({"error":"unknown operator utility","allowed":["doctor","status","usage","cost","mcp","context","stats","canary"]}),
            ),
        ));
    }
    verify_company(pool, company_id).await?;
    let payload = match utility.as_str() {
        "doctor" => doctor(pool, company_id).await?,
        "status" => status(pool, company_id).await?,
        "usage" => usage(pool, company_id, query.limit.unwrap_or(50)).await?,
        "cost" => cost(pool, company_id, query.limit.unwrap_or(50)).await?,
        "mcp" => mcp(pool, company_id).await?,
        "context" => {
            let Some(run_id) = query.run_id else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":"context utility requires run_id"})),
                ));
            };
            context(pool, company_id, run_id).await?
        }
        "stats" => stats(pool, company_id).await?,
        _ => unreachable!(),
    };
    Ok(Json(json!({
        "schema": OPERATOR_UTILITY_SCHEMA_V1,
        "company_id": company_id,
        "utility": utility,
        "authenticated_principal": actor,
        "read_only": true,
        "payload": payload,
    })))
}

/// POST-only: the negative-path canary deliberately drives governance
/// deny-paths and receipts each observed refusal into `governance_events`
/// (hsm-control-liveness-0qzh). It writes only its own receipts and
/// heartbeats, so it needs the writable pool and the mutation admission the
/// POST surface already carries.
async fn post_operator_canary(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let actor = super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    verify_company(pool, company_id).await?;
    let payload =
        super::control_liveness::run_negative_path_canaries(pool, company_id, &actor).await?;
    Ok(Json(json!({
        "schema": OPERATOR_UTILITY_SCHEMA_V1,
        "company_id": company_id,
        "utility": "canary",
        "authenticated_principal": actor,
        "read_only": false,
        "payload": payload,
    })))
}

async fn doctor(pool: &sqlx::PgPool, company_id: Uuid) -> Result<Value, (StatusCode, Json<Value>)> {
    let payload: Value = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
          'checks', jsonb_build_array(
            jsonb_build_object(
              'id','worker_binding_admission',
              'ok',NOT EXISTS(
                SELECT 1 FROM agent_runs
                 WHERE company_id=$1
                   AND status IN ('running','waiting','deferred')
                   AND COALESCE(meta->>'execution_mode','') IN ('worker','unattended')
                   AND meta->'host_model_binding' IS NULL),
              'reason',CASE WHEN EXISTS(
                SELECT 1 FROM agent_runs
                 WHERE company_id=$1
                   AND status IN ('running','waiting','deferred')
                   AND COALESCE(meta->>'execution_mode','') IN ('worker','unattended')
                   AND meta->'host_model_binding' IS NULL)
                THEN 'active unattended run lacks immutable host authority'
                ELSE 'all active worker runs have an authority snapshot' END),
            jsonb_build_object(
              'id','execution_receipt_columns',
              'ok',to_regclass('public.run_execution_events') IS NOT NULL
                AND (SELECT count(*) = 9
                       FROM information_schema.columns
                      WHERE table_schema='public'
                        AND table_name='run_execution_events'
                        AND column_name = ANY(ARRAY[
                          'provider','requested_model','effective_model','model_source',
                          'host_model_binding','prompt_tokens','completion_tokens',
                          'total_tokens','cost_usd']::text[])),
              'reason',CASE
                WHEN to_regclass('public.run_execution_events') IS NULL
                  THEN 'run_execution_events receipt ledger is missing'
                WHEN (SELECT count(*) = 9
                        FROM information_schema.columns
                       WHERE table_schema='public'
                         AND table_name='run_execution_events'
                         AND column_name = ANY(ARRAY[
                           'provider','requested_model','effective_model','model_source',
                           'host_model_binding','prompt_tokens','completion_tokens',
                           'total_tokens','cost_usd']::text[]))
                  THEN 'all immutable model, usage, and cost receipt columns are present'
                ELSE 'run_execution_events exists but one or more receipt columns are missing'
              END,
              'missing_columns',COALESCE((
                SELECT jsonb_agg(required.column_name ORDER BY required.column_name)
                  FROM unnest(ARRAY[
                    'provider','requested_model','effective_model','model_source',
                    'host_model_binding','prompt_tokens','completion_tokens',
                    'total_tokens','cost_usd']::text[]) AS required(column_name)
                 WHERE NOT EXISTS (
                   SELECT 1
                     FROM information_schema.columns present
                    WHERE present.table_schema='public'
                      AND present.table_name='run_execution_events'
                      AND present.column_name=required.column_name)),
                '[]'::jsonb)),
            jsonb_build_object(
              'id','company_model_authority',
              'ok',EXISTS(SELECT 1 FROM company_active_model WHERE company_id=$1),
              'reason',CASE WHEN EXISTS(SELECT 1 FROM company_active_model WHERE company_id=$1)
                THEN 'company-adopted fallback authority is available'
                ELSE 'no adopted fallback is available; unattended admission must fail closed' END)
          ),
          'contract',jsonb_build_object('fail_closed',true,'mutations',false)
        )"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|error| internal("operator doctor", error))?;
    Ok(payload)
}

async fn status(pool: &sqlx::PgPool, company_id: Uuid) -> Result<Value, (StatusCode, Json<Value>)> {
    let payload: Value = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
          'runs',jsonb_build_object(
             'running',(SELECT count(*) FROM agent_runs WHERE company_id=$1 AND status='running'),
             'waiting',(SELECT count(*) FROM agent_runs WHERE company_id=$1 AND status IN ('waiting','deferred')),
             'terminal',(SELECT count(*) FROM agent_runs WHERE company_id=$1 AND status IN ('success','error','cancelled'))),
          'tasks',jsonb_build_object(
             'open',(SELECT count(*) FROM tasks WHERE company_id=$1 AND state NOT IN ('done','closed','cancelled')),
             'terminal',(SELECT count(*) FROM tasks WHERE company_id=$1 AND state IN ('done','closed','cancelled'))),
          'connectors',jsonb_build_object(
             'configured',(SELECT count(*) FROM company_connectors WHERE company_id=$1),
             'disabled',(SELECT count(*) FROM company_connectors WHERE company_id=$1 AND status='disabled'),
             'error',(SELECT count(*) FROM company_connectors WHERE company_id=$1 AND status='error')),
          'model_authority',(SELECT row_to_json(model)::jsonb FROM company_active_model model WHERE model.company_id=$1 LIMIT 1)
        )"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|error| internal("operator status", error))?;
    Ok(payload)
}

async fn usage(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let limit = limit.clamp(1, 200);
    let receipt_columns_available =
        super::run_execution_events::model_receipt_columns_available(pool)
            .await
            .map_err(|error| internal("operator usage schema check", error))?;
    let usage_sql = if receipt_columns_available {
        r#"SELECT COALESCE(jsonb_agg(row_to_json(grouped)::jsonb ORDER BY grouped.total_tokens DESC),'[]'::jsonb)
           FROM (SELECT COALESCE(provider,'unknown') AS provider,
                        COALESCE(effective_model,model,'unknown') AS model,
                        count(*)::bigint AS events,
                        COALESCE(sum(prompt_tokens),0)::bigint AS prompt_tokens,
                        COALESCE(sum(completion_tokens),0)::bigint AS completion_tokens,
                        COALESCE(sum(total_tokens),0)::bigint AS total_tokens,
                        COALESCE(sum(cost_usd),0)::double precision AS cost_usd
                   FROM run_execution_events
                  WHERE company_id=$1
                  GROUP BY provider,COALESCE(effective_model,model,'unknown')
                  ORDER BY total_tokens DESC LIMIT $2) grouped"#
    } else {
        // The receipt JSON is written by the compatibility append path before
        // the typed columns exist.  Regex guards keep malformed historical
        // payloads from turning a read-only operator view into a cast error.
        r#"SELECT COALESCE(jsonb_agg(row_to_json(grouped)::jsonb ORDER BY grouped.total_tokens DESC),'[]'::jsonb)
           FROM (SELECT COALESCE(payload->'receipt'->>'provider','unknown') AS provider,
                        COALESCE(payload->'receipt'->>'effective_model',model,'unknown') AS model,
                        count(*)::bigint AS events,
                        COALESCE(sum(CASE WHEN payload->'receipt'->>'prompt_tokens' ~ '^[0-9]+$'
                                          THEN (payload->'receipt'->>'prompt_tokens')::bigint ELSE 0 END),0)::bigint AS prompt_tokens,
                        COALESCE(sum(CASE WHEN payload->'receipt'->>'completion_tokens' ~ '^[0-9]+$'
                                          THEN (payload->'receipt'->>'completion_tokens')::bigint ELSE 0 END),0)::bigint AS completion_tokens,
                        COALESCE(sum(CASE WHEN payload->'receipt'->>'total_tokens' ~ '^[0-9]+$'
                                          THEN (payload->'receipt'->>'total_tokens')::bigint ELSE 0 END),0)::bigint AS total_tokens,
                        COALESCE(sum(CASE WHEN payload->'receipt'->>'cost_usd' ~ '^([0-9]+([.][0-9]*)?|[.][0-9]+)([eE][+-]?[0-9]+)?$'
                                          THEN (payload->'receipt'->>'cost_usd')::double precision ELSE 0 END),0)::double precision AS cost_usd
                   FROM run_execution_events
                  WHERE company_id=$1
                  GROUP BY COALESCE(payload->'receipt'->>'provider','unknown'),
                           COALESCE(payload->'receipt'->>'effective_model',model,'unknown')
                  ORDER BY total_tokens DESC LIMIT $2) grouped"#
    };
    let rows: Value = sqlx::query_scalar(usage_sql)
        .bind(company_id)
        .bind(limit)
        .fetch_one(pool)
        .await
        .map_err(|error| internal("operator usage", error))?;
    Ok(json!({"groups":rows,"accounting":"run_execution_events","limit":limit}))
}

async fn cost(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let limit = limit.clamp(1, 200);
    let receipt_columns_available =
        super::run_execution_events::model_receipt_columns_available(pool)
            .await
            .map_err(|error| internal("operator cost schema check", error))?;
    let cost_sql = if receipt_columns_available {
        r#"SELECT COALESCE(jsonb_agg(row_to_json(grouped)::jsonb ORDER BY grouped.cost_usd DESC),'[]'::jsonb)
           FROM (SELECT date_trunc('day',ts)::date AS day,
                        COALESCE(provider,'unknown') AS provider,
                        COALESCE(effective_model,model,'unknown') AS model,
                        COALESCE(sum(cost_usd),0)::double precision AS cost_usd,
                        COALESCE(sum(total_tokens),0)::bigint AS total_tokens,
                        count(*)::bigint AS events
                   FROM run_execution_events
                  WHERE company_id=$1
                  GROUP BY date_trunc('day',ts)::date,provider,COALESCE(effective_model,model,'unknown')
                  ORDER BY cost_usd DESC LIMIT $2) grouped"#
    } else {
        r#"SELECT COALESCE(jsonb_agg(row_to_json(grouped)::jsonb ORDER BY grouped.cost_usd DESC),'[]'::jsonb)
           FROM (SELECT date_trunc('day',ts)::date AS day,
                        COALESCE(payload->'receipt'->>'provider','unknown') AS provider,
                        COALESCE(payload->'receipt'->>'effective_model',model,'unknown') AS model,
                        COALESCE(sum(CASE WHEN payload->'receipt'->>'cost_usd' ~ '^([0-9]+([.][0-9]*)?|[.][0-9]+)([eE][+-]?[0-9]+)?$'
                                          THEN (payload->'receipt'->>'cost_usd')::double precision ELSE 0 END),0)::double precision AS cost_usd,
                        COALESCE(sum(CASE WHEN payload->'receipt'->>'total_tokens' ~ '^[0-9]+$'
                                          THEN (payload->'receipt'->>'total_tokens')::bigint ELSE 0 END),0)::bigint AS total_tokens,
                        count(*)::bigint AS events
                   FROM run_execution_events
                  WHERE company_id=$1
                  GROUP BY date_trunc('day',ts)::date,
                           COALESCE(payload->'receipt'->>'provider','unknown'),
                           COALESCE(payload->'receipt'->>'effective_model',model,'unknown')
                  ORDER BY cost_usd DESC LIMIT $2) grouped"#
    };
    let rows: Value = sqlx::query_scalar(cost_sql)
        .bind(company_id)
        .bind(limit)
        .fetch_one(pool)
        .await
        .map_err(|error| internal("operator cost", error))?;
    let total_sql = if receipt_columns_available {
        "SELECT COALESCE(sum(cost_usd),0)::double precision FROM run_execution_events WHERE company_id=$1"
    } else {
        r#"SELECT COALESCE(sum(CASE WHEN payload->'receipt'->>'cost_usd' ~ '^([0-9]+([.][0-9]*)?|[.][0-9]+)([eE][+-]?[0-9]+)?$'
                                   THEN (payload->'receipt'->>'cost_usd')::double precision ELSE 0 END),0)::double precision
             FROM run_execution_events WHERE company_id=$1"#
    };
    let total: f64 = sqlx::query_scalar(total_sql)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|error| internal("operator cost total", error))?;
    Ok(
        json!({"total_cost_usd":total,"groups":rows,"accounting":"run_execution_events","limit":limit}),
    )
}

async fn mcp(pool: &sqlx::PgPool, company_id: Uuid) -> Result<Value, (StatusCode, Json<Value>)> {
    let rows: Vec<(
        Uuid,
        String,
        String,
        String,
        String,
        SqlxJson<Value>,
        SqlxJson<Value>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        r#"SELECT connector.id,connector.connector_key,connector.label,connector.provider_key,
                      connector.status,connector.policy,connector.metadata,
                      connector.last_success_at::text,connector.last_failure_at::text
                 FROM company_connectors connector
                WHERE connector.company_id=$1
                ORDER BY connector.updated_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| internal("operator mcp", error))?;
    let connectors = rows
        .into_iter()
        .map(|(id,key,label,provider,status,policy,metadata,last_success,last_failure)| {
            let capabilities = metadata.0.get("capabilities").cloned().unwrap_or_else(|| json!([]));
            let resources = metadata.0.get("resources").cloned().unwrap_or_else(|| json!([]));
            let prompts = metadata.0.get("prompts").cloned().unwrap_or_else(|| json!([]));
            json!({
                "id":id,
                "connector_id":key,
                "label":label,
                "provider":provider,
                "status":status,
                "enabled":status != "disabled",
                "capabilities":redact(capabilities),
                "resources":redact(resources),
                "prompts":redact(prompts),
                "elicitation_pending":metadata.0.get("elicitation_pending").and_then(Value::as_bool).unwrap_or(false),
                "policy":redact(policy.0),
                "last_success_at":last_success,
                "last_failure_at":last_failure,
                "oauth":"status-only; credentials are not exposed",
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
        "connectors":connectors,
        "transport_actions":["status","capabilities","resources","prompts","oauth_status"],
        "governed_actions":["enable","disable","reconnect","oauth_begin","elicitation_response"],
        "unavailable_effects":"provider transport actions remain typed and fail closed until a live connector executor is attached",
    }))
}

async fn context(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let row: Option<(String, Option<Uuid>, SqlxJson<Value>)> =
        sqlx::query_as("SELECT status,task_id,meta FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(pool)
            .await
            .map_err(|error| internal("operator context", error))?;
    let Some((status, task_id, meta)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"run not found"})),
        ));
    };
    let envelope = meta.0.get("execution_envelope");
    let accounting = envelope.and_then(|value| value.get("context_accounting"));
    let digest = |key: &str| {
        envelope
            .and_then(|value| value.get(key))
            .or_else(|| meta.0.get(key))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let component = |key: &str, fallback: Value| {
        accounting
            .and_then(|value| value.get(key))
            .cloned()
            .map(|value| json!({"redacted":true,"accounting":value}))
            .unwrap_or(fallback)
    };
    Ok(json!({
        "run_id":run_id,
        "task_id":task_id,
        "status":status,
        "system_prompt":{"redacted":true,"digest":digest("prompt_digest")},
        "tools":component("tools", json!({"redacted":true,"source":"server-owned capability catalog"})),
        "deferred_tools":component("deferred_tools", json!({"redacted":true})),
        "memory":component("memory", json!({"redacted":true})),
        "messages":component("messages", json!({"redacted":true})),
        "attachments":component("attachments", json!({"redacted":true})),
        "model_window":accounting.and_then(|value|value.get("model_window")).or_else(||meta.0.get("model_window")),
        "reserved_output_budget":accounting.and_then(|value|value.get("reserved_output_budget")).or_else(||meta.0.get("reserved_output_budget")),
        "compaction":accounting.and_then(|value|value.get("compaction")).cloned().or_else(||envelope.and_then(|value|value.get("compaction")).cloned()).unwrap_or_else(||json!({"state":"unknown"})),
        "context_accounting":accounting.cloned().unwrap_or_else(||json!({"available":false,"redacted":true})),
        "context_digest":digest("context_digest"),
        "host_model_binding":meta.0.get(super::host_model_binding::HOST_MODEL_BINDING_META_KEY),
    }))
}

async fn stats(pool: &sqlx::PgPool, company_id: Uuid) -> Result<Value, (StatusCode, Json<Value>)> {
    let receipt_columns_available =
        super::run_execution_events::model_receipt_columns_available(pool)
            .await
            .map_err(|error| internal("operator stats schema check", error))?;
    let model_events_sql = if receipt_columns_available {
        "(SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND (provider IS NOT NULL OR effective_model IS NOT NULL))"
    } else {
        "(SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND (payload->'receipt'->>'provider' IS NOT NULL OR payload->'receipt'->>'effective_model' IS NOT NULL))"
    };
    let sql = format!(
        r#"SELECT jsonb_build_object(
          'companies',1,
          'tasks',(SELECT count(*) FROM tasks WHERE company_id=$1),
          'runs',(SELECT count(*) FROM agent_runs WHERE company_id=$1),
          'execution_events',(SELECT count(*) FROM run_execution_events WHERE company_id=$1),
          'model_events',{model_events_sql},
          'connectors',(SELECT count(*) FROM company_connectors WHERE company_id=$1),
          'skills',(SELECT count(*) FROM company_skills WHERE company_id=$1)
        )"#
    );
    let payload: Value = sqlx::query_scalar(&sql)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|error| internal("operator stats", error))?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utility_vocabulary_is_explicit() {
        // Exercises the real router whitelist (`is_known_utility`) rather than
        // a hand-copied literal, so a drift in that whitelist is caught here.
        for utility in [
            "doctor", "status", "usage", "cost", "mcp", "context", "stats",
        ] {
            assert!(is_known_utility(utility), "{utility} should be known");
        }
        for utility in ["canary", "sessions", "", "DOCTOR", "unknown"] {
            assert!(!is_known_utility(utility), "{utility} should be unknown");
        }
    }

    #[test]
    fn mcp_redaction_does_not_change_public_shape() {
        let value = redact(json!({"capabilities":["tools"],"api_key":"secret"}));
        assert_eq!(value["capabilities"][0], "tools");
        assert_ne!(value["api_key"], "secret");
    }
}
