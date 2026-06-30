//! Easy Connectors — one-config-file onboarding for any company's data.
//!
//! A company creates a single `company-connect.json` file and Company OS
//! auto-discovers all their data sources, introspects schemas, and starts
//! answering questions immediately.
//!
//! # Quick Start
//!
//! ```json
//! // company-connect.json (drop in project root)
//! {
//!   "sources": [
//!     { "name": "warehouse", "type": "postgres", "url": "postgres://user:pass@db:5432/analytics" },
//!     { "name": "events",    "type": "duckdb",   "path": "/data/events.duckdb" },
//!     { "name": "crm",       "type": "csv",      "path": "/data/crm_export.csv" },
//!     { "name": "api",       "type": "rest_api",  "url": "https://api.company.com/v1/data", "token_env": "CRM_API_TOKEN" }
//!   ]
//! }
//! ```

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// ── Config Types ──────────────────────────────────────────────────────

/// Top-level configuration file.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectConfig {
    /// Company name (optional, inferred from data if absent).
    #[serde(default)]
    pub company_name: Option<String>,
    /// List of data sources to connect.
    pub sources: Vec<SourceConfig>,
    /// Global settings.
    #[serde(default)]
    pub settings: ConnectSettings,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ConnectSettings {
    /// Maximum rows to pull per scan (default: 10000).
    #[serde(default = "default_max_rows")]
    pub max_rows: usize,
    /// Query timeout in seconds (default: 30).
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Enable schema auto-sync (default: true).
    #[serde(default = "default_true")]
    pub auto_sync: bool,
    /// Enable semantic search over table metadata (default: true).
    #[serde(default = "default_true")]
    pub semantic_search: bool,
}

fn default_max_rows() -> usize {
    10000
}
fn default_timeout_secs() -> u64 {
    30
}
fn default_true() -> bool {
    true
}

/// A single data source configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceConfig {
    /// Human-readable name for this source.
    pub name: String,
    /// Type of data source.
    #[serde(rename = "type")]
    pub source_type: SourceType,
    /// Connection URL or path.
    #[serde(default)]
    pub url: Option<String>,
    /// Local file path (for CSV, JSON, DuckDB).
    #[serde(default)]
    pub path: Option<String>,
    /// Environment variable name containing the auth token/key.
    #[serde(default)]
    pub token_env: Option<String>,
    /// Inline token (not recommended for production).
    #[serde(default)]
    pub token: Option<String>,
    /// SQL query to run (for database sources).
    #[serde(default)]
    pub query: Option<String>,
    /// Schema filter (for PostgreSQL).
    #[serde(default)]
    pub schemas: Option<Vec<String>>,
    /// Table filter (regex patterns to include).
    #[serde(default)]
    pub include_tables: Option<Vec<String>>,
    /// Tables to exclude.
    #[serde(default)]
    pub exclude_tables: Option<Vec<String>>,
    /// Additional key-value options.
    #[serde(default)]
    pub options: HashMap<String, String>,
}

/// Supported data source types.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceType {
    /// PostgreSQL / compatible (CockroachDB, AlloyDB, Supabase).
    Postgres,
    /// MySQL / MariaDB.
    Mysql,
    /// DuckDB analytics database.
    Duckdb,
    /// CSV file.
    Csv,
    /// JSON array file.
    Json,
    /// Parquet file.
    Parquet,
    /// REST API returning JSON.
    RestApi,
    /// Google BigQuery.
    Bigquery,
    /// Snowflake.
    Snowflake,
    /// ClickHouse.
    Clickhouse,
    /// SQLite database.
    Sqlite,
    /// Microsoft SQL Server.
    Mssql,
    /// Oracle Database.
    Oracle,
    /// S3 / GCS / Azure Blob (Parquet, CSV, JSON).
    ObjectStorage,
}

// ── Connector Discovery ──────────────────────────────────────────────

/// Resolved connection info ready to use.
#[derive(Clone, Debug)]
pub struct ResolvedSource {
    pub name: String,
    pub source_type: SourceType,
    pub connection: ConnectionInfo,
    pub filters: TableFilters,
}

#[derive(Clone, Debug)]
pub enum ConnectionInfo {
    Postgres {
        url: String,
        schemas: Vec<String>,
    },
    Mysql {
        url: String,
    },
    Duckdb {
        path: String,
        query: String,
    },
    Csv {
        path: String,
    },
    Json {
        path: String,
    },
    Parquet {
        path: String,
    },
    RestApi {
        url: String,
        token: Option<String>,
        headers: HashMap<String, String>,
    },
    Bigquery {
        project_id: String,
        dataset: String,
        token: Option<String>,
    },
    Snowflake {
        account: String,
        database: String,
        schema: String,
        token: Option<String>,
    },
    Clickhouse {
        url: String,
    },
    Sqlite {
        path: String,
    },
    Mssql {
        connection_string: String,
    },
    Oracle {
        connection_string: String,
    },
    ObjectStorage {
        bucket: String,
        prefix: String,
        format: String,
    },
}

#[derive(Clone, Debug, Default)]
pub struct TableFilters {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub max_rows: usize,
}

/// Error during config loading.
#[derive(Clone, Debug)]
pub struct ConnectError {
    pub message: String,
    pub source_name: Option<String>,
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.source_name {
            Some(name) => write!(f, "[{}] {}", name, self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for ConnectError {}

// ── Config Loading ───────────────────────────────────────────────────

impl ConnectConfig {
    /// Load config from a JSON file.
    pub fn load(path: &Path) -> Result<Self, ConnectError> {
        let content = std::fs::read_to_string(path).map_err(|e| ConnectError {
            message: format!("Failed to read {}: {}", path.display(), e),
            source_name: None,
        })?;
        Self::parse(&content)
    }

    /// Parse config from a JSON string.
    pub fn parse(json: &str) -> Result<Self, ConnectError> {
        serde_json::from_str(json).map_err(|e| ConnectError {
            message: format!("Invalid JSON: {}", e),
            source_name: None,
        })
    }

    /// Load from standard locations: `./company-connect.json`, `~/.companyos/connect.json`.
    pub fn load_default() -> Result<Self, ConnectError> {
        let local = PathBuf::from("company-connect.json");
        if local.exists() {
            return Self::load(&local);
        }
        if let Some(home) = dirs::home_dir() {
            let global = home.join(".companyos").join("connect.json");
            if global.exists() {
                return Self::load(&global);
            }
        }
        Err(ConnectError {
            message: "No company-connect.json found. Create one in project root or ~/.companyos/"
                .into(),
            source_name: None,
        })
    }

    /// Validate config and resolve all sources.
    pub fn resolve(&self) -> Result<Vec<ResolvedSource>, Vec<ConnectError>> {
        let max_rows = self.settings.max_rows;
        let mut errors = Vec::new();
        let mut resolved = Vec::new();

        for source in &self.sources {
            match resolve_source(source, max_rows) {
                Ok(r) => resolved.push(r),
                Err(e) => errors.push(e),
            }
        }

        if errors.is_empty() {
            Ok(resolved)
        } else {
            Err(errors)
        }
    }
}

fn resolve_source(
    source: &SourceConfig,
    global_max_rows: usize,
) -> Result<ResolvedSource, ConnectError> {
    let token = resolve_token(source)?;
    let max_rows = source
        .options
        .get("max_rows")
        .and_then(|v| v.parse().ok())
        .unwrap_or(global_max_rows);

    let include = source.include_tables.clone().unwrap_or_default();
    let exclude = source.exclude_tables.clone().unwrap_or_default();

    let connection = match source.source_type {
        SourceType::Postgres => {
            let url = source.url.clone().ok_or_else(|| ConnectError {
                message: "PostgreSQL requires 'url' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            let schemas = source
                .schemas
                .clone()
                .unwrap_or_else(|| vec!["public".into()]);
            ConnectionInfo::Postgres { url, schemas }
        }
        SourceType::Mysql => {
            let url = source.url.clone().ok_or_else(|| ConnectError {
                message: "MySQL requires 'url' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            ConnectionInfo::Mysql { url }
        }
        SourceType::Duckdb => {
            let path = source.path.clone().ok_or_else(|| ConnectError {
                message: "DuckDB requires 'path' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            let query = source.query.clone().unwrap_or_else(|| "SHOW TABLES".into());
            ConnectionInfo::Duckdb { path, query }
        }
        SourceType::Csv => {
            let path = source.path.clone().ok_or_else(|| ConnectError {
                message: "CSV requires 'path' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            ConnectionInfo::Csv { path }
        }
        SourceType::Json => {
            let path = source.path.clone().ok_or_else(|| ConnectError {
                message: "JSON requires 'path' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            ConnectionInfo::Json { path }
        }
        SourceType::Parquet => {
            let path = source.path.clone().ok_or_else(|| ConnectError {
                message: "Parquet requires 'path' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            ConnectionInfo::Parquet { path }
        }
        SourceType::RestApi => {
            let url = source.url.clone().ok_or_else(|| ConnectError {
                message: "REST API requires 'url' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            let headers: HashMap<String, String> = source
                .options
                .iter()
                .filter(|(k, _)| k.starts_with("header_"))
                .map(|(k, v)| {
                    (
                        k.strip_prefix("header_").unwrap_or(k).to_string(),
                        v.clone(),
                    )
                })
                .collect();
            ConnectionInfo::RestApi {
                url,
                token,
                headers,
            }
        }
        SourceType::Bigquery => {
            let project_id = source
                .options
                .get("project_id")
                .cloned()
                .or_else(|| source.url.clone())
                .unwrap_or_default();
            let dataset = source
                .options
                .get("dataset")
                .cloned()
                .unwrap_or_else(|| "default".into());
            ConnectionInfo::Bigquery {
                project_id,
                dataset,
                token,
            }
        }
        SourceType::Snowflake => {
            let account = source.options.get("account").cloned().unwrap_or_default();
            let database = source.options.get("database").cloned().unwrap_or_default();
            let schema = source
                .options
                .get("schema")
                .cloned()
                .unwrap_or_else(|| "PUBLIC".into());
            ConnectionInfo::Snowflake {
                account,
                database,
                schema,
                token,
            }
        }
        SourceType::Clickhouse => {
            let url = source.url.clone().ok_or_else(|| ConnectError {
                message: "ClickHouse requires 'url' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            ConnectionInfo::Clickhouse { url }
        }
        SourceType::Sqlite => {
            let path = source.path.clone().ok_or_else(|| ConnectError {
                message: "SQLite requires 'path' field".into(),
                source_name: Some(source.name.clone()),
            })?;
            ConnectionInfo::Sqlite { path }
        }
        SourceType::Mssql => {
            let connection_string = source.url.clone().ok_or_else(|| ConnectError {
                message: "MSSQL requires 'url' field (connection string)".into(),
                source_name: Some(source.name.clone()),
            })?;
            ConnectionInfo::Mssql { connection_string }
        }
        SourceType::Oracle => {
            let connection_string = source.url.clone().ok_or_else(|| ConnectError {
                message: "Oracle requires 'url' field (connection string)".into(),
                source_name: Some(source.name.clone()),
            })?;
            ConnectionInfo::Oracle { connection_string }
        }
        SourceType::ObjectStorage => {
            let url = source.url.clone().unwrap_or_default();
            let bucket = source
                .options
                .get("bucket")
                .cloned()
                .unwrap_or_else(|| url.clone());
            let prefix = source.options.get("prefix").cloned().unwrap_or_default();
            let format = source
                .options
                .get("format")
                .cloned()
                .unwrap_or_else(|| "parquet".into());
            ConnectionInfo::ObjectStorage {
                bucket,
                prefix,
                format,
            }
        }
    };

    Ok(ResolvedSource {
        name: source.name.clone(),
        source_type: source.source_type.clone(),
        connection,
        filters: TableFilters {
            include,
            exclude,
            max_rows,
        },
    })
}

fn resolve_token(source: &SourceConfig) -> Result<Option<String>, ConnectError> {
    if let Some(ref env_var) = source.token_env {
        let token = std::env::var(env_var).map_err(|_| ConnectError {
            message: format!("Environment variable '{}' not set", env_var),
            source_name: Some(source.name.clone()),
        })?;
        Ok(Some(token))
    } else if let Some(ref token) = source.token {
        Ok(Some(token.clone()))
    } else {
        Ok(None)
    }
}

// ── Quick-Start Presets ──────────────────────────────────────────────

impl ConnectConfig {
    /// PostgreSQL quick-start: one URL, auto-discover everything.
    pub fn from_postgres_url(url: &str) -> Self {
        Self {
            company_name: None,
            sources: vec![SourceConfig {
                name: "warehouse".into(),
                source_type: SourceType::Postgres,
                url: Some(url.into()),
                path: None,
                token_env: None,
                token: None,
                query: None,
                schemas: None,
                include_tables: None,
                exclude_tables: None,
                options: HashMap::new(),
            }],
            settings: ConnectSettings::default(),
        }
    }

    /// MySQL quick-start.
    pub fn from_mysql_url(url: &str) -> Self {
        Self {
            company_name: None,
            sources: vec![SourceConfig {
                name: "warehouse".into(),
                source_type: SourceType::Mysql,
                url: Some(url.into()),
                path: None,
                token_env: None,
                token: None,
                query: None,
                schemas: None,
                include_tables: None,
                exclude_tables: None,
                options: HashMap::new(),
            }],
            settings: ConnectSettings::default(),
        }
    }

    /// DuckDB quick-start.
    pub fn from_duckdb_path(path: &str) -> Self {
        Self {
            company_name: None,
            sources: vec![SourceConfig {
                name: "analytics".into(),
                source_type: SourceType::Duckdb,
                url: None,
                path: Some(path.into()),
                token_env: None,
                token: None,
                query: None,
                schemas: None,
                include_tables: None,
                exclude_tables: None,
                options: HashMap::new(),
            }],
            settings: ConnectSettings::default(),
        }
    }

    /// CSV quick-start.
    pub fn from_csv_path(path: &str) -> Self {
        Self {
            company_name: None,
            sources: vec![SourceConfig {
                name: "data".into(),
                source_type: SourceType::Csv,
                url: None,
                path: Some(path.into()),
                token_env: None,
                token: None,
                query: None,
                schemas: None,
                include_tables: None,
                exclude_tables: None,
                options: HashMap::new(),
            }],
            settings: ConnectSettings::default(),
        }
    }

    /// Generate an example config file.
    pub fn example() -> String {
        serde_json::to_string_pretty(&Self {
            company_name: Some("My Company".into()),
            sources: vec![
                SourceConfig {
                    name: "warehouse".into(),
                    source_type: SourceType::Postgres,
                    url: Some("postgres://user:pass@localhost:5432/analytics".into()),
                    path: None,
                    token_env: None,
                    token: None,
                    query: None,
                    schemas: Some(vec!["public".into(), "analytics".into()]),
                    include_tables: None,
                    exclude_tables: Some(vec!["temp_*".into(), "_test_*".into()]),
                    options: HashMap::new(),
                },
                SourceConfig {
                    name: "events".into(),
                    source_type: SourceType::Duckdb,
                    url: None,
                    path: Some("/data/events.duckdb".into()),
                    token_env: None,
                    token: None,
                    query: None,
                    schemas: None,
                    include_tables: None,
                    exclude_tables: None,
                    options: HashMap::new(),
                },
                SourceConfig {
                    name: "crm_export".into(),
                    source_type: SourceType::Csv,
                    url: None,
                    path: Some("/data/crm_contacts.csv".into()),
                    token_env: None,
                    token: None,
                    query: None,
                    schemas: None,
                    include_tables: None,
                    exclude_tables: None,
                    options: HashMap::new(),
                },
                SourceConfig {
                    name: "crm_api".into(),
                    source_type: SourceType::RestApi,
                    url: Some("https://api.salesforce.com/v1/contacts".into()),
                    path: None,
                    token_env: Some("SALESFORCE_API_TOKEN".into()),
                    token: None,
                    query: None,
                    schemas: None,
                    include_tables: None,
                    exclude_tables: None,
                    options: HashMap::new(),
                },
            ],
            settings: ConnectSettings {
                max_rows: 10000,
                timeout_secs: 30,
                auto_sync: true,
                semantic_search: true,
            },
        })
        .unwrap()
    }
}

// ── Tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_minimal_config() {
        let json =
            r#"{"sources":[{"name":"db","type":"postgres","url":"postgres://localhost/test"}]}"#;
        let config = ConnectConfig::parse(json).unwrap();
        assert_eq!(config.sources.len(), 1);
        assert_eq!(config.sources[0].source_type, SourceType::Postgres);
    }

    #[test]
    fn parse_full_config() {
        let json = r#"{
            "company_name": "Acme",
            "sources": [
                {"name": "pg", "type": "postgres", "url": "postgres://localhost/db", "schemas": ["public"], "exclude_tables": ["temp_*"]},
                {"name": "csv", "type": "csv", "path": "/data/file.csv"},
                {"name": "api", "type": "rest_api", "url": "https://api.example.com", "token_env": "API_KEY", "options": {"header_accept": "application/json"}}
            ],
            "settings": {"max_rows": 5000, "timeout_secs": 60}
        }"#;
        let config = ConnectConfig::parse(json).unwrap();
        assert_eq!(config.company_name.as_deref(), Some("Acme"));
        assert_eq!(config.sources.len(), 3);
        assert_eq!(config.settings.max_rows, 5000);
    }

    #[test]
    fn resolve_postgres_source() {
        let config = ConnectConfig::from_postgres_url("postgres://user:pass@localhost:5432/db");
        let resolved = config.resolve().unwrap();
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].name, "warehouse");
        match &resolved[0].connection {
            ConnectionInfo::Postgres { url, schemas } => {
                assert!(url.contains("localhost"));
                assert_eq!(schemas, &vec!["public".to_string()]);
            }
            _ => panic!("expected Postgres connection"),
        }
    }

    #[test]
    fn resolve_csv_source() {
        let config = ConnectConfig::from_csv_path("/data/sales.csv");
        let resolved = config.resolve().unwrap();
        assert_eq!(resolved.len(), 1);
        match &resolved[0].connection {
            ConnectionInfo::Csv { path } => assert_eq!(path, "/data/sales.csv"),
            _ => panic!("expected Csv connection"),
        }
    }

    #[test]
    fn resolve_missing_url_fails() {
        let config = ConnectConfig {
            company_name: None,
            sources: vec![SourceConfig {
                name: "db".into(),
                source_type: SourceType::Postgres,
                url: None,
                path: None,
                token_env: None,
                token: None,
                query: None,
                schemas: None,
                include_tables: None,
                exclude_tables: None,
                options: HashMap::new(),
            }],
            settings: ConnectSettings::default(),
        };
        let errors = config.resolve().unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("requires 'url'"));
    }

    #[test]
    fn resolve_missing_env_var_fails() {
        let config = ConnectConfig {
            company_name: None,
            sources: vec![SourceConfig {
                name: "api".into(),
                source_type: SourceType::RestApi,
                url: Some("https://api.example.com".into()),
                path: None,
                token_env: Some("NONEXISTENT_VAR_12345".into()),
                token: None,
                query: None,
                schemas: None,
                include_tables: None,
                exclude_tables: None,
                options: HashMap::new(),
            }],
            settings: ConnectSettings::default(),
        };
        let errors = config.resolve().unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("NONEXISTENT_VAR_12345"));
    }

    #[test]
    fn example_config_is_valid() {
        let example = ConnectConfig::example();
        let config = ConnectConfig::parse(&example).unwrap();
        assert_eq!(config.sources.len(), 4);
    }
}
