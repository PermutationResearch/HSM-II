//! SQLite DDL and upserts for [`super::memory_graph::BipartiteMemoryGraph`].
//!
//! Three tables mirror the JSON export: entities, reified facts, incidence (bipartite links).
//! Use `upsert_bipartite_graph` after `init_schema` (idempotent).
//!
//! # Bitemporal columns on `hsm_memory_fact`
//!
//! - `valid_from_unix` / `valid_to_unix`: valid-time interval (NULL = open-ended / timeless).
//! - `tx_time_unix`: transaction-time — when the agent first recorded this fact. Immutable.
//! - `supersedes_fact_id`: chain pointer to the older fact this one replaces.
//!
//! Compound temporal indexes support three query shapes:
//! 1. Valid-time scan: `WHERE valid_from_unix <= ? AND (valid_to_unix IS NULL OR valid_to_unix > ?)`
//! 2. Transaction-time scan: `WHERE tx_time_unix <= ?`
//! 3. Diff query: join incidence on entity, filter `tx_time_unix > ?`

use std::path::Path;

use rusqlite::Connection;

use super::memory_graph::{BipartiteMemoryGraph, MemoryEntity, ReifiedFact};

const MAX_MEMORY_GRAPH_JSON_BYTES: u64 = 128 * 1024 * 1024;

/// Full DDL (enables foreign keys; safe to run multiple times).
pub const MEMORY_GRAPH_DDL: &str = r#"
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS hsm_memory_entity (
  id TEXT PRIMARY KEY NOT NULL,
  layer TEXT NOT NULL,
  kind TEXT NOT NULL,
  label TEXT,
  properties TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS hsm_memory_fact (
  id TEXT PRIMARY KEY NOT NULL,
  layer TEXT NOT NULL,
  relation TEXT NOT NULL,
  properties TEXT NOT NULL DEFAULT '{}',
  -- valid-time (when was this true in the world)
  valid_from_unix INTEGER,
  valid_to_unix   INTEGER,
  -- transaction-time (when did the agent first record this — immutable)
  tx_time_unix    INTEGER NOT NULL DEFAULT 0,
  -- supersession chain
  supersedes_fact_id TEXT REFERENCES hsm_memory_fact(id) ON DELETE SET NULL
);
CREATE TABLE IF NOT EXISTS hsm_memory_incidence (
  entity_id TEXT NOT NULL,
  fact_id TEXT NOT NULL,
  role TEXT NOT NULL,
  PRIMARY KEY (entity_id, fact_id, role)
);

-- Structural indexes
CREATE INDEX IF NOT EXISTS idx_hsm_entity_kind     ON hsm_memory_entity(kind);
CREATE INDEX IF NOT EXISTS idx_hsm_incidence_fact  ON hsm_memory_incidence(fact_id);
CREATE INDEX IF NOT EXISTS idx_hsm_incidence_entity ON hsm_memory_incidence(entity_id);
CREATE INDEX IF NOT EXISTS idx_hsm_incidence_role  ON hsm_memory_incidence(role);
CREATE INDEX IF NOT EXISTS idx_hsm_fact_relation   ON hsm_memory_fact(relation);

-- Temporal indexes
CREATE INDEX IF NOT EXISTS idx_hsm_fact_valid_from ON hsm_memory_fact(valid_from_unix);
CREATE INDEX IF NOT EXISTS idx_hsm_fact_valid_to   ON hsm_memory_fact(valid_to_unix);
CREATE INDEX IF NOT EXISTS idx_hsm_fact_tx_time    ON hsm_memory_fact(tx_time_unix);
-- Compound for temporal range scans (relation + both time axes together)
CREATE INDEX IF NOT EXISTS idx_hsm_fact_temporal   ON hsm_memory_fact(relation, valid_from_unix, valid_to_unix);
-- Partial index for supersession lookup — only rows that actually have a predecessor
CREATE INDEX IF NOT EXISTS idx_hsm_fact_supersedes ON hsm_memory_fact(supersedes_fact_id)
  WHERE supersedes_fact_id IS NOT NULL;
"#;

/// Apply schema to an open connection.
pub fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(MEMORY_GRAPH_DDL)
}

/// Remove all graph rows (use before a full re-ingest if you need exact mirror of JSON).
pub fn delete_all_graph_rows(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM hsm_memory_incidence;
         DELETE FROM hsm_memory_fact;
         DELETE FROM hsm_memory_entity;",
    )
}

fn props_json(v: &serde_json::Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "{}".into())
}

/// Insert or replace all rows from a projected graph (batched in one transaction).
///
/// Temporal columns (`valid_from_unix`, `valid_to_unix`, `tx_time_unix`, `supersedes_fact_id`)
/// are persisted from the [`ReifiedFact`] bitemporal fields.
pub fn upsert_bipartite_graph(
    conn: &mut Connection,
    g: &BipartiteMemoryGraph,
) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;

    {
        let mut stmt = tx.prepare(
            "INSERT INTO hsm_memory_entity (id, layer, kind, label, properties)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               layer = excluded.layer,
               kind = excluded.kind,
               label = excluded.label,
               properties = excluded.properties",
        )?;
        for MemoryEntity {
            id,
            layer,
            kind,
            label,
            properties,
        } in &g.entities
        {
            stmt.execute((
                id.as_str(),
                layer.as_sql(),
                kind.as_str(),
                label.as_deref(),
                props_json(properties).as_str(),
            ))?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT INTO hsm_memory_fact
               (id, layer, relation, properties,
                valid_from_unix, valid_to_unix, tx_time_unix, supersedes_fact_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
               layer              = excluded.layer,
               relation           = excluded.relation,
               properties         = excluded.properties,
               valid_from_unix    = excluded.valid_from_unix,
               valid_to_unix      = excluded.valid_to_unix,
               supersedes_fact_id = excluded.supersedes_fact_id
               -- tx_time_unix is intentionally NOT updated on conflict (immutable)",
        )?;
        for fact in &g.facts {
            let ReifiedFact {
                id,
                layer,
                relation,
                properties,
                valid,
                tx_time_unix,
                supersedes_fact_id,
            } = fact;
            stmt.execute((
                id.as_str(),
                layer.as_sql(),
                relation.as_str(),
                props_json(properties).as_str(),
                valid.from_unix.map(|v| v as i64),
                valid.to_unix.map(|v| v as i64),
                *tx_time_unix as i64,
                supersedes_fact_id.as_deref(),
            ))?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT INTO hsm_memory_incidence (entity_id, fact_id, role)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(entity_id, fact_id, role) DO NOTHING",
        )?;
        for inc in &g.incidence {
            stmt.execute((
                inc.entity_id.as_str(),
                inc.fact_id.as_str(),
                inc.role.as_str(),
            ))?;
        }
    }

    tx.commit()
}

/// SQL helper: return all facts valid at `ts` (valid-time query) for a given entity.
///
/// Returns rows from `hsm_memory_fact` joined to `hsm_memory_incidence`.
pub const SQL_FACTS_VALID_AT_FOR_ENTITY: &str = r#"
SELECT f.id, f.relation, f.properties, f.valid_from_unix, f.valid_to_unix, f.tx_time_unix,
       f.supersedes_fact_id
FROM hsm_memory_fact f
JOIN hsm_memory_incidence i ON i.fact_id = f.id
WHERE i.entity_id = ?1
  AND (f.valid_from_unix IS NULL OR f.valid_from_unix <= ?2)
  AND (f.valid_to_unix   IS NULL OR f.valid_to_unix   >  ?2)
ORDER BY f.valid_from_unix ASC, f.tx_time_unix ASC
"#;

/// SQL helper: diff query — facts for an entity first recorded after `since_tx`.
pub const SQL_ENTITY_DIFF_SINCE: &str = r#"
SELECT f.id, f.relation, f.properties, f.valid_from_unix, f.valid_to_unix, f.tx_time_unix,
       f.supersedes_fact_id
FROM hsm_memory_fact f
JOIN hsm_memory_incidence i ON i.fact_id = f.id
WHERE i.entity_id = ?1
  AND f.tx_time_unix > ?2
ORDER BY f.tx_time_unix ASC
"#;

/// Parse JSON (e.g. `memory_graph.json` from `hsm-eval`) and upsert into `db_path`.
pub fn ingest_json_file(db_path: &Path, json_path: &Path) -> anyhow::Result<()> {
    let text = read_text_file_limited(json_path, MAX_MEMORY_GRAPH_JSON_BYTES)?;
    let g: BipartiteMemoryGraph = serde_json::from_str(&text)?;
    let mut conn = Connection::open(db_path)?;
    init_schema(&conn)?;
    upsert_bipartite_graph(&mut conn, &g)?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::super::memory_graph::{
        BeliefSnapshot, BipartiteMemoryGraph, HsmMemorySnapshot, ReifiedFact, TemporalRange,
    };
    use super::super::trace::{BeliefRankEntry, HsmTurnTrace};
    use super::*;

    fn make_snap() -> HsmMemorySnapshot {
        HsmMemorySnapshot {
            beliefs: vec![BeliefSnapshot {
                index: 0,
                content: "x".into(),
                confidence: 1.0,
                domain: None,
                source_task: "t1".into(),
                source_turn: 0,
                created_at: 1_000,
                keywords: vec![],
                source_excerpt: None,
                supporting_evidence: vec![],
                contradicting_evidence: vec![],
                supersedes_belief_index: None,
                evidence_belief_indices: vec![],
                human_committed: false,
                claims: vec![],
            }],
            session_summaries: vec![],
            skills: vec![],
        }
    }

    #[test]
    fn upsert_roundtrip_in_memory() {
        let snap = make_snap();
        let traces = vec![HsmTurnTrace {
            task_id: "t1".into(),
            turn_index: 1,
            session: 1,
            requires_recall: true,
            selected_skill_id: Some("s1".into()),
            selected_skill_domain: Some("software_engineering".into()),
            belief_ranks: vec![BeliefRankEntry {
                belief_index: 0,
                score: 0.9,
                source_task: "t1".into(),
                preview: "preview".into(),
            }],
            session_summaries_injected: vec![1],
            injected_char_len: 10,
            injected_preview: "hi".into(),
            session_compaction_applied: false,
            session_history_len: 0,
        }];
        let g = BipartiteMemoryGraph::project_from_snapshot_with_traces(&snap, &traces);

        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        upsert_bipartite_graph(&mut conn, &g).unwrap();

        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM hsm_memory_entity", [], |r| r.get(0))
            .unwrap();
        assert!(n >= 3);
        let f: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM hsm_memory_fact WHERE relation = 'retrieval_turn'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(f, 1);
        let r: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM hsm_memory_fact WHERE relation = 'ranked_belief_at_turn'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(r, 1);
        let e: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM hsm_memory_entity WHERE kind = 'evidence_turn'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(e, 1);
    }

    #[test]
    fn temporal_columns_persisted_and_queryable() {
        let mut g = BipartiteMemoryGraph::default();
        // Fact valid from t=100 to t=200, recorded at tx=50
        g.facts.push(ReifiedFact {
            id: "f1".into(),
            layer: super::super::memory_graph::MemoryLayer::Semantic,
            relation: "prefers_lowercase".into(),
            properties: serde_json::json!({}),
            valid: TemporalRange::closed(100, 200),
            tx_time_unix: 50,
            supersedes_fact_id: None,
        });
        // Fact valid from t=200 onwards (correction), recorded at tx=210
        g.facts.push(ReifiedFact {
            id: "f2".into(),
            layer: super::super::memory_graph::MemoryLayer::Semantic,
            relation: "prefers_uppercase".into(),
            properties: serde_json::json!({}),
            valid: TemporalRange::open(200),
            tx_time_unix: 210,
            supersedes_fact_id: Some("f1".into()),
        });
        g.incidence.push(super::super::memory_graph::Incidence {
            entity_id: "user:alice".into(),
            fact_id: "f1".into(),
            role: "subject".into(),
        });
        g.incidence.push(super::super::memory_graph::Incidence {
            entity_id: "user:alice".into(),
            fact_id: "f2".into(),
            role: "subject".into(),
        });

        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        upsert_bipartite_graph(&mut conn, &g).unwrap();

        // valid-time query: at t=150 only f1 should be valid
        let count_at_150: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM hsm_memory_fact
                 WHERE (valid_from_unix IS NULL OR valid_from_unix <= 150)
                   AND (valid_to_unix   IS NULL OR valid_to_unix   >  150)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_at_150, 1, "only f1 valid at t=150");

        // valid-time query: at t=250 only f2 should be valid
        let count_at_250: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM hsm_memory_fact
                 WHERE (valid_from_unix IS NULL OR valid_from_unix <= 250)
                   AND (valid_to_unix   IS NULL OR valid_to_unix   >  250)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_at_250, 1, "only f2 valid at t=250");

        // tx-time query: facts known at tx=100 → only f1 (f2 was recorded at tx=210)
        let count_known_at_100: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM hsm_memory_fact WHERE tx_time_unix <= 100",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_known_at_100, 1, "only f1 known at tx=100");

        // supersedes chain persisted
        let sup: Option<String> = conn
            .query_row(
                "SELECT supersedes_fact_id FROM hsm_memory_fact WHERE id = 'f2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sup.as_deref(), Some("f1"));
    }
}
