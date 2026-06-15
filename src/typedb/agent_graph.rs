//! Agent ontology operations: upsert agents, org hierarchy, skills, capabilities.
//!
//! All writes are idempotent — they delete the old instance before reinserting,
//! so repeated calls with the same `hsm-id` converge to the latest state.

use anyhow::Context;
use futures::TryStreamExt;
use serde::Serialize;
use uuid::Uuid;

use super::client::{tql_str, TypeDbClient};

// ── Public data types ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct AgentSkillProfile {
    pub skill_name: String,
    pub proficiency: f64,
    pub attempts: i64,
    pub successes: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrgChainNode {
    pub agent_id: String,
    pub name: String,
    pub role: String,
    pub depth: i32,
}

// ── Write operations ─────────────────────────────────────────────────────────

/// Insert or replace an agent node.  Removes any previous instance with the
/// same `hsm-id` first so repeated calls are safe.
pub async fn upsert_agent(
    client: &TypeDbClient,
    agent_id: Uuid,
    company_id: Uuid,
    name: &str,
    role: &str,
    status: &str,
    budget_cents: Option<i32>,
) -> anyhow::Result<()> {
    let id = agent_id.to_string();
    let cid = company_id.to_string();
    let name_esc = tql_str(name);
    let role_esc = tql_str(role);
    let status_esc = tql_str(status);

    let budget_clause = budget_cents
        .map(|b| format!(", has budget-cents {b}"))
        .unwrap_or_default();

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match $a isa agent, has hsm-id "{id}"; delete $a isa agent;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"insert $a isa agent,
                     has hsm-id "{id}",
                     has company-id "{cid}",
                     has agent-name "{name_esc}",
                     has agent-role "{role_esc}",
                     has agent-status "{status_esc}"{budget_clause};"#
            ))
            .await
            .with_context(|| format!("upsert_agent {id}"))?;

            Ok(tx)
        })
        .await
}

/// Create or refresh the `supervises` edge between two agents.
pub async fn upsert_supervises(
    client: &TypeDbClient,
    superior_id: Uuid,
    subordinate_id: Uuid,
) -> anyhow::Result<()> {
    let sup = superior_id.to_string();
    let sub = subordinate_id.to_string();

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match
                     $sup isa agent, has hsm-id "{sup}";
                     $sub isa agent, has hsm-id "{sub}";
                     $r isa supervises (superior: $sup, subordinate: $sub);
                   delete $r isa supervises;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"match
                     $sup isa agent, has hsm-id "{sup}";
                     $sub isa agent, has hsm-id "{sub}";
                   insert
                     $r isa supervises (superior: $sup, subordinate: $sub);"#
            ))
            .await
            .with_context(|| format!("upsert_supervises {sup} → {sub}"))?;

            Ok(tx)
        })
        .await
}

/// Insert or replace a skill type in the ontology.
pub async fn upsert_skill(client: &TypeDbClient, skill_name: &str) -> anyhow::Result<()> {
    let sn = tql_str(skill_name);

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match $s isa skill-type, has skill-name "{sn}"; delete $s isa skill-type;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"insert $s isa skill-type, has skill-name "{sn}";"#
            ))
            .await
            .with_context(|| format!("upsert_skill {sn}"))?;

            Ok(tx)
        })
        .await
}

/// Update an agent's proficiency/track-record for a specific skill.
/// Creates both the `skill-type` and the `has-skill` relation if missing.
pub async fn upsert_agent_skill(
    client: &TypeDbClient,
    agent_id: Uuid,
    skill_name: &str,
    proficiency: f64,
    attempts: i64,
    successes: i64,
) -> anyhow::Result<()> {
    let id = agent_id.to_string();
    let sn = tql_str(skill_name);
    let proficiency = finite_unit(proficiency);

    upsert_skill(client, skill_name).await?;

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match
                     $a isa agent, has hsm-id "{id}";
                     $s isa skill-type, has skill-name "{sn}";
                     $r isa has-skill (agent-side: $a, skill-side: $s);
                   delete $r isa has-skill;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"match
                     $a isa agent, has hsm-id "{id}";
                     $s isa skill-type, has skill-name "{sn}";
                   insert
                     $r isa has-skill (agent-side: $a, skill-side: $s),
                       has proficiency {proficiency},
                       has attempt-count {attempts},
                       has success-count {successes};"#
            ))
            .await
            .with_context(|| format!("upsert_agent_skill {id}/{sn}"))?;

            Ok(tx)
        })
        .await
}

/// Register a skill hierarchy edge (parent → child specialisation).
pub async fn upsert_sub_skill(
    client: &TypeDbClient,
    parent: &str,
    child: &str,
) -> anyhow::Result<()> {
    let p = tql_str(parent);
    let c = tql_str(child);

    upsert_skill(client, parent).await?;
    upsert_skill(client, child).await?;

    client
        .write(|tx| async move {
            tx.query(&format!(
                r#"match
                     $p isa skill-type, has skill-name "{p}";
                     $c isa skill-type, has skill-name "{c}";
                     $r isa sub-skill (parent-skill: $p, child-skill: $c);
                   delete $r isa sub-skill;"#
            ))
            .await
            .ok();

            tx.query(&format!(
                r#"match
                     $p isa skill-type, has skill-name "{p}";
                     $c isa skill-type, has skill-name "{c}";
                   insert
                     $r isa sub-skill (parent-skill: $p, child-skill: $c);"#
            ))
            .await
            .with_context(|| format!("upsert_sub_skill {p} → {c}"))?;

            Ok(tx)
        })
        .await
}

// ── Read operations ──────────────────────────────────────────────────────────

/// Return the full skill/capability profile for an agent.
pub async fn query_agent_skills(
    client: &TypeDbClient,
    agent_id: Uuid,
) -> anyhow::Result<Vec<AgentSkillProfile>> {
    let id = agent_id.to_string();

    client
        .read(|tx| async move {
            let answer = tx
                .query(&format!(
                    r#"match
                         $a isa agent, has hsm-id "{id}";
                         $r isa has-skill (agent-side: $a, skill-side: $s),
                           has proficiency $p,
                           has attempt-count $ac,
                           has success-count $sc;
                         $s has skill-name $sn;
                       get $sn, $p, $ac, $sc;"#
                ))
                .await
                .context("query_agent_skills")?;

            if !answer.is_row_stream() {
                return Ok(vec![]);
            }
            let rows: Vec<_> = answer
                .into_rows()
                .try_collect()
                .await
                .context("collect rows")?;

            let mut out = Vec::with_capacity(rows.len());
            for row in &rows {
                let sn = str_col(&row, "sn").unwrap_or_default();
                let p = finite_unit(dbl_col(&row, "p").unwrap_or(0.0));
                let ac = int_col(&row, "ac").unwrap_or(0);
                let sc = int_col(&row, "sc").unwrap_or(0);
                out.push(AgentSkillProfile {
                    skill_name: sn,
                    proficiency: p,
                    attempts: ac,
                    successes: sc,
                });
            }
            Ok(out)
        })
        .await
}

/// Walk the supervision chain upward from `agent_id` toward the root.
/// Returns nodes depth-ordered, depth 1 = direct manager.
pub async fn query_supervision_chain(
    client: &TypeDbClient,
    agent_id: Uuid,
    max_hops: u32,
) -> anyhow::Result<Vec<OrgChainNode>> {
    let id = agent_id.to_string();
    let mut chain = Vec::new();
    let mut current = id;

    for depth in 1..=max_hops {
        let node: anyhow::Result<Option<OrgChainNode>> = client
            .read(|tx| {
                let current = current.clone();
                async move {
                    let answer = tx
                        .query(&format!(
                            r#"match
                                 $sub isa agent, has hsm-id "{current}";
                                 $r isa supervises (superior: $sup, subordinate: $sub);
                                 $sup has hsm-id $sid, has agent-name $sname, has agent-role $srole;
                               get $sid, $sname, $srole;"#
                        ))
                        .await
                        .context("supervision chain hop")?;

                    if !answer.is_row_stream() {
                        return Ok(None);
                    }
                    let rows: Vec<_> = answer.into_rows().try_collect().await.context("collect")?;

                    let row = match rows.first() {
                        Some(r) => r,
                        None => return Ok(None),
                    };

                    Ok(Some(OrgChainNode {
                        agent_id: str_col(row, "sid").unwrap_or_default(),
                        name: str_col(row, "sname").unwrap_or_default(),
                        role: str_col(row, "srole").unwrap_or_default(),
                        depth: depth as i32,
                    }))
                }
            })
            .await;

        match node? {
            Some(n) => {
                current = n.agent_id.clone();
                chain.push(n);
            }
            None => break,
        }
    }

    Ok(chain)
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

fn int_col(row: &typedb_driver::answer::ConceptRow, var: &str) -> Option<i64> {
    row.get(var).ok()??.try_get_integer()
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
    fn finite_unit_rejects_non_finite_proficiency() {
        assert_eq!(finite_unit(f64::NAN), 0.0);
        assert_eq!(finite_unit(f64::INFINITY), 0.0);
        assert_eq!(finite_unit(2.0), 1.0);
    }
}
