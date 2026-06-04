//! Company OS schema catalog tools — search, describe, safe SQL, evolution.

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
            "{}/api/company/companies/{company_id}/schema-catalog/sources",
            company_api_base()
        );
        match self.client.get(&url).send().await {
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
            "{}/api/company/companies/{company_id}/schema-catalog/search?q={}",
            company_api_base(),
            urlencoding::encode(q)
        );
        if let Some(sid) = p.get("source_id").and_then(|v| v.as_str()) {
            url.push_str(&format!("&source_id={}", urlencoding::encode(sid)));
        }
        if let Some(lim) = p.get("limit").and_then(|v| v.as_i64()) {
            url.push_str(&format!("&limit={lim}"));
        }
        match self.client.get(&url).send().await {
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
            "{}/api/company/companies/{company_id}/schema-catalog/describe?table_schema={}&table_name={}",
            company_api_base(),
            urlencoding::encode(schema),
            urlencoding::encode(table)
        );
        if let Some(sid) = p.get("source_id").and_then(|v| v.as_str()) {
            url.push_str(&format!("&source_id={}", urlencoding::encode(sid)));
        }
        match self.client.get(&url).send().await {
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
        "Read-only SQL on Company OS Postgres (SELECT/WITH/EXPLAIN; row limit + timeout). \
         Use company_schema_search/describe first. POST …/schema-catalog/query."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "sql": { "type": "string" },
                "limit": { "type": "integer" }
            },
            "required": ["sql"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        let company_id = match company_id_from_params(&mut p).await {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(e),
        };
        let sql = match p.get("sql").and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() => s.to_string(),
            _ => return ToolOutput::error("company_sql_query: sql required"),
        };
        let body = json!({ "sql": sql, "limit": p.get("limit") });
        let url = format!(
            "{}/api/company/companies/{company_id}/schema-catalog/query",
            company_api_base()
        );
        match self.client.post(&url).json(&body).send().await {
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
            "{}/api/company/companies/{company_id}/schema-catalog/evolution",
            company_api_base()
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
        match self.client.get(&url).send().await {
            Ok(r) if r.status().is_success() => {
                ToolOutput::success(r.text().await.unwrap_or_default())
            }
            Ok(r) => ToolOutput::error(format!("company_schema_evolution HTTP {}", r.status())),
            Err(e) => ToolOutput::error(format!("company_schema_evolution: {e}")),
        }
    }
}
