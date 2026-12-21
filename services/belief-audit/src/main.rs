//! Thin native command-line adapter for the embeddable evidence ledger.

use belief_audit::{CommercialItem, Error, HistoryItem, Ledger, Record, Result, Scope};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufReader, Write};
use std::path::PathBuf;

#[cfg(feature = "http")]
mod http;
#[cfg(feature = "ingest")]
mod ingest_cli;

const HELP: &str = "Belief Audit — small native founder evidence ledger

Usage: belief-audit [--db PATH] COMMAND [OPTIONS]

Commands:
  import             --file JSON_PATH|-       Append normalized history
  commercial-import  --file JSON_PATH|-       Import trusted commercial receipts
  read               --company-id ID --workflow-id ID --workflow-version VERSION
                     --customer-id ID --as-of RFC3339
  export             [--file NEW_PATH|-]      Export exact receipt records
  restore            --file JSON_PATH|-       Restore an exported archive
  serve              --company-id ID --token-file PATH [--host HOST] [--port PORT]
                     Requires the optional `http` build feature

Default log: $XDG_DATA_HOME/belief-audit/ledger.sqlite3, or
             ~/.local/share/belief-audit/ledger.sqlite3

The library is synchronous and embeddable. No agent runtime or daemon is required.
";

fn main() {
    if let Err(error) = run() {
        eprintln!("belief-audit: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty()
        || args
            .iter()
            .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        print!("{HELP}");
        #[cfg(feature = "ingest")]
        ingest_cli::print_help();
        return Ok(());
    }
    if args.len() == 1 && matches!(args[0].as_str(), "--version" | "-V") {
        println!("belief-audit {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (database, command_index) = if args[0] == "--db" {
        let path = args
            .get(1)
            .ok_or_else(|| Error::invalid("--db requires a path"))?;
        (Some(expand_home(path)?), 2)
    } else {
        (None, 0)
    };
    let command = args
        .get(command_index)
        .ok_or_else(|| Error::invalid("a command is required"))?;
    #[cfg(feature = "ingest")]
    if ingest_cli::handles(command) {
        return ingest_cli::run(command, &args[command_index + 1..], database);
    }
    let allowed: &[&str] = match command.as_str() {
        "import" | "commercial-import" | "restore" | "export" => &["--file"],
        "read" => &[
            "--company-id",
            "--workflow-id",
            "--workflow-version",
            "--customer-id",
            "--as-of",
        ],
        "serve" => &["--company-id", "--token-file", "--host", "--port"],
        _ => return Err(Error::invalid(format!("unknown command: {command}"))),
    };
    let options = parse_options(&args[command_index + 1..], allowed)?;
    if command == "serve" {
        #[cfg(feature = "http")]
        {
            let company = required(&options, "--company-id")?.to_owned();
            let token_file = expand_home(required(&options, "--token-file")?)?;
            let host = options
                .get("--host")
                .map(String::as_str)
                .unwrap_or("127.0.0.1");
            let port = options
                .get("--port")
                .map(String::as_str)
                .unwrap_or("8766")
                .parse::<u16>()
                .map_err(|_| Error::invalid("--port must be an integer from 0 to 65535"))?;
            return http::serve(
                database.map(Ok).unwrap_or_else(default_database)?,
                &company,
                &token_file,
                host,
                port,
            );
        }
        #[cfg(not(feature = "http"))]
        return Err(Error::invalid(
            "serve requires a binary built with --features http",
        ));
    }
    let mut ledger = Ledger::open(database.map(Ok).unwrap_or_else(default_database)?)?;
    match command.as_str() {
        "import" | "commercial-import" => {
            let (scope, items) = import_parts(read_json(required(&options, "--file")?)?)?;
            let receipts = if command == "import" {
                let items: Vec<HistoryItem> = serde_json::from_value(items)?;
                ledger.import_history(&scope, &items)?
            } else {
                let items: Vec<CommercialItem> = serde_json::from_value(items)?;
                ledger.import_commercial(&scope, &items)?
            };
            write_json(&json!({"receipts": receipts}), "-")?;
        }
        "read" => {
            let scope = Scope {
                company_id: required(&options, "--company-id")?.to_owned(),
                workflow_id: required(&options, "--workflow-id")?.to_owned(),
                workflow_version: required(&options, "--workflow-version")?.to_owned(),
                customer_id: required(&options, "--customer-id")?.to_owned(),
            };
            write_json(&ledger.read(&scope, required(&options, "--as-of")?)?, "-")?;
        }
        "export" => write_json(
            &ledger.export_records()?,
            options.get("--file").map(String::as_str).unwrap_or("-"),
        )?,
        "restore" => {
            let records: Vec<Record> =
                serde_json::from_value(read_json(required(&options, "--file")?)?)?;
            write_json(&json!({"restored": ledger.restore_records(&records)?}), "-")?;
        }
        _ => return Err(Error::invalid("unsupported command")),
    }
    Ok(())
}

fn parse_options(args: &[String], allowed: &[&str]) -> Result<BTreeMap<String, String>> {
    if args.len() % 2 != 0 {
        return Err(Error::invalid("every option requires a value"));
    }
    let mut options = BTreeMap::new();
    for pair in args.chunks_exact(2) {
        if !allowed.contains(&pair[0].as_str()) {
            return Err(Error::invalid(format!("unsupported option: {}", pair[0])));
        }
        if options.insert(pair[0].clone(), pair[1].clone()).is_some() {
            return Err(Error::invalid(format!("option repeated: {}", pair[0])));
        }
    }
    Ok(options)
}

fn required<'a>(options: &'a BTreeMap<String, String>, name: &str) -> Result<&'a str> {
    options
        .get(name)
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| Error::invalid(format!("{name} is required")))
}

fn default_database() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        Some(base) => PathBuf::from(base),
        None => PathBuf::from(
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    Error::invalid("set HOME, XDG_DATA_HOME, or an explicit --db path")
                })?,
        )
        .join(".local/share"),
    };
    Ok(base.join("belief-audit/ledger.sqlite3"))
}

fn expand_home(value: &str) -> Result<PathBuf> {
    if value == "~" || value.starts_with("~/") {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| Error::invalid("HOME is required to expand ~"))?;
        return Ok(PathBuf::from(home).join(value.strip_prefix("~/").unwrap_or("")));
    }
    Ok(PathBuf::from(value))
}

fn read_json(path: &str) -> Result<Value> {
    if path == "-" {
        Ok(serde_json::from_reader(io::stdin().lock())?)
    } else {
        Ok(serde_json::from_reader(BufReader::new(fs::File::open(
            expand_home(path)?,
        )?))?)
    }
}

fn import_parts(value: Value) -> Result<(Scope, Value)> {
    let Value::Object(mut object) = value else {
        return Err(Error::invalid("import requires a JSON object"));
    };
    let items = object
        .remove("items")
        .ok_or_else(|| Error::invalid("items is required"))?;
    let scope: Scope = serde_json::from_value(Value::Object(object))?;
    Ok((scope, items))
}

fn write_json(value: &impl Serialize, path: &str) -> Result<()> {
    if path == "-" {
        let mut out = io::BufWriter::new(io::stdout().lock());
        serde_json::to_writer(&mut out, value)?;
        writeln!(out)?;
        out.flush()?;
    } else {
        let mut out = io::BufWriter::new(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(expand_home(path)?)?,
        );
        serde_json::to_writer(&mut out, value)?;
        writeln!(out)?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_and_unknown_options_are_refused() {
        let repeated = ["--file", "one", "--file", "two"].map(str::to_owned);
        assert!(parse_options(&repeated, &["--file"]).is_err());
        assert!(parse_options(&["--unknown".into(), "value".into()], &["--file"]).is_err());
        assert!(parse_options(&["--file".into()], &["--file"]).is_err());
    }

    #[test]
    fn json_import_requires_exact_scope_fields() {
        let valid = json!({"company_id":"c","workflow_id":"w","workflow_version":"v","customer_id":"u","items":[]});
        assert!(import_parts(valid.clone()).is_ok());
        let mut invalid = valid;
        invalid["extra"] = json!(true);
        assert!(import_parts(invalid).is_err());
    }
}
