//! Index archived output from the retired A2A adapter into the bitemporal `BipartiteMemoryGraph` + SQLite.
//!
//! Reads from `{state_dir}/delegations/*.json` (DelegationRecord files),
//! `{state_dir}/delegations/*_close.json` (close records),
//! and `{state_dir}/artifacts/*.json` (artifact objects), then upserts
//! a temporal graph into the SQLite database at `--db`.
//!
//! # Incremental runs
//! Pass `--since <unix_ts>` to skip delegation records whose `created_unix` is
//! older, unless the matching close record's `closed_unix` is at/after
//! `since` — that case is still indexed so a fact opened by a prior run gets
//! its `valid_to` corrected. On first run, omit `--since` to index everything.
//!
//! # Entity / fact schema
//!
//! Entities:
//!   - `agent:{agent_id}`         (kind = "agent")
//!   - `task:{task_id}`           (kind = "task")
//!   - `delegation:{delegation_id}` (kind = "delegation")
//!   - `artifact:{artifact_id}`   (kind = "artifact")
//!
//! Facts (edges):
//!   - `task_delegated_to_agent`: subject=delegation, object=agent
//!     valid_from = DelegationRecord.created_unix
//!     valid_to   = close record's closed_unix (if closed; else open)
//!     tx_time    = created_unix
//!   - `delegation_for_task`: subject=delegation, object=task
//!     timeless   (structural, no temporal range)
//!   - `artifact_produced_by`: subject=artifact, object=delegation
//!     timeless

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::Parser;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use hyper_stigmergy::eval::memory_graph::{
    BipartiteMemoryGraph, Incidence, MemoryEntity, MemoryLayer, ReifiedFact, TemporalRange,
};
use hyper_stigmergy::eval::memory_graph_sqlite::{init_schema, upsert_bipartite_graph};

const MAX_TRANSCRIPT_INDEX_RECORD_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Parser, Debug)]
#[command(name = "hsm-transcript-indexer")]
#[command(about = "Index archived A2A adapter output into the temporal memory graph")]
struct Cli {
    /// Root directory containing archived adapter output.
    #[arg(long, default_value = ".hsmii/a2a_adapter")]
    state_dir: PathBuf,

    /// SQLite database path (created if absent).
    #[arg(long, default_value = ".hsmii/memory_index.db")]
    db: PathBuf,

    /// Only index delegations created at or after this Unix timestamp.
    #[arg(long)]
    since: Option<u64>,

    /// Print a summary of what was indexed without writing to the database.
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

// ── Wire types for files on disk ─────────────────────────────────────────────

/// Archived wire type for delegation records written by the retired adapter.
#[derive(Debug, Deserialize, Serialize)]
struct DelegationRecord {
    delegation_id: String,
    task_id: String,
    trace_id: String,
    from_agent: String,
    to_agent: String,
    objective: String,
    transcript_path: String,
    stdout_path: String,
    stderr_path: String,
    exit_code: Option<i32>,
    created_unix: u64,
}

/// Archived wire type for close records written by the retired adapter.
#[derive(Debug, Deserialize, Serialize)]
struct CloseRecord {
    task_id: String,
    delegation_id: String,
    outcome: String,
    /// May be absent in records written before closed_unix was added.
    closed_unix: Option<u64>,
    /// Optional human note.
    #[serde(default)]
    note: Option<String>,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // ── Load delegation records ───────────────────────────────────────────────
    let delegations_dir = cli.state_dir.join("delegations");
    let artifacts_dir = cli.state_dir.join("artifacts");

    let mut delegations: Vec<DelegationRecord> = Vec::new();
    let mut close_map: HashMap<String, CloseRecord> = HashMap::new(); // delegation_id → close

    if delegations_dir.exists() {
        for entry in std::fs::read_dir(&delegations_dir)
            .with_context(|| format!("reading {}", delegations_dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();

            if !fname.ends_with(".json") {
                continue;
            }

            if fname.ends_with("_close.json") {
                // Close record
                let text = read_text_file_limited(&path, MAX_TRANSCRIPT_INDEX_RECORD_BYTES)
                    .with_context(|| format!("reading {}", path.display()))?;
                match serde_json::from_str::<CloseRecord>(&text) {
                    Ok(cr) => {
                        close_map.insert(cr.delegation_id.clone(), cr);
                    }
                    Err(e) => {
                        eprintln!("WARN: skipping malformed close record {}: {}", fname, e);
                    }
                }
            } else {
                // Main DelegationRecord
                let text = read_text_file_limited(&path, MAX_TRANSCRIPT_INDEX_RECORD_BYTES)
                    .with_context(|| format!("reading {}", path.display()))?;
                match serde_json::from_str::<DelegationRecord>(&text) {
                    Ok(dr) => delegations.push(dr),
                    Err(e) => {
                        eprintln!("WARN: skipping malformed delegation {}: {}", fname, e);
                    }
                }
            }
        }
    }

    // ── Apply --since filter ──────────────────────────────────────────────────
    // Keep a delegation if it was created at/after `since`, OR if it closed
    // at/after `since` even though it was created earlier. Without the
    // second half, a delegation created before `since` and closed after a
    // prior run would be dropped here, so its `task_delegated_to_agent`
    // fact (written open-ended by that prior run) would never be revisited
    // and would keep an open valid range forever across incremental runs.
    if let Some(since) = cli.since {
        delegations.retain(|d| {
            d.created_unix >= since
                || close_map
                    .get(&d.delegation_id)
                    .and_then(|c| c.closed_unix)
                    .is_some_and(|closed| closed >= since)
        });
    }

    // ── Load artifact records ─────────────────────────────────────────────────
    let mut artifacts: Vec<(String, Value)> = Vec::new(); // (artifact_id, raw)
    if artifacts_dir.exists() {
        for entry in std::fs::read_dir(&artifacts_dir)
            .with_context(|| format!("reading {}", artifacts_dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let text = read_text_file_limited(&path, MAX_TRANSCRIPT_INDEX_RECORD_BYTES)
                .with_context(|| format!("reading {}", path.display()))?;
            match serde_json::from_str::<Value>(&text) {
                Ok(v) => {
                    if let Some(id) = v
                        .get("artifact_id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                    {
                        artifacts.push((id, v));
                    } else {
                        eprintln!(
                            "WARN: artifact {} missing artifact_id field, skipping",
                            path.display()
                        );
                    }
                }
                Err(e) => {
                    eprintln!(
                        "WARN: skipping malformed artifact {}: {}",
                        path.display(),
                        e
                    );
                }
            }
        }
    }

    // ── Build the graph ───────────────────────────────────────────────────────
    let mut g = BipartiteMemoryGraph::default();

    // Collect unique agent ids for entity creation.
    let mut agent_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

    for dr in &delegations {
        agent_ids.insert(dr.from_agent.clone());
        agent_ids.insert(dr.to_agent.clone());

        // task entity
        upsert_entity(
            &mut g,
            &format!("task:{}", dr.task_id),
            MemoryLayer::Episodic,
            "task",
            Some(&dr.task_id),
            serde_json::json!({"trace_id": dr.trace_id}),
        );

        // delegation entity
        upsert_entity(
            &mut g,
            &format!("delegation:{}", dr.delegation_id),
            MemoryLayer::Episodic,
            "delegation",
            Some(&dr.delegation_id),
            serde_json::json!({
                "objective": dr.objective,
                "from_agent": dr.from_agent,
                "to_agent": dr.to_agent,
                "transcript_path": dr.transcript_path,
                "exit_code": dr.exit_code,
            }),
        );

        // Look up close record for valid_to.
        let close = close_map.get(&dr.delegation_id);
        let valid_to = close.and_then(|c| c.closed_unix);
        let outcome = close.map(|c| c.outcome.as_str()).unwrap_or("open");

        let valid = match valid_to {
            Some(to) => TemporalRange::closed(dr.created_unix, to),
            None => TemporalRange::open(dr.created_unix),
        };

        // fact: task_delegated_to_agent
        // delegation ──[task_delegated_to_agent]──► agent
        let fact_id = format!("fact:delegated:{}:{}", dr.delegation_id, dr.to_agent);
        g.facts.push(ReifiedFact {
            id: fact_id.clone(),
            layer: MemoryLayer::Episodic,
            relation: "task_delegated_to_agent".into(),
            properties: serde_json::json!({
                "outcome": outcome,
                "created_unix": dr.created_unix,
                "closed_unix": valid_to,
            }),
            valid,
            tx_time_unix: dr.created_unix,
            supersedes_fact_id: None,
        });
        g.incidence.push(Incidence {
            entity_id: format!("delegation:{}", dr.delegation_id),
            fact_id: fact_id.clone(),
            role: "subject".into(),
        });
        g.incidence.push(Incidence {
            entity_id: format!("agent:{}", dr.to_agent),
            fact_id: fact_id.clone(),
            role: "object".into(),
        });

        // fact: delegation_for_task (structural, timeless)
        let struct_fact_id = format!("fact:for_task:{}:{}", dr.delegation_id, dr.task_id);
        g.facts.push(ReifiedFact {
            id: struct_fact_id.clone(),
            layer: MemoryLayer::Episodic,
            relation: "delegation_for_task".into(),
            properties: serde_json::json!({}),
            valid: TemporalRange::timeless(),
            tx_time_unix: dr.created_unix,
            supersedes_fact_id: None,
        });
        g.incidence.push(Incidence {
            entity_id: format!("delegation:{}", dr.delegation_id),
            fact_id: struct_fact_id.clone(),
            role: "subject".into(),
        });
        g.incidence.push(Incidence {
            entity_id: format!("task:{}", dr.task_id),
            fact_id: struct_fact_id.clone(),
            role: "object".into(),
        });

        // fact: from_agent_dispatched (who sent the delegation)
        let from_fact_id = format!("fact:dispatched:{}:{}", dr.delegation_id, dr.from_agent);
        g.facts.push(ReifiedFact {
            id: from_fact_id.clone(),
            layer: MemoryLayer::Episodic,
            relation: "agent_dispatched_delegation".into(),
            properties: serde_json::json!({}),
            valid: TemporalRange::timeless(),
            tx_time_unix: dr.created_unix,
            supersedes_fact_id: None,
        });
        g.incidence.push(Incidence {
            entity_id: format!("agent:{}", dr.from_agent),
            fact_id: from_fact_id.clone(),
            role: "subject".into(),
        });
        g.incidence.push(Incidence {
            entity_id: format!("delegation:{}", dr.delegation_id),
            fact_id: from_fact_id.clone(),
            role: "object".into(),
        });
    }

    for agent_id in &agent_ids {
        upsert_entity(
            &mut g,
            &format!("agent:{agent_id}"),
            MemoryLayer::Semantic,
            "agent",
            Some(agent_id),
            serde_json::json!({}),
        );
    }

    // Artifacts
    for (artifact_id, artifact_val) in &artifacts {
        upsert_entity(
            &mut g,
            &format!("artifact:{artifact_id}"),
            MemoryLayer::Episodic,
            "artifact",
            Some(artifact_id),
            artifact_val.clone(),
        );

        // Link artifact to its producing delegation if present.
        if let Some(delegation_id) = artifact_val.get("delegation_id").and_then(Value::as_str) {
            // Only emit if we have the delegation entity already.
            let delegation_key = format!("delegation:{delegation_id}");
            if g.entities.iter().any(|e| e.id == delegation_key) {
                let tx_time = delegations
                    .iter()
                    .find(|d| d.delegation_id == delegation_id)
                    .map(|d| d.created_unix)
                    .unwrap_or(0);

                let art_fact_id = format!("fact:artifact_produced:{artifact_id}:{delegation_id}");
                g.facts.push(ReifiedFact {
                    id: art_fact_id.clone(),
                    layer: MemoryLayer::Episodic,
                    relation: "artifact_produced_by".into(),
                    properties: serde_json::json!({}),
                    valid: TemporalRange::timeless(),
                    tx_time_unix: tx_time,
                    supersedes_fact_id: None,
                });
                g.incidence.push(Incidence {
                    entity_id: format!("artifact:{artifact_id}"),
                    fact_id: art_fact_id.clone(),
                    role: "subject".into(),
                });
                g.incidence.push(Incidence {
                    entity_id: delegation_key,
                    fact_id: art_fact_id.clone(),
                    role: "object".into(),
                });
            }
        }
    }

    // ── Summary ───────────────────────────────────────────────────────────────
    // Count closures among the delegations actually indexed this run, not
    // every close record on disk (which may include ones for delegations
    // excluded by --since or missing entirely).
    let indexed_closed_count = delegations
        .iter()
        .filter(|d| close_map.contains_key(&d.delegation_id))
        .count();
    println!(
        "Indexed: {} delegations  ({} closed)  {} artifacts → {} entities, {} facts, {} incidence rows",
        delegations.len(),
        indexed_closed_count,
        artifacts.len(),
        g.entities.len(),
        g.facts.len(),
        g.incidence.len(),
    );

    if cli.dry_run {
        println!("--dry-run: skipping database write.");
        return Ok(());
    }

    // ── Upsert ────────────────────────────────────────────────────────────────
    if let Some(parent) = cli.db.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating db parent dir {}", parent.display()))?;
        }
    }
    let mut conn = Connection::open(&cli.db)
        .with_context(|| format!("opening database {}", cli.db.display()))?;
    init_schema(&conn).context("init schema")?;
    upsert_bipartite_graph(&mut conn, &g).context("upsert graph")?;

    println!("Written to {}", cli.db.display());
    Ok(())
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn upsert_entity(
    g: &mut BipartiteMemoryGraph,
    id: &str,
    layer: MemoryLayer,
    kind: &str,
    label: Option<&str>,
    properties: Value,
) {
    if let Some(existing) = g.entities.iter_mut().find(|e| e.id == id) {
        // Merge: prefer richer label and newer properties.
        if existing.label.is_none() && label.is_some() {
            existing.label = label.map(str::to_string);
        }
        existing.properties = properties;
    } else {
        g.entities.push(MemoryEntity {
            id: id.to_string(),
            layer,
            kind: kind.to_string(),
            label: label.map(str::to_string),
            properties,
        });
    }
}

fn read_text_file_limited(path: &Path, max_bytes: u64) -> anyhow::Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        anyhow::bail!("{} is not a regular file", path.display());
    }
    if meta.len() > max_bytes {
        anyhow::bail!("{} exceeds {max_bytes} bytes", path.display());
    }
    Ok(std::fs::read_to_string(path)?)
}
