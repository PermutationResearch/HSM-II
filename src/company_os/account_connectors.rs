//! Install reviewed account tools in the same transaction as the OAuth account.
//! Calls continue through the normal catalog/admission/receipt HTTP adapter.

mod catalog;
pub(crate) use catalog::{
    account_label, catalog_templates, connector, merge_catalog, tools, AccountConnector,
};

use axum::{http::StatusCode, Json};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

pub(super) async fn install_tools_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    spec: AccountConnector,
) -> Result<Vec<String>, (StatusCode, Json<Value>)> {
    let operations = tools(spec);
    if operations.is_empty() {
        return Ok(vec![]);
    }
    let source_name = format!("company_accounts.{}", spec.key);
    let source_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_tool_sources(company_id,kind,name,source_url,auth,config,status)
           VALUES($1,'openapi_http',$2,$3,'{}'::jsonb,$4,'active')
           ON CONFLICT(company_id,name) DO UPDATE SET config=EXCLUDED.config,status='active',updated_at=NOW()
           WHERE company_tool_sources.config->>'connection_source'='native_oauth'
             AND company_tool_sources.config->>'connector_key'=$5
           RETURNING id"#,
    ).bind(company_id).bind(&source_name).bind(spec.base_url)
        .bind(SqlxJson(json!({"connection_source":"native_oauth","connector_key":spec.key,"provider_key":spec.account_provider})))
        .bind(spec.key).fetch_optional(&mut **tx).await.map_err(|e| super::db_err("account connector tools",e))?;
    let source_id = source_id.ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"The account connector's tool source name is already in use."})),
        )
    })?;
    let accounts: Vec<(String,String)> = sqlx::query_as(
        "SELECT id::text,COALESCE(account_label,'Connected account') FROM connector_accounts WHERE company_id=$1 AND connector_key=$2 AND provider=$3 AND status='active' AND config_meta->>'connection_source'='native_oauth' ORDER BY created_at,id"
    ).bind(company_id).bind(spec.key).bind(spec.account_provider).fetch_all(&mut **tx).await.map_err(|e|super::db_err("account connector choices",e))?;
    let mut keys = Vec::new();
    for op in operations {
        let tool = catalog::descriptor(spec, &op, &accounts);
        let key = tool["tool_key"].as_str().unwrap();
        let result = sqlx::query(
            r#"INSERT INTO company_tool_catalog(company_id,source_id,tool_key,display_name,description,schema,meta,active)
               VALUES($1,$2,$3,$4,$5,$6,$7,TRUE)
               ON CONFLICT(company_id,tool_key) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description,schema=EXCLUDED.schema,meta=EXCLUDED.meta,active=TRUE,updated_at=NOW()
               WHERE company_tool_catalog.source_id=EXCLUDED.source_id"#,
        ).bind(company_id).bind(source_id).bind(key).bind(tool["display_name"].as_str()).bind(tool["description"].as_str())
            .bind(SqlxJson(&tool["schema"])).bind(SqlxJson(&tool["meta"])).execute(&mut **tx).await.map_err(|e|super::db_err("account connector tool",e))?;
        if result.rows_affected() != 1 {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"error":"An account connector tool name is already in use. The account was not activated."}),
                ),
            ));
        }
        keys.push(key.to_string());
    }
    Ok(keys)
}
