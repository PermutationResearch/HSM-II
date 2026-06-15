//! Personal-agent tools: `read_operations`, `list_tickets` (see `personal::ops_config`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::personal::ops_config::{load_ops_config, resolve_ops_config_path, OperationsConfig};

use super::{object_schema, Tool, ToolOutput, ToolRegistry};

const READ_NAME: &str = "read_operations";
const LIST_NAME: &str = "list_tickets";

/// Register ops tools bound to a specific agent home (`HSMII_HOME`).
pub fn register_personal_ops_tools(registry: &mut ToolRegistry, home: &std::path::Path) {
    let home = home.to_path_buf();
    registry.register(Arc::new(ReadOperationsTool { home: home.clone() }));
    registry.register(Arc::new(ListTicketsTool { home }));
}

struct ReadOperationsTool {
    home: PathBuf,
}

struct ListTicketsTool {
    home: PathBuf,
}

#[async_trait]
impl Tool for ReadOperationsTool {
    fn name(&self) -> &str {
        READ_NAME
    }

    fn description(&self) -> &str {
        "Load and validate enterprise operations YAML (goals, org, budgets, governance, heartbeats, optional tickets). Uses HSM_OPERATIONS_YAML or <HSMII_HOME>/config/operations.yaml. Returns JSON."
    }

    fn parameters_schema(&self) -> Value {
        let mut s = object_schema(vec![
            (
                "include_tickets",
                "If true (default), include the tickets array in the response.",
                false,
            ),
            (
                "path",
                "Optional absolute path to operations.yaml (overrides env and default for this call only).",
                false,
            ),
        ]);
        if let Value::Object(ref mut m) = s {
            if let Some(v) = m
                .get_mut("properties")
                .and_then(|p| p.as_object_mut())
                .and_then(|p| p.get_mut("include_tickets"))
            {
                *v = json!({
                    "type": "boolean",
                    "description": "If true (default), include tickets in output."
                });
            }
        }
        s
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let path = match param_path(&self.home, &params) {
            Ok(Some(path)) => path,
            Ok(None) => resolve_ops_config_path(&self.home),
            Err(e) => return ToolOutput::error(e),
        };
        let include_tickets = params
            .get("include_tickets")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
            return ToolOutput::error(format!(
                "operations config not found: {} (set HSM_OPERATIONS_YAML or create {})",
                path.display(),
                path.display()
            ));
        }

        let p = path.clone();
        let loaded = tokio::task::spawn_blocking(move || -> anyhow::Result<OperationsConfig> {
            let cfg = load_ops_config(&p)?;
            cfg.validate()?;
            Ok(cfg)
        })
        .await;

        let Ok(Ok(cfg)) = loaded else {
            let msg = match loaded {
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
                _ => "unknown error".into(),
            };
            return ToolOutput::error(msg);
        };

        let body = if include_tickets {
            match serde_json::to_value(&cfg) {
                Ok(v) => v,
                Err(e) => return ToolOutput::error(e.to_string()),
            }
        } else {
            cfg.summary_without_tickets()
        };

        ToolOutput::success(
            serde_json::to_string_pretty(&json!({
                "path": path.to_string_lossy(),
                "config": body,
            }))
            .unwrap_or_else(|_| "{}".into()),
        )
    }
}

#[async_trait]
impl Tool for ListTicketsTool {
    fn name(&self) -> &str {
        LIST_NAME
    }

    fn description(&self) -> &str {
        "List tickets from operations YAML. Optional filter by state (substring match, case-insensitive)."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "state",
                "Optional: only tickets whose state contains this string (case-insensitive).",
                false,
            ),
            ("path", "Optional absolute path to operations.yaml.", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let path = match param_path(&self.home, &params) {
            Ok(Some(path)) => path,
            Ok(None) => resolve_ops_config_path(&self.home),
            Err(e) => return ToolOutput::error(e),
        };
        let state_filter = params
            .get("state")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());

        if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
            return ToolOutput::error(format!("operations config not found: {}", path.display()));
        }

        let p = path.clone();
        let loaded = tokio::task::spawn_blocking(move || -> anyhow::Result<OperationsConfig> {
            let cfg = load_ops_config(&p)?;
            cfg.validate()?;
            Ok(cfg)
        })
        .await;

        let Ok(Ok(cfg)) = loaded else {
            let msg = match loaded {
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
                _ => "unknown error".into(),
            };
            return ToolOutput::error(msg);
        };

        let tickets: Vec<_> = cfg
            .tickets
            .iter()
            .filter(|t| {
                state_filter
                    .as_ref()
                    .is_none_or(|f| t.state.to_lowercase().contains(f.as_str()))
            })
            .cloned()
            .collect();

        let out = json!({
            "path": path.to_string_lossy(),
            "count": tickets.len(),
            "tickets": tickets,
        });

        ToolOutput::success(serde_json::to_string_pretty(&out).unwrap_or_else(|_| "[]".into()))
    }
}

fn param_path(home: &Path, params: &Value) -> Result<Option<PathBuf>, String> {
    let Some(raw) = params
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };

    let requested = PathBuf::from(raw);
    let candidate = if requested.is_absolute() {
        requested
    } else {
        home.join(requested)
    };
    let home = home
        .canonicalize()
        .map_err(|e| format!("agent home not accessible: {e}"))?;
    let candidate = candidate
        .canonicalize()
        .map_err(|e| format!("operations config path not accessible: {e}"))?;
    if !candidate.starts_with(&home) {
        return Err(format!(
            "operations config path must stay under agent home {}",
            home.display()
        ));
    }
    Ok(Some(candidate))
}

#[cfg(test)]
mod tests {
    use super::param_path;
    use serde_json::json;

    #[test]
    fn param_path_allows_files_under_home() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        let config = config_dir.join("operations.yaml");
        std::fs::write(&config, "schema_version: 1\ncompany_id: x\n").unwrap();

        let resolved = param_path(tmp.path(), &json!({"path": "config/operations.yaml"}))
            .unwrap()
            .unwrap();
        assert_eq!(resolved, config.canonicalize().unwrap());
    }

    #[test]
    fn param_path_rejects_files_outside_home() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();

        let err = param_path(
            tmp.path(),
            &json!({
                "path": outside.path().to_string_lossy()
            }),
        )
        .unwrap_err();
        assert!(err.contains("must stay under agent home"));
    }
}
