use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const MAX_EXTERNAL_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_CONNECTOR_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const CONNECTOR_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExternalRow {
    pub values: HashMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExternalTable {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<ExternalRow>,
}

pub trait ExternalConnector {
    fn scan(&self) -> anyhow::Result<ExternalTable>;
}

pub struct JsonArrayConnector {
    pub path: String,
    pub table_name: String,
}

impl ExternalConnector for JsonArrayConnector {
    fn scan(&self) -> anyhow::Result<ExternalTable> {
        let path = crate::harness::resolve_tool_fs_path(&self.path).map_err(anyhow::Error::msg)?;
        let metadata = fs::metadata(&path)?;
        if metadata.len() > MAX_EXTERNAL_JSON_BYTES as u64 {
            anyhow::bail!("external JSON file exceeds {MAX_EXTERNAL_JSON_BYTES} bytes");
        }
        let text = fs::read_to_string(&path)?;
        table_from_json_array(&text, &self.table_name)
    }
}

pub struct DuckDbCliConnector {
    pub database_path: String,
    pub query: String,
    pub table_name: String,
}

impl ExternalConnector for DuckDbCliConnector {
    fn scan(&self) -> anyhow::Result<ExternalTable> {
        let database_path = crate::harness::resolve_tool_fs_path(&self.database_path)
            .map_err(anyhow::Error::msg)?;
        let output = run_connector_command(
            "duckdb",
            &[
                database_path.to_string_lossy().to_string(),
                "-json".to_string(),
                self.query.clone(),
            ],
        )?;
        if !output.success {
            anyhow::bail!("duckdb scan failed: {}", output.stderr);
        }
        table_from_json_array(&output.stdout, &self.table_name)
    }
}

pub struct PostgresCliConnector {
    pub connection_string: String,
    pub query: String,
    pub table_name: String,
}

impl ExternalConnector for PostgresCliConnector {
    fn scan(&self) -> anyhow::Result<ExternalTable> {
        let output = run_connector_command(
            "psql",
            &[
                self.connection_string.clone(),
                "-c".to_string(),
                format!("COPY ({}) TO STDOUT WITH CSV HEADER", self.query),
            ],
        )?;
        if !output.success {
            anyhow::bail!("psql scan failed: {}", output.stderr);
        }
        table_from_csv(&output.stdout, &self.table_name)
    }
}

struct ConnectorOutput {
    stdout: String,
    stderr: String,
    success: bool,
}

fn run_connector_command(program: &str, args: &[String]) -> anyhow::Result<ConnectorOutput> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    crate::tools::subprocess_env::apply_minimal_env_std(&mut cmd);

    let mut child = cmd.spawn()?;
    let mut stdout_pipe = child.stdout.take().expect("stdout piped");
    let mut stderr_pipe = child.stderr.take().expect("stderr piped");

    let th_out = thread::spawn(move || read_limited(&mut stdout_pipe, MAX_CONNECTOR_OUTPUT_BYTES));
    let th_err = thread::spawn(move || read_limited(&mut stderr_pipe, MAX_CONNECTOR_OUTPUT_BYTES));

    let deadline = Instant::now() + CONNECTOR_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("connector command timed out after {:?}", CONNECTOR_TIMEOUT);
        }
        thread::sleep(Duration::from_millis(50));
    };

    let stdout = th_out
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("stdout reader panicked")))?;
    let stderr = th_err
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("stderr reader panicked")))?;

    Ok(ConnectorOutput {
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        success: status.success(),
    })
}

fn read_limited<R: Read>(reader: &mut R, max: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > max {
            return Err(std::io::Error::other(format!(
                "connector output exceeds {max} bytes"
            )));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

fn table_from_json_array(text: &str, table_name: &str) -> anyhow::Result<ExternalTable> {
    let json: Value = serde_json::from_str(text)?;
    let items = json.as_array().cloned().unwrap_or_default();
    let mut columns = Vec::new();
    let mut rows = Vec::new();

    for item in items {
        let mut values = HashMap::new();
        if let Some(obj) = item.as_object() {
            for (key, value) in obj {
                if !columns.contains(key) {
                    columns.push(key.clone());
                }
                values.insert(key.clone(), stringify_json(value));
            }
        }
        rows.push(ExternalRow { values });
    }

    Ok(ExternalTable {
        name: table_name.to_string(),
        columns,
        rows,
    })
}

/// Parse RFC4180-style CSV records, including escaped quotes and newlines
/// inside quoted fields. `psql ... COPY (...) TO STDOUT WITH CSV HEADER`
/// uses these rules for text columns containing commas, quotes, or newlines.
fn parse_csv_records(text: &str) -> anyhow::Result<Vec<Vec<String>>> {
    let mut records = Vec::new();
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut after_quote = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                    after_quote = true;
                }
            } else {
                field.push(c);
            }
            continue;
        }

        match c {
            ',' => {
                fields.push(std::mem::take(&mut field));
                after_quote = false;
            }
            '\n' | '\r' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                fields.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut fields));
                after_quote = false;
            }
            '"' if field.is_empty() && !after_quote => in_quotes = true,
            '"' => anyhow::bail!("unexpected quote in unquoted CSV field"),
            _ if after_quote => {
                anyhow::bail!("unexpected character after closing CSV quote")
            }
            _ => field.push(c),
        }
    }
    if in_quotes {
        anyhow::bail!("unterminated quoted CSV field");
    }
    if !field.is_empty() || !fields.is_empty() || after_quote {
        fields.push(field);
        records.push(fields);
    }
    Ok(records)
}

fn table_from_csv(text: &str, table_name: &str) -> anyhow::Result<ExternalTable> {
    let mut records = parse_csv_records(text)?.into_iter();
    let headers: Vec<String> = records
        .next()
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_string())
        .collect();
    let mut rows = Vec::new();
    for fields in records {
        if fields.len() == 1 && fields[0].trim().is_empty() {
            continue;
        }
        if fields.len() != headers.len() {
            anyhow::bail!(
                "CSV row has {} fields but header has {}",
                fields.len(),
                headers.len()
            );
        }
        let mut values = HashMap::new();
        for (header, value) in headers.iter().zip(fields) {
            values.insert(header.clone(), value.trim().to_string());
        }
        rows.push(ExternalRow { values });
    }
    Ok(ExternalTable {
        name: table_name.to_string(),
        columns: headers,
        rows,
    })
}

fn stringify_json(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_array_connector_scans_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connector.json");
        fs::write(&path, r#"[{"name":"alex","role":"agent"}]"#).unwrap();
        let connector = JsonArrayConnector {
            path: path.to_string_lossy().to_string(),
            table_name: "agents".into(),
        };
        let table = connector.scan().unwrap();
        assert_eq!(table.rows.len(), 1);
    }

    #[test]
    fn csv_parser_scans_rows() {
        let table = table_from_csv("name,role\nalex,agent\n", "agents").unwrap();
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.columns.len(), 2);
    }

    #[test]
    fn json_connector_rejects_outside_workspace_paths() {
        let connector = JsonArrayConnector {
            path: "/etc/passwd".into(),
            table_name: "leak".into(),
        };
        let err = connector
            .scan()
            .expect_err("absolute host paths outside workspace must be rejected");
        assert!(!err.to_string().is_empty());
    }
}
