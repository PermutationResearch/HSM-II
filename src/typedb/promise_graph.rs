//! Promise graph operations — multi-agent coordination via Promise Theory.
//!
//! Inspired by Mark Burgess's Promise Theory: agents make typed commitments to
//! each other, and the system tracks whether those promises are kept or broken.
//! This persists the in-memory `social_memory` demo in TypeDB where it is
//! queryable across sessions.
//!
//! Key queries enabled:
//!   - "Which agents have the highest promise-keeping rate for task type X?"
//!   - "Which promises are pending for agent Y?"
//!   - "Best delegation candidates for a given skill?"

use anyhow::Context;
use chrono::{DateTime, Utc};
use futures::TryStreamExt;
use serde::Serialize;
use uuid::Uuid;

use super::client::{tql_str, TypeDbClient};

// ── Public data types ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct PromiseStats {
    pub agent_id: String,
    pub total: i64,
    pub kept: i64,
    pub broken: i64,
    pub pending: i64,
    /// Reliability = kept / (kept + broken); 0.0 if no resolved promises yet.
    pub reliability: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DelegationCandidate {
    pub agent_id: String,
    pub agent_name: String,
    pub skill_name: String,
    pub proficiency: f64,
    pub reliability: f64,
    /// Composite score: 0.6 × proficiency + 0.4 × reliability
    pub composite_score: f64,
}

// ── Write operations ─────────────────────────────────────────────────────────

/// Register a new promise.  Status defaults to `"pending"`.
pub async fn upsert_promise(
    client: &TypeDbClient,
    promise_id: Uuid,
    company_id: Uuid,
    promisor_id: Uuid,
    promisee_id: Uuid,
    content: &str,
    created_at: DateTime<Utc>,
) -> anyhow::Result<()> {
    let pid = promise_id.to_string();
    let cid = company_id.to_string();
    let pror = promisor_id.to_string();
    let pree = promisee_id.to_string();
    let content_esc = tql_str(content);
    let created = created_at.format("%Y-%m-%dT%H:%M:%S").to_string();

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match $p isa promise, has hsm-id "{pid}"; delete $p isa promise;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"insert $p isa promise,
                     has hsm-id "{pid}",
                     has company-id "{cid}",
                     has promise-content "{content_esc}",
                     has promise-status "pending",
                     has created-at {created};"#
            ))
            .await
            .with_context(|| format!("insert promise {pid}"))?;

            tx.query(&format!(
                r#"match
                     $a isa agent, has hsm-id "{pror}";
                     $p isa promise, has hsm-id "{pid}";
                   insert
                     $r isa makes-promise (promisor: $a, promise-node: $p);"#
            ))
            .await
            .with_context(|| format!("makes-promise {pror} → {pid}"))?;

            tx.query(&format!(
                r#"match
                     $a isa agent, has hsm-id "{pree}";
                     $p isa promise, has hsm-id "{pid}";
                   insert
                     $r isa receives-promise (promisee: $a, promise-node: $p);"#
            ))
            .await
            .with_context(|| format!("receives-promise {pree} → {pid}"))?;

            Ok(tx)
        })
        .await
}

/// Update a promise's status to `"kept"` or `"broken"` and record resolution time.
pub async fn resolve_promise(
    client: &TypeDbClient,
    promise_id: Uuid,
    status: &str,
    resolved_at: DateTime<Utc>,
) -> anyhow::Result<()> {
    let pid = promise_id.to_string();
    let status_esc = tql_str(status);
    let resolved = resolved_at.format("%Y-%m-%dT%H:%M:%S").to_string();

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match
                     $p isa promise, has hsm-id "{pid}", has promise-status $s;
                   delete $p has promise-status $s;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"match $p isa promise, has hsm-id "{pid}";
                   insert $p has promise-status "{status_esc}", has resolved-at {resolved};"#
            ))
            .await
            .with_context(|| format!("resolve_promise {pid} → {status_esc}"))?;

            Ok(tx)
        })
        .await
}

/// Record a task delegation event.
pub async fn upsert_delegation(
    client: &TypeDbClient,
    delegator_id: Uuid,
    task_id: Uuid,
    confidence: f64,
    created_at: DateTime<Utc>,
) -> anyhow::Result<()> {
    let del = delegator_id.to_string();
    let tid = task_id.to_string();
    let confidence = finite_unit(confidence);
    let created = created_at.format("%Y-%m-%dT%H:%M:%S").to_string();

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match
                     $a isa agent, has hsm-id "{del}";
                     $t isa task, has hsm-id "{tid}";
                     $r isa delegates-task (delegator: $a, task-node: $t);
                   delete $r isa delegates-task;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"match
                     $a isa agent, has hsm-id "{del}";
                     $t isa task, has hsm-id "{tid}";
                   insert
                     $r isa delegates-task (delegator: $a, task-node: $t),
                       has confidence {confidence},
                       has created-at {created};"#
            ))
            .await
            .with_context(|| format!("upsert_delegation {del} → task {tid}"))?;

            Ok(tx)
        })
        .await
}

// ── Read operations ──────────────────────────────────────────────────────────

/// Compute promise statistics for an agent (promisor perspective).
pub async fn query_promise_stats(
    client: &TypeDbClient,
    agent_id: Uuid,
) -> anyhow::Result<PromiseStats> {
    let id = agent_id.to_string();

    let statuses: Vec<String> = client
        .read(|tx| async move {
            let answer = tx
                .query(&format!(
                    r#"match
                         $a isa agent, has hsm-id "{id}";
                         $r isa makes-promise (promisor: $a, promise-node: $p);
                         $p has promise-status $status;
                       get $status;"#
                ))
                .await
                .context("query_promise_stats")?;

            if !answer.is_row_stream() {
                return Ok(vec![]);
            }
            let rows: Vec<_> = answer.into_rows().try_collect().await.context("collect")?;

            Ok(rows
                .iter()
                .filter_map(|row| str_col(row, "status"))
                .collect())
        })
        .await?;

    let total = statuses.len() as i64;
    let kept = statuses.iter().filter(|s| s.as_str() == "kept").count() as i64;
    let broken = statuses.iter().filter(|s| s.as_str() == "broken").count() as i64;
    let pending = statuses.iter().filter(|s| s.as_str() == "pending").count() as i64;
    let reliability = if kept + broken > 0 {
        kept as f64 / (kept + broken) as f64
    } else {
        0.0
    };

    Ok(PromiseStats {
        agent_id: agent_id.to_string(),
        total,
        kept,
        broken,
        pending,
        reliability,
    })
}

/// Find the best delegation candidates for a task requiring `skill_name`.
///
/// Scores agents by: 0.6 × proficiency + 0.4 × promise-keeping reliability.
pub async fn query_delegation_candidates(
    client: &TypeDbClient,
    company_id: Uuid,
    skill_name: &str,
) -> anyhow::Result<Vec<DelegationCandidate>> {
    let cid = company_id.to_string();
    let sn = tql_str(skill_name);

    let agent_skills: Vec<(String, String, f64)> = client
        .read(|tx| {
            let cid = cid.clone();
            let sn = sn.clone();
            async move {
                let answer = tx
                    .query(&format!(
                        r#"match
                             $a isa agent, has company-id "{cid}",
                               has hsm-id $aid, has agent-name $aname;
                             $s isa skill-type, has skill-name "{sn}";
                             $r isa has-skill (agent-side: $a, skill-side: $s),
                               has proficiency $p;
                           get $aid, $aname, $p;"#
                    ))
                    .await
                    .context("delegation candidates: skill query")?;

                if !answer.is_row_stream() {
                    return Ok(vec![]);
                }
                let rows: Vec<_> = answer.into_rows().try_collect().await.context("collect")?;

                Ok(rows
                    .iter()
                    .filter_map(|row| {
                        let aid = str_col(row, "aid")?;
                        let aname = str_col(row, "aname")?;
                        let p = finite_unit(dbl_col(row, "p").unwrap_or(0.0));
                        Some((aid, aname, p))
                    })
                    .collect())
            }
        })
        .await?;

    let mut candidates = Vec::with_capacity(agent_skills.len());
    for (aid, aname, proficiency) in agent_skills {
        let agent_uuid = Uuid::parse_str(&aid).unwrap_or(Uuid::nil());
        let stats = query_promise_stats(client, agent_uuid)
            .await
            .unwrap_or(PromiseStats {
                agent_id: aid.clone(),
                total: 0,
                kept: 0,
                broken: 0,
                pending: 0,
                reliability: 0.5, // Jumpstart Weighting cold-start prior
            });

        // Cold-start prior of 0.5 for agents with no resolved promises
        let reliability = if stats.total == 0 {
            0.5
        } else {
            finite_unit(stats.reliability)
        };
        let composite_score = finite_unit(0.6 * proficiency + 0.4 * reliability);

        candidates.push(DelegationCandidate {
            agent_id: aid,
            agent_name: aname,
            skill_name: skill_name.to_string(),
            proficiency,
            reliability,
            composite_score,
        });
    }

    candidates.sort_by(|a, b| b.composite_score.total_cmp(&a.composite_score));
    Ok(candidates)
}

/// Return all pending promises owed to `agent_id` (as promisee).
pub async fn query_pending_promises_for(
    client: &TypeDbClient,
    agent_id: Uuid,
) -> anyhow::Result<Vec<(String, String)>> {
    let id = agent_id.to_string();

    client
        .read(|tx| async move {
            let answer = tx
                .query(&format!(
                    r#"match
                         $a isa agent, has hsm-id "{id}";
                         $r isa receives-promise (promisee: $a, promise-node: $p);
                         $p has hsm-id $pid, has promise-content $content,
                           has promise-status "pending";
                       get $pid, $content;"#
                ))
                .await
                .context("query_pending_promises_for")?;

            if !answer.is_row_stream() {
                return Ok(vec![]);
            }
            let rows: Vec<_> = answer.into_rows().try_collect().await.context("collect")?;

            Ok(rows
                .iter()
                .filter_map(|row| {
                    let pid = str_col(row, "pid")?;
                    let content = str_col(row, "content")?;
                    Some((pid, content))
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
    fn finite_unit_rejects_non_finite_scores() {
        assert_eq!(finite_unit(f64::NAN), 0.0);
        assert_eq!(finite_unit(f64::INFINITY), 0.0);
        assert_eq!(finite_unit(-1.0), 0.0);
        assert_eq!(finite_unit(2.0), 1.0);
        assert_eq!(finite_unit(0.42), 0.42);
    }
}
