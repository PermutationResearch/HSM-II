//! Optional [ColGREP](https://github.com/lightonai/next-plaid/tree/main/colgrep) integration:
//! semantic + hybrid code search over a company's `hsmii_home` when the `colgrep` CLI is installed.
//!
//! Enable with `HSM_COLGREP_ENABLED=1`. Binary path: `HSM_COLGREP_BIN` (default `colgrep`).

use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;

use super::env_flags;

pub fn colgrep_enabled() -> bool {
    env_flags::env_truthy("HSM_COLGREP_ENABLED", false)
}

pub fn colgrep_bin() -> String {
    std::env::var("HSM_COLGREP_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "colgrep".to_string())
}

/// True when feature flag is on and `colgrep --version` succeeds.
pub fn colgrep_available() -> bool {
    colgrep_enabled() && colgrep_on_path()
}

pub fn colgrep_on_path() -> bool {
    let bin = colgrep_bin();
    std::process::Command::new(&bin)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ColgrepRequest {
    /// Natural-language query (required for `search`).
    pub query: Option<String>,
    /// Optional ERE regex pre-filter (`colgrep -e`).
    #[serde(default)]
    pub pattern: Option<String>,
    /// `search` (default) | `init` | `status`
    #[serde(default = "default_action")]
    pub action: String,
    #[serde(default = "default_k")]
    pub k: u32,
    #[serde(default)]
    pub include: Option<String>,
    #[serde(default)]
    pub semantic_only: bool,
    #[serde(default)]
    pub code_only: bool,
    /// Relative subdirectory under `hsmii_home` to scope search/init.
    #[serde(default)]
    pub path: String,
}

fn default_action() -> String {
    "search".to_string()
}

fn default_k() -> u32 {
    15
}

pub fn run_colgrep_for_home(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    if !colgrep_enabled() {
        return Err(
            "ColGREP is disabled. Set HSM_COLGREP_ENABLED=1 and install colgrep (see docs/company-os/colgrep-workspace-search.md)."
                .into(),
        );
    }
    if !home.is_dir() {
        return Err(format!("hsmii_home is not a directory: {}", home.display()));
    }
    if !colgrep_on_path() {
        return Err(format!(
            "colgrep binary not found (tried `{}`). Install: brew install lightonai/tap/colgrep",
            colgrep_bin()
        ));
    }

    let action = req.action.trim().to_ascii_lowercase();
    match action.as_str() {
        "init" => run_init(home, req),
        "status" => run_status(home),
        "search" | "" => run_search(home, req),
        other => Err(format!(
            "unknown colgrep action: {other} (use search|init|status)"
        )),
    }
}

fn run_init(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    let mut cmd = base_cmd(home);
    cmd.arg("init").arg("-y");
    if let Some(inc) = req.include.as_deref().filter(|s| !s.is_empty()) {
        cmd.arg("--include").arg(inc);
    }
    if let Some(sub) = scoped_path_arg(home, &req.path)? {
        cmd.arg(sub);
    }
    let (stdout, stderr, code) = run_sync(&mut cmd)?;
    Ok(json!({
        "ok": code == 0,
        "action": "init",
        "exit_code": code,
        "stdout": stdout,
        "stderr": stderr,
    }))
}

fn run_status(home: &Path) -> Result<Value, String> {
    let mut cmd = base_cmd(home);
    cmd.arg("status");
    let (stdout, stderr, code) = run_sync(&mut cmd)?;
    Ok(json!({
        "ok": code == 0,
        "action": "status",
        "exit_code": code,
        "stdout": stdout,
        "stderr": stderr,
    }))
}

fn run_search(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    let query = req
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "colgrep search requires non-empty query".to_string())?;

    let mut cmd = base_cmd(home);
    cmd.arg("--json");
    if req.k > 0 {
        cmd.arg("-k").arg(req.k.to_string());
    }
    if req.semantic_only {
        cmd.arg("--semantic-only");
    }
    if req.code_only {
        cmd.arg("--code-only");
    }
    if let Some(inc) = req.include.as_deref().filter(|s| !s.is_empty()) {
        cmd.arg("--include").arg(inc);
    }

    if let Some(pat) = req
        .pattern
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.arg("-e").arg(pat).arg(query);
    } else {
        cmd.arg(query);
    }

    if let Some(sub) = scoped_path_arg(home, &req.path)? {
        cmd.arg(sub);
    }

    let (stdout, stderr, code) = run_sync(&mut cmd)?;
    let results = parse_json_results(&stdout);
    Ok(json!({
        "ok": code == 0,
        "action": "search",
        "exit_code": code,
        "query": query,
        "pattern": req.pattern,
        "results": results,
        "stdout": if results.is_null() { Value::String(stdout) } else { Value::Null },
        "stderr": stderr,
    }))
}

fn base_cmd(home: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(colgrep_bin());
    cmd.current_dir(home);
    cmd
}

/// Optional relative scope passed as final path arg (`.` or `src/...`).
fn scoped_path_arg(home: &Path, rel: &str) -> Result<Option<String>, String> {
    let trimmed = rel.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed == "." {
        return Ok(None);
    }
    let sub = home.join(trimmed.trim_start_matches("./"));
    if !sub.starts_with(home) {
        return Err("path escapes workspace".into());
    }
    if !sub.exists() {
        return Err(format!("scoped path does not exist: {trimmed}"));
    }
    Ok(Some(trimmed))
}

fn run_sync(cmd: &mut std::process::Command) -> Result<(String, String, i32), String> {
    let output = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("failed to run colgrep: {e}"))?;
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    Ok((stdout, stderr, code))
}

fn parse_json_results(stdout: &str) -> Value {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return v;
    }
    // ColGREP may emit one JSON object per line.
    let mut rows: Vec<Value> = Vec::new();
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            rows.push(v);
        }
    }
    if rows.is_empty() {
        Value::Null
    } else {
        Value::Array(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_json_array_and_ndjson() {
        let arr = parse_json_results(r#"[{"score":1.0,"unit":{"file":"a.rs"}}]"#);
        assert!(arr.is_array());
        let nd = parse_json_results("{\"a\":1}\n{\"b\":2}\n");
        assert_eq!(nd.as_array().map(|a| a.len()), Some(2));
    }

    #[test]
    fn default_action_is_search() {
        let req: ColgrepRequest = serde_json::from_value(json!({ "query": "auth" })).unwrap();
        assert_eq!(req.action, "search");
        assert_eq!(req.k, 15);
    }
}
