//! Company OS schema catalog tools — search, describe, draft compilation, safe SQL, evolution.

use reqwest::Client;
use serde_json::{json, Value};

use super::company_os_tools::{
    company_api_base, inject_company_tool_defaults, resolve_company_id_param,
};
use super::{Tool, ToolOutput};

fn schema_http_client() -> Client {
    Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .unwrap_or_else(|_| Client::new())
}

fn governed_analytics_profile() -> Result<bool, String> {
    company_os_core::deployment_profile::CompanyOsDeploymentProfile::from_environment()
        .map(|profile| profile.requires_approved_analytics_queries())
        .map_err(|error| error.to_string())
}

async fn company_id_from_params(params: &mut Value) -> Result<String, String> {
    inject_company_tool_defaults(params);
    resolve_company_id_param(params).ok_or_else(|| {
        "set company_id or HSM_COMPANY_ID (or task_id for llm-context resolution)".into()
    })
}

pub struct CompanySchemaCatalogTool {
    client: Client,
}

impl CompanySchemaCatalogTool {
    pub fn new() -> Self {
        Self {
            client: schema_http_client(),
        }
    }
}

impl Default for CompanySchemaCatalogTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanySchemaCatalogTool {
    fn name(&self) -> &str {
        "company_schema_catalog"
    }

    fn description(&self) -> &str {
        "List registered database sources and table counts (Company OS ledger + optional external). \
         Auto-syncs on first use. GET …/schema-catalog/sources."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        let company_id = match company_id_from_params(&mut p).await {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(e),
        };
        let url = format!(
            "{}/api/company/companies/{}/schema-catalog/sources",
            company_api_base(),
            urlencoding::encode(&company_id)
        );
        match super::company_os_tools::apply_company_bearer(self.client.get(&url))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                ToolOutput::success(r.text().await.unwrap_or_default())
            }
            Ok(r) => ToolOutput::error(format!("company_schema_catalog HTTP {}", r.status())),
            Err(e) => ToolOutput::error(format!("company_schema_catalog: {e}")),
        }
    }
}

pub struct CompanySchemaSearchTool {
    client: Client,
}

impl CompanySchemaSearchTool {
    pub fn new() -> Self {
        Self {
            client: schema_http_client(),
        }
    }
}

impl Default for CompanySchemaSearchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanySchemaSearchTool {
    fn name(&self) -> &str {
        "company_schema_search"
    }

    fn description(&self) -> &str {
        "Search schema catalog by table/column/business name. GET …/schema-catalog/search."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "q": { "type": "string" },
                "limit": { "type": "integer" },
                "source_id": { "type": "string" }
            },
            "required": ["q"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        let company_id = match company_id_from_params(&mut p).await {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(e),
        };
        let q = p.get("q").and_then(|v| v.as_str()).unwrap_or("").trim();
        if q.is_empty() {
            return ToolOutput::error("company_schema_search: q is required");
        }
        let mut url = format!(
            "{}/api/company/companies/{}/schema-catalog/search?q={}",
            company_api_base(),
            urlencoding::encode(&company_id),
            urlencoding::encode(q)
        );
        if let Some(sid) = p.get("source_id").and_then(|v| v.as_str()) {
            url.push_str(&format!("&source_id={}", urlencoding::encode(sid)));
        }
        if let Some(lim) = p.get("limit").and_then(|v| v.as_i64()) {
            url.push_str(&format!("&limit={lim}"));
        }
        match super::company_os_tools::apply_company_bearer(self.client.get(&url))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                ToolOutput::success(r.text().await.unwrap_or_default())
            }
            Ok(r) => ToolOutput::error(format!("company_schema_search HTTP {}", r.status())),
            Err(e) => ToolOutput::error(format!("company_schema_search: {e}")),
        }
    }
}

pub struct CompanySchemaDescribeTool {
    client: Client,
}

impl CompanySchemaDescribeTool {
    pub fn new() -> Self {
        Self {
            client: schema_http_client(),
        }
    }
}

impl Default for CompanySchemaDescribeTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanySchemaDescribeTool {
    fn name(&self) -> &str {
        "company_schema_describe"
    }

    fn description(&self) -> &str {
        "Inspect table columns, types, and business semantics. GET …/schema-catalog/describe."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "table_schema": { "type": "string" },
                "table_name": { "type": "string" },
                "source_id": { "type": "string" }
            },
            "required": ["table_schema", "table_name"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        let company_id = match company_id_from_params(&mut p).await {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(e),
        };
        let schema = p
            .get("table_schema")
            .and_then(|v| v.as_str())
            .unwrap_or("public");
        let table = match p.get("table_name").and_then(|v| v.as_str()) {
            Some(t) if !t.is_empty() => t,
            _ => return ToolOutput::error("company_schema_describe: table_name required"),
        };
        let mut url = format!(
            "{}/api/company/companies/{}/schema-catalog/describe?table_schema={}&table_name={}",
            company_api_base(),
            urlencoding::encode(&company_id),
            urlencoding::encode(schema),
            urlencoding::encode(table)
        );
        if let Some(sid) = p.get("source_id").and_then(|v| v.as_str()) {
            url.push_str(&format!("&source_id={}", urlencoding::encode(sid)));
        }
        match super::company_os_tools::apply_company_bearer(self.client.get(&url))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                ToolOutput::success(r.text().await.unwrap_or_default())
            }
            Ok(r) => ToolOutput::error(format!("company_schema_describe HTTP {}", r.status())),
            Err(e) => ToolOutput::error(format!("company_schema_describe: {e}")),
        }
    }
}

pub struct CompanySqlQueryTool {
    client: Client,
}

/// Model-facing draft authoring; approval remains a separate human HTTP decision.
#[derive(Debug)]
pub struct CompanyAnalyticsCompileTool {
    client: Client,
}

impl CompanyAnalyticsCompileTool {
    pub fn new() -> Self {
        Self {
            client: schema_http_client(),
        }
    }
}

impl Default for CompanyAnalyticsCompileTool {
    fn default() -> Self {
        Self::new()
    }
}

fn analytics_compile_body(params: &Value) -> Result<Value, String> {
    let object = params
        .as_object()
        .ok_or_else(|| "company_analytics_compile: parameters must be an object".to_string())?;
    // task_id can be injected by the shared worker-scope helper. It is not exposed in the
    // model schema or forwarded to the compiler HTTP body as an authority assertion.
    if let Some(name) = object.keys().find(|name| {
        !matches!(
            name.as_str(),
            "company_id" | "source_id" | "query" | "task_id"
        )
    }) {
        return Err(format!(
            "company_analytics_compile: unsupported parameter {name:?}"
        ));
    }
    let source = params
        .get("source_id")
        .and_then(Value::as_str)
        .and_then(|source| uuid::Uuid::parse_str(source).ok())
        .filter(|source| !source.is_nil())
        .ok_or_else(|| "company_analytics_compile: non-nil source_id UUID required".to_string())?;
    let query = params
        .get("query")
        .ok_or_else(|| "company_analytics_compile: query is required".to_string())?;
    let query = if query.get("language").is_some() {
        let query: company_os_governed_compiler::graphql::GraphqlQuery =
            serde_json::from_value(query.clone())
                .map_err(|error| format!("company_analytics_compile: invalid query: {error}"))?;
        json!(query)
    } else if query.get("model").and_then(Value::as_str)
        == Some(company_os_governed_compiler::property::bound::MODEL_VERSION)
    {
        let query: company_os_governed_compiler::property::bound::BoundQuery =
            serde_json::from_value(query.clone())
                .map_err(|error| format!("company_analytics_compile: invalid query: {error}"))?;
        json!(query)
    } else if query.get("model").is_some() {
        let query: company_os_governed_compiler::property::PropertyQuery =
            serde_json::from_value(query.clone())
                .map_err(|error| format!("company_analytics_compile: invalid query: {error}"))?;
        json!(query)
    } else {
        let query: company_os_governed_compiler::Query = serde_json::from_value(query.clone())
            .map_err(|error| format!("company_analytics_compile: invalid query: {error}"))?;
        json!(query)
    };
    Ok(json!({"source_id": source, "query": query}))
}

#[async_trait::async_trait]
impl Tool for CompanyAnalyticsCompileTool {
    fn name(&self) -> &str {
        "company_analytics_compile"
    }

    fn description(&self) -> &str {
        "Compile a recorded-order metric or a documentary property question into a governed draft. \
         Accepts typed JSON or a GraphQL query envelope with language graphql, document, variables \
         and optional operation_name. GraphQL roots are propertyEvidence(input: $input) { answer } \
         and recordedOrders(input: $input) { measurements }; input fields use snake_case. \
         Bound property questions use boundPropertyEvidence(input: $input) { answer } with \
         BoundPropertyEvidenceInput, mandatory retained source bytes and an explicit snapshot freshness policy. \
         Property questions name an exact evidence snapshot and building, and support invoice \
         reconciliation, paid-invoice review, annex coverage, dated intercom reports and incident associations. \
         Missing property evidence, current intercom/claim counts and payment actions refuse. \
         The server authenticates scope and checks reporting policies. New definitions remain drafts \
         until separate human review; compilation grants no approval and does not execute the query."
    }

    fn parameters_schema(&self) -> Value {
        let recorded_orders = json!({
            "type": "object",
            "properties": {
                "metric": {"type": "string", "enum": ["order_count", "recorded_amount_total", "recorded_amount_average"]},
                "currency": {"type": "string", "pattern": "^[A-Z]{3}$"},
                "recorded_from": {"type": "string", "format": "date-time", "maxLength": 64},
                "recorded_to": {"type": "string", "format": "date-time", "maxLength": 64},
                "dimensions": {"type": "array", "maxItems": 2, "uniqueItems": true, "items": {"type": "string", "enum": ["customer_segment", "order_status", "recorded_day"]}},
                "status": {"type": "string", "minLength": 1, "maxLength": 1024}
            },
            "required": ["metric", "currency", "recorded_from", "recorded_to"],
            "additionalProperties": false
        });
        json!({
            "type": "object",
            "properties": {
                "company_id": {"type": "string", "format": "uuid"},
                "source_id": {"type": "string", "format": "uuid"},
                "query": {"oneOf": [recorded_orders, company_os_governed_compiler::property::query_schema(), company_os_governed_compiler::graphql::query_schema(), company_os_governed_compiler::property::bound::query_schema()]}
            },
            "required": ["source_id", "query"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        if let Err(error) = governed_analytics_profile() {
            return ToolOutput::error(format!("company_analytics_compile: {error}"));
        }
        let mut params = params;
        let company_id = match company_id_from_params(&mut params).await {
            Ok(company_id) => company_id,
            Err(error) => return ToolOutput::error(error),
        };
        let body = match analytics_compile_body(&params) {
            Ok(body) => body,
            Err(error) => return ToolOutput::error(error),
        };
        let url = format!(
            "{}/api/company/companies/{}/governed-analytics/compile",
            company_api_base(),
            urlencoding::encode(&company_id)
        );
        match super::company_os_tools::apply_company_bearer(self.client.post(&url).json(&body))
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                match response.json::<Value>().await {
                    Ok(body) => {
                        // Models receive the registered reference and bindings. The full
                        // immutable meaning is read separately; SQL stays compiler-owned.
                        let candidate = &body["candidate"];
                        let definition = &candidate["query_definition"];
                        ToolOutput::success(json!({
                            "status": body["status"],
                            "definition_id": body["definition_id"],
                            "version_id": body["version_id"],
                            "receipt_id": body["receipt_id"],
                            "candidate": {
                                "compiler_version": candidate["compiler_version"],
                                "model_version": candidate["model_version"],
                                "model_digest": candidate["model_digest"],
                                "request_digest": candidate["request_digest"],
                                "required_execution_limit": candidate["required_execution_limit"],
                                "plan": candidate["plan"],
                                "parameters": candidate["parameters"],
                                "query_definition": {
                                    "query_key": definition["query_key"],
                                    "version": definition["version"],
                                    "units": definition["units"]
                                }
                            },
                            "next": "Read company_analytics_contract_get for this query version; human meaning review and exact-instance certification are required before execution."
                        }).to_string())
                    }
                    Err(error) => ToolOutput::error(format!(
                        "company_analytics_compile: invalid server response: {error}"
                    )),
                }
            }
            Ok(response) => {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                let detail = serde_json::from_str::<Value>(&body).ok();
                let output =
                    ToolOutput::error(format!("company_analytics_compile HTTP {status}: {body}"));
                match detail {
                    Some(detail) => output.with_data(detail),
                    None => output,
                }
            }
            Err(error) => ToolOutput::error(format!("company_analytics_compile: {error}")),
        }
    }
}

/// Read-only access to the immutable business meaning used by one compiled query.
#[derive(Debug)]
pub struct CompanyAnalyticsContractGetTool {
    client: Client,
}

impl CompanyAnalyticsContractGetTool {
    pub fn new() -> Self {
        Self {
            client: schema_http_client(),
        }
    }
}

impl Default for CompanyAnalyticsContractGetTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyAnalyticsContractGetTool {
    fn name(&self) -> &str {
        "company_analytics_contract_get"
    }

    fn description(&self) -> &str {
        "Read the pinned semantic contract for an exact compiled query version: definitions, grain, \
         permitted relationships, evidence requirements and human meaning-review status. \
         It contains no reconciliation answers and grants no approval or execution authority. \
         Use this contract for business meaning; current authority is rechecked at execution."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": {"type": "string", "format": "uuid"},
                "query_key": {"type": "string", "minLength": 1},
                "query_version": {"type": "integer", "minimum": 1}
            },
            "required": ["query_key", "query_version"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, mut params: Value) -> ToolOutput {
        if let Err(error) = governed_analytics_profile() {
            return ToolOutput::error(format!("company_analytics_contract_get: {error}"));
        }
        let company_id = match company_id_from_params(&mut params).await {
            Ok(company_id) => company_id,
            Err(error) => return ToolOutput::error(error),
        };
        let Some(object) = params.as_object() else {
            return ToolOutput::error(
                "company_analytics_contract_get: parameters must be an object",
            );
        };
        if object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "company_id" | "query_key" | "query_version" | "task_id"
            )
        }) {
            return ToolOutput::error("company_analytics_contract_get: unsupported parameter");
        }
        let Some(key) = params
            .get("query_key")
            .and_then(Value::as_str)
            .filter(|key| !key.trim().is_empty())
        else {
            return ToolOutput::error("company_analytics_contract_get: query_key required");
        };
        let Some(version) = params
            .get("query_version")
            .and_then(Value::as_i64)
            .filter(|version| *version > 0)
        else {
            return ToolOutput::error(
                "company_analytics_contract_get: positive query_version required",
            );
        };
        let url = format!(
            "{}/api/company/companies/{}/governed-analytics/queries/{}/versions/{version}/contract",
            company_api_base(),
            urlencoding::encode(&company_id),
            urlencoding::encode(key)
        );
        match super::company_os_tools::apply_company_bearer(self.client.get(&url))
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                ToolOutput::success(response.text().await.unwrap_or_default())
            }
            Ok(response) => {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                let detail = serde_json::from_str::<Value>(&body).ok();
                let output = ToolOutput::error(format!(
                    "company_analytics_contract_get HTTP {status}: {body}"
                ));
                match detail {
                    Some(detail) => output.with_data(detail),
                    None => output,
                }
            }
            Err(error) => ToolOutput::error(format!("company_analytics_contract_get: {error}")),
        }
    }
}

impl CompanySqlQueryTool {
    pub fn new() -> Self {
        Self {
            client: schema_http_client(),
        }
    }
}

impl Default for CompanySqlQueryTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanySqlQueryTool {
    fn name(&self) -> &str {
        "company_sql_query"
    }

    fn description(&self) -> &str {
        match governed_analytics_profile() {
            Ok(true) =>
                "Execute an exact approved analytical query/version with governed parameters. \
                 Compiled queries require an exact instance certificate, validate exact decimal amounts and documentary facts, and return a canonical receipt; raw SQL is forbidden.",
            Ok(false) => "Read-only SQL on Company OS Postgres (SELECT/WITH/EXPLAIN; row limit + timeout). \
                          This compatibility mode is disabled; use an approved query version.",
            Err(_) => "Unavailable: the Company OS deployment profile is invalid and must be corrected.",
        }
    }

    fn parameters_schema(&self) -> Value {
        match governed_analytics_profile() {
            Ok(true) => json!({
                "type": "object",
                "properties": {
                    "company_id": { "type": "string" },
                    "query_key": { "type": "string" },
                    "query_version": { "type": "integer", "minimum": 1 },
                    "parameters": { "type": "object" },
                    "certificate_id": { "type": "string", "format": "uuid" },
                    "limit": { "type": "integer" },
                    "request_id": { "type": "string", "format": "uuid" },
                    "trace_id": { "type": "string", "format": "uuid" }
                },
                "required": if matches!(
                    company_os_core::deployment_profile::CompanyOsDeploymentProfile::from_environment(),
                    Ok(company_os_core::deployment_profile::CompanyOsDeploymentProfile::GovernedAnalytics)
                ) {
                    json!(["query_key", "query_version", "parameters", "certificate_id"])
                } else {
                    json!(["query_key", "query_version", "parameters"])
                },
                "additionalProperties": false
            }),
            Ok(false) => json!({
                "type": "object",
                "properties": {
                    "company_id": { "type": "string" },
                    "sql": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["sql"]
            }),
            Err(_) => json!({ "not": {} }),
        }
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        let company_id = match company_id_from_params(&mut p).await {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(e),
        };
        let governed = match governed_analytics_profile() {
            Ok(governed) => governed,
            Err(error) => return ToolOutput::error(format!("company_sql_query: {error}")),
        };
        let (body, route) = if governed {
            let Some(query_key) = p
                .get("query_key")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
            else {
                return ToolOutput::error("company_sql_query: approved query_key required");
            };
            let Some(query_version) = p
                .get("query_version")
                .and_then(Value::as_i64)
                .filter(|value| *value > 0)
            else {
                return ToolOutput::error(
                    "company_sql_query: positive approved query_version required",
                );
            };
            if p.get("sql").is_some() {
                return ToolOutput::error("company_sql_query: raw SQL is forbidden");
            }
            (
                json!({
                    "query_key": query_key,
                    "query_version": query_version,
                    "parameters": p.get("parameters").cloned().unwrap_or_else(|| json!({})),
                    "certificate_id": p.get("certificate_id"),
                    "limit": p.get("limit"),
                    "request_id": p.get("request_id"),
                    "trace_id": p.get("trace_id"),
                }),
                "governed-analytics/query",
            )
        } else {
            let sql = match p.get("sql").and_then(|v| v.as_str()) {
                Some(s) if !s.trim().is_empty() => s.to_string(),
                _ => return ToolOutput::error("company_sql_query: sql required"),
            };
            (
                json!({ "sql": sql, "limit": p.get("limit") }),
                "schema-catalog/query",
            )
        };
        let url = format!(
            "{}/api/company/companies/{}/{route}",
            company_api_base(),
            urlencoding::encode(&company_id)
        );
        match super::company_os_tools::apply_company_bearer(self.client.post(&url).json(&body))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                ToolOutput::success(r.text().await.unwrap_or_default())
            }
            Ok(r) => ToolOutput::error(format!(
                "company_sql_query HTTP {}: {}",
                r.status(),
                r.text().await.unwrap_or_default()
            )),
            Err(e) => ToolOutput::error(format!("company_sql_query: {e}")),
        }
    }
}

pub struct CompanySchemaEvolutionTool {
    client: Client,
}

impl CompanySchemaEvolutionTool {
    pub fn new() -> Self {
        Self {
            client: schema_http_client(),
        }
    }
}

impl Default for CompanySchemaEvolutionTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanySchemaEvolutionTool {
    fn name(&self) -> &str {
        "company_schema_evolution"
    }

    fn description(&self) -> &str {
        "Migration changelog + catalog snapshots for schema evolution over time. \
         GET …/schema-catalog/evolution."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "source_id": { "type": "string" },
                "limit": { "type": "integer" }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        let company_id = match company_id_from_params(&mut p).await {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(e),
        };
        let mut url = format!(
            "{}/api/company/companies/{}/schema-catalog/evolution",
            company_api_base(),
            urlencoding::encode(&company_id)
        );
        let mut qs = Vec::new();
        if let Some(sid) = p.get("source_id").and_then(|v| v.as_str()) {
            qs.push(format!("source_id={}", urlencoding::encode(sid)));
        }
        if let Some(lim) = p.get("limit").and_then(|v| v.as_i64()) {
            qs.push(format!("limit={lim}"));
        }
        if !qs.is_empty() {
            url.push('?');
            url.push_str(&qs.join("&"));
        }
        match super::company_os_tools::apply_company_bearer(self.client.get(&url))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                ToolOutput::success(r.text().await.unwrap_or_default())
            }
            Ok(r) => ToolOutput::error(format!("company_schema_evolution HTTP {}", r.status())),
            Err(e) => ToolOutput::error(format!("company_schema_evolution: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CompanyAnalyticsCompileTool;
    use crate::tools::Tool;
    use serde_json::{json, Value};

    fn compile_params() -> Value {
        json!({
            "company_id": "10000000-0000-0000-0000-000000000001",
            "source_id": "20000000-0000-0000-0000-000000000001",
            "query": {
                "metric": "order_count", "currency": "USD",
                "recorded_from": "2026-11-01T00:00:00Z",
                "recorded_to": "2026-12-01T00:00:00Z"
            }
        })
    }

    #[test]
    fn compile_tool_schema_matches_the_closed_business_vocabulary() {
        let tool = CompanyAnalyticsCompileTool::new();
        let schema = tool.parameters_schema();
        let model = company_os_governed_compiler::describe_model();
        assert_eq!(tool.name(), "company_analytics_compile");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"], json!(["source_id", "query"]));
        assert_eq!(schema["properties"]["source_id"]["format"], "uuid");
        let query = &schema["properties"]["query"]["oneOf"][0];
        assert_eq!(query["additionalProperties"], false);
        assert_eq!(
            query["properties"]["metric"]["enum"],
            json!(model["metrics"]
                .as_array()
                .expect("model metrics")
                .iter()
                .map(|metric| metric["key"].clone())
                .collect::<Vec<_>>())
        );
        assert_eq!(
            query["properties"]["dimensions"]["items"]["enum"],
            model["dimensions"]
        );
        assert!(schema["properties"].get("context").is_none());
        assert!(schema["properties"].get("purpose").is_none());
        assert!(query["properties"].get("sql").is_none());
    }

    #[test]
    fn compile_tool_keeps_mutation_policy_and_pinned_evidence() {
        let annotations = CompanyAnalyticsCompileTool::new().annotations();
        assert_eq!(annotations.effect.as_deref(), Some("database_mutation"));
        assert_eq!(annotations.permissions, ["database:write"]);
        assert_eq!(annotations.approval.as_deref(), Some("runtime_policy"));
        assert_eq!(annotations.compaction.as_deref(), Some("pinned"));
    }

    #[tokio::test]
    async fn compile_tool_refuses_raw_query_and_authority_overrides_before_http() {
        let tool = CompanyAnalyticsCompileTool::new();
        for (field, value) in [
            ("context", json!({"company_id": "another company"})),
            ("purpose", json!("operations")),
            ("sql", json!("SELECT 1")),
            ("source_id", json!("invalid source")),
        ] {
            let mut params = compile_params();
            params[field] = value;
            let output = tool.execute(params).await;
            assert!(!output.success, "{field} must be refused");
            let error = output.error.expect("local validation has a reason");
            assert!(
                error.contains("unsupported parameter") || error.contains("source_id UUID"),
                "{field} must be refused before a network request: {error}"
            );
        }
        let mut params = compile_params();
        params["query"]["sql"] = json!("SELECT 1");
        let output = tool.execute(params).await;
        assert!(!output.success);
        assert!(output
            .error
            .expect("query refusal reason")
            .contains("invalid query"));
    }
}
