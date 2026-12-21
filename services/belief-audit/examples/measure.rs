//! Measure actual durable append and replay costs using a fresh, owned SQLite file.

use belief_audit::{timestamp_now, HistoryItem, Ledger, Scope};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

struct MeasurementFiles {
    database: PathBuf,
    own_directory: Option<PathBuf>,
}

impl Drop for MeasurementFiles {
    fn drop(&mut self) {
        // Only filenames reserved by this invocation are eligible for cleanup.
        for path in [
            self.database.clone(),
            sidecar(&self.database, "-wal"),
            sidecar(&self.database, "-shm"),
        ] {
            let _ = fs::remove_file(path);
        }
        if let Some(directory) = &self.own_directory {
            let _ = fs::remove_dir(directory);
        }
    }
}

fn sidecar(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn bytes(path: &Path) -> u64 {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args_os().skip(1);
    let records = arguments
        .next()
        .map(|value| {
            value
                .into_string()
                .map_err(|_| "record count must be UTF-8")
        })
        .transpose()?
        .map(|value| value.parse::<usize>())
        .transpose()?
        .unwrap_or(10_000);
    if records == 0 {
        return Err("record count must be positive".into());
    }
    let identity = format!(
        "belief-audit-measure-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    );
    let (directory, own_directory) = match arguments.next() {
        Some(directory) => {
            let directory = PathBuf::from(directory);
            fs::create_dir_all(&directory)?;
            (directory, None)
        }
        None => {
            let directory = std::env::temp_dir().join(&identity);
            fs::create_dir(&directory)?;
            (directory.clone(), Some(directory))
        }
    };
    if arguments.next().is_some() {
        return Err("usage: measure [record-count] [directory]".into());
    }
    let database = directory.join(format!("{identity}.sqlite3"));
    // Atomically reserve a new file, never replace a caller's existing database.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&database)?;
    let files = MeasurementFiles {
        database,
        own_directory,
    };
    let scope = Scope {
        company_id: "measurement".into(),
        workflow_id: "reconciliation".into(),
        workflow_version: "v1".into(),
        customer_id: "customer".into(),
    };
    let excerpt: String = "Customer-observed reconciliation errors. "
        .chars()
        .cycle()
        .take(512)
        .collect();
    let items: Vec<_> = (0..records)
        .map(|index| HistoryItem {
            source_type: "sales_call".into(),
            source_id: format!("call-{index}"),
            evidence_ref: format!("crm://calls/{index}#00:18"),
            occurred_at: "2026-11-01T14:00:00Z".into(),
            dimension: "problem".into(),
            claim: "Manual reconciliation causes customer errors".into(),
            excerpt: excerpt.clone(),
            signal: "problem_observed".into(),
            stance: "supports".into(),
            supersedes_id: None,
        })
        .collect();
    let started = Instant::now();
    let mut ledger = Ledger::open(&files.database)?;
    let open_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let appended = ledger.import_history(&scope, &items)?;
    let append_total_ms = started.elapsed().as_secs_f64() * 1000.0;
    if appended.len() != records {
        return Err("append returned an incomplete receipt set".into());
    }
    drop(appended);
    drop(items);
    let started = Instant::now();
    let replay = ledger.read(&scope, &timestamp_now())?;
    let replay_ms = started.elapsed().as_secs_f64() * 1000.0;
    if replay["audit"]["receipts"].as_array().map(Vec::len) != Some(records) {
        return Err("replay returned an incomplete receipt set".into());
    }
    let result = json!({
        "records": records,
        "excerpt_bytes": excerpt.len(),
        "open_ms": open_ms,
        "append_total_ms": append_total_ms,
        "append_us_per_record": append_total_ms * 1000.0 / records as f64,
        "replay_ms": replay_ms,
        "database_bytes": bytes(&files.database),
        "wal_bytes": bytes(&sidecar(&files.database, "-wal")),
        "shm_bytes": bytes(&sidecar(&files.database, "-shm")),
    });
    println!("{}", serde_json::to_string_pretty(&result)?);
    drop(ledger);
    drop(files);
    Ok(())
}
