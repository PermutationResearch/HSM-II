//! Hypergraph memory operations.
//!
//! Replaces the fixed-8-relation-type Postgres `memory_edges` table with a
//! TypeDB `memory-link` relation.  Advantages:
//!   - Fully polymorphic: relation-kind is a first-class typed attribute
//!   - N-ary ready: future hyperedges can add more role-players without schema change
//!   - Contradiction detection: `contradicts` edges are natively traversable
//!   - Temporal bitemporality: `valid-from` / `valid-to` are first-class attributes
//!
//! Postgres remains the source-of-truth for full text; TypeDB stores structure.

use anyhow::Context;
use chrono::{DateTime, Utc};
use futures::TryStreamExt;
use serde::Serialize;
use uuid::Uuid;

use super::client::{tql_datetime, tql_str, TypeDbClient};

// ── Public data types ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct MemoryLinkResult {
    pub from_id: String,
    pub to_id: String,
    pub relation_kind: String,
    pub confidence: f64,
}

// ── Write operations ─────────────────────────────────────────────────────────

/// Sync a memory item into TypeDB.
pub async fn upsert_memory(
    client: &TypeDbClient,
    memory_id: Uuid,
    company_id: Uuid,
    network: &str,
    importance: f64,
    content_summary: &str,
    valid_from: Option<DateTime<Utc>>,
    valid_to: Option<DateTime<Utc>>,
) -> anyhow::Result<()> {
    let id = memory_id.to_string();
    let cid = company_id.to_string();
    let net = tql_str(network);
    let importance = finite_unit(importance);
    let summary = tql_str(content_summary);

    let valid_from_clause = tql_datetime(valid_from)
        .map(|d| format!(", has valid-from {d}"))
        .unwrap_or_default();
    let valid_to_clause = tql_datetime(valid_to)
        .map(|d| format!(", has valid-to {d}"))
        .unwrap_or_default();

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match $m isa memory-item, has hsm-id "{id}"; delete $m isa memory-item;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"insert $m isa memory-item,
                     has hsm-id "{id}",
                     has company-id "{cid}",
                     has memory-network "{net}",
                     has memory-importance {importance},
                     has memory-content "{summary}"{valid_from_clause}{valid_to_clause};"#
            ))
            .await
            .with_context(|| format!("upsert_memory {id}"))?;

            Ok(tx)
        })
        .await
}

/// Create or refresh a directed hyperedge between two memory items.
///
/// `relation_kind` mirrors Postgres `relation_type` values:
///   updates | extends | derives | contradicts | supports | supersedes | related
pub async fn upsert_memory_link(
    client: &TypeDbClient,
    from_id: Uuid,
    to_id: Uuid,
    relation_kind: &str,
    confidence: f64,
) -> anyhow::Result<()> {
    let fid = from_id.to_string();
    let tid = to_id.to_string();
    let kind = tql_str(relation_kind);
    let confidence = finite_unit(confidence);

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match
                     $src isa memory-item, has hsm-id "{fid}";
                     $tgt isa memory-item, has hsm-id "{tid}";
                     $r isa memory-link (source: $src, target: $tgt),
                       has relation-kind "{kind}";
                   delete $r isa memory-link;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"match
                     $src isa memory-item, has hsm-id "{fid}";
                     $tgt isa memory-item, has hsm-id "{tid}";
                   insert
                     $r isa memory-link (source: $src, target: $tgt),
                       has relation-kind "{kind}",
                       has confidence {confidence};"#
            ))
            .await
            .with_context(|| format!("upsert_memory_link {fid} --{kind}--> {tid}"))?;

            Ok(tx)
        })
        .await
}

/// Bulk-sync all edges for a company from Postgres rows.
pub async fn sync_memory_edges(
    client: &TypeDbClient,
    edges: &[(Uuid, Uuid, String, f64)],
) -> anyhow::Result<()> {
    for (from, to, kind, conf) in edges {
        upsert_memory_link(client, *from, *to, kind, *conf).await?;
    }
    Ok(())
}

// ── Read operations ──────────────────────────────────────────────────────────

/// Return all memory links reachable from `seed_id` within `max_hops` hops.
pub async fn query_linked_memories(
    client: &TypeDbClient,
    seed_id: Uuid,
    max_hops: u32,
) -> anyhow::Result<Vec<MemoryLinkResult>> {
    let seed = seed_id.to_string();
    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
    visited.insert(seed.clone());
    let mut frontier = vec![seed];
    let mut results = Vec::new();

    for _ in 0..max_hops {
        if frontier.is_empty() {
            break;
        }
        let mut next_frontier = Vec::new();

        for current in &frontier {
            let cur = current.clone();
            let hop: anyhow::Result<Vec<MemoryLinkResult>> = client
                .read(|tx| {
                    let cur = cur.clone();
                    async move {
                        let answer = tx
                            .query(&format!(
                                r#"match
                                     $src isa memory-item, has hsm-id "{cur}";
                                     $r isa memory-link (source: $src, target: $tgt),
                                       has relation-kind $kind,
                                       has confidence $conf;
                                     $tgt has hsm-id $tid;
                                   get $tid, $kind, $conf;"#
                            ))
                            .await
                            .context("query_linked_memories hop")?;

                        if !answer.is_row_stream() {
                            return Ok(vec![]);
                        }
                        let rows: Vec<_> =
                            answer.into_rows().try_collect().await.context("collect")?;

                        let mut out = Vec::new();
                        for row in &rows {
                            let tid = str_col(row, "tid").unwrap_or_default();
                            let kind = str_col(row, "kind").unwrap_or_default();
                            let conf = finite_unit(dbl_col(row, "conf").unwrap_or(0.5));
                            out.push(MemoryLinkResult {
                                from_id: cur.clone(),
                                to_id: tid,
                                relation_kind: kind,
                                confidence: conf,
                            });
                        }
                        Ok(out)
                    }
                })
                .await;

            for link in hop? {
                if visited.insert(link.to_id.clone()) {
                    next_frontier.push(link.to_id.clone());
                }
                results.push(link);
            }
        }

        frontier = next_frontier;
    }

    Ok(results)
}

/// Return all `contradicts` pairs in a company's memory graph.
pub async fn query_contradiction_pairs(
    client: &TypeDbClient,
    company_id: Uuid,
) -> anyhow::Result<Vec<(String, String)>> {
    let cid = company_id.to_string();

    client
        .read(|tx| async move {
            let answer = tx
                .query(&format!(
                    r#"match
                         $src isa memory-item, has company-id "{cid}", has hsm-id $sid;
                         $tgt isa memory-item, has company-id "{cid}", has hsm-id $tid;
                         $r isa memory-link (source: $src, target: $tgt),
                           has relation-kind "contradicts";
                       get $sid, $tid;"#
                ))
                .await
                .context("query_contradiction_pairs")?;

            if !answer.is_row_stream() {
                return Ok(vec![]);
            }
            let rows: Vec<_> = answer.into_rows().try_collect().await.context("collect")?;

            Ok(rows
                .iter()
                .map(|row| {
                    let sid = str_col(row, "sid").unwrap_or_default();
                    let tid = str_col(row, "tid").unwrap_or_default();
                    (sid, tid)
                })
                .collect())
        })
        .await
}

/// Return memory IDs in a given network ordered by importance desc, up to `limit`.
pub async fn query_memories_by_network(
    client: &TypeDbClient,
    company_id: Uuid,
    network: &str,
    limit: usize,
) -> anyhow::Result<Vec<(String, f64)>> {
    let cid = company_id.to_string();
    let net = tql_str(network);

    client
        .read(|tx| async move {
            let answer = tx
                .query(&format!(
                    r#"match
                         $m isa memory-item,
                           has company-id "{cid}",
                           has memory-network "{net}",
                           has hsm-id $mid,
                           has memory-importance $imp;
                       get $mid, $imp;
                       sort $imp desc;
                       limit {limit};"#
                ))
                .await
                .context("query_memories_by_network")?;

            if !answer.is_row_stream() {
                return Ok(vec![]);
            }
            let rows: Vec<_> = answer.into_rows().try_collect().await.context("collect")?;

            Ok(rows
                .iter()
                .map(|row| {
                    let mid = str_col(row, "mid").unwrap_or_default();
                    let imp = finite_unit(dbl_col(row, "imp").unwrap_or(0.0));
                    (mid, imp)
                })
                .collect())
        })
        .await
}

// ── Value extraction helpers ─────────────────────────────────────────────────

fn str_col(row: &typedb_driver::answer::ConceptRow, var: &str) -> Option<String> {
    row.get(var).ok()??.try_get_string().map(str::to_string)
}

fn dbl_col(row: &typedb_driver::answer::ConceptRow, var: &str) -> Option<f64> {
    let c = row.get(var).ok()??;
    c.try_get_double()
        .or_else(|| c.try_get_integer().map(|i| i as f64))
}

fn finite_unit(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finite_unit_rejects_non_finite_memory_scores() {
        assert_eq!(finite_unit(f64::NAN), 0.0);
        assert_eq!(finite_unit(f64::INFINITY), 0.0);
        assert_eq!(finite_unit(-0.5), 0.0);
        assert_eq!(finite_unit(1.5), 1.0);
    }
}
