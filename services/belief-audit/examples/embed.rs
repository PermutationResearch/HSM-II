//! Embed the same durable core used by the CLI, without an HTTP or async runtime.

use belief_audit::{timestamp_now, HistoryItem, Ledger, Scope};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os().nth(1).ok_or(
        "pass an explicit SQLite file path: cargo run --example embed -- /path/history.sqlite3",
    )?;
    let mut ledger = Ledger::open(path)?;
    let scope = Scope {
        company_id: "founder".into(),
        workflow_id: "reconciliation".into(),
        workflow_version: "v1".into(),
        customer_id: "acme".into(),
    };
    ledger.import_history(
        &scope,
        &[HistoryItem {
            source_type: "sales_call".into(),
            source_id: "call-42:problem".into(),
            evidence_ref: "crm://calls/42#00:18".into(),
            occurred_at: "2026-11-01T14:00:00Z".into(),
            dimension: "problem".into(),
            claim: "Manual reconciliation causes customer errors".into(),
            excerpt: "We find reconciliation errors every week.".into(),
            signal: "problem_observed".into(),
            stance: "supports".into(),
            supersedes_id: None,
        }],
    )?;
    let beliefs = ledger.read(&scope, &timestamp_now())?;
    println!("{}", serde_json::to_string_pretty(&beliefs)?);
    Ok(())
}
