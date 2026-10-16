//! Nightly memory consolidation worker: selects groups of related memories
//! without a model and turns each new group into one task for an agent.
//!
//! Bead: `hsm-memory-consolidation-worker-vlce`. Design:
//! `docs/plans/2026-10-01-memory-consolidation.md`.
//!
//! The model work runs as ordinary governed agent work: the task is picked up
//! by the normal dispatch path (budget, guardrails, kill switches), and the
//! agent submits its draft with the `company_memory_consolidate` tool. That
//! route (`company_memory::memory_consolidation_routes`) calls
//! `memory_arbitrator::consolidate_memory` with mandatory review, so every
//! consolidated memory is quarantined until a human approves it, and approval
//! restores the `derives` lineage to its parents.
//!
//! Off by default: set `HSM_MEMORY_CONSOLIDATION=1`. Optional:
//! `HSM_MEMORY_CONSOLIDATION_MAX_TASKS` (per company per run, default 3) and
//! `HSM_MEMORY_CONSOLIDATION_OWNER` (the `owner_persona` for created tasks;
//! unset leaves them unassigned for an operator to route).

use std::time::Duration;

use chrono::{DateTime, Utc};
use company_os_core::memory_consolidation::{
    group_key, scope_key, select_groups, CandidateGroup, MemoryNode, SelectionPolicy,
};
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::work_package_governance::redact_secret_text;

const WORKER_NAME: &str = "memory_consolidation";
const ACTOR: &str = "memory-consolidation-worker";
const TICK_INTERVAL: Duration = Duration::from_secs(3_600);
/// Latest memories considered per company per run.
const MAX_NODES: i64 = 5_000;
/// First run looks this far back for "new" material.
const FIRST_RUN_LOOKBACK_DAYS: i64 = 7;
const DEFAULT_MAX_TASKS: usize = 3;
const MAX_TASKS_CEILING: usize = 20;
/// Per-parent and total bounds on the text copied into a task.
const MAX_PARENT_CHARS: usize = 1_500;
const MAX_SPEC_CHARS: usize = 40_000;

fn max_tasks() -> usize {
    std::env::var("HSM_MEMORY_CONSOLIDATION_MAX_TASKS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_TASKS)
        .clamp(1, MAX_TASKS_CEILING)
}

fn task_owner() -> Option<String> {
    std::env::var("HSM_MEMORY_CONSOLIDATION_OWNER")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn start(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !super::env_flags::env_truthy("HSM_MEMORY_CONSOLIDATION", false) {
        tracing::info!(
            target: "hsm.memory_consolidation",
            "memory consolidation worker off (set HSM_MEMORY_CONSOLIDATION=1 to enable)"
        );
        return None;
    }
    super::worker_supervisor::configure_supervision(
        WORKER_NAME,
        super::worker_supervisor::SupervisionPolicy::periodic(TICK_INTERVAL),
    );
    Some(super::worker_supervisor::spawn_supervised_loop(
        WORKER_NAME,
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match consolidation_tick(&pool).await {
                        Ok(()) => super::worker_supervisor::heartbeat(WORKER_NAME),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                WORKER_NAME,
                                "memory_consolidation_tick_failed",
                            );
                            tracing::warn!(
                                target: "hsm.memory_consolidation",
                                "memory consolidation tick failed: {error}"
                            );
                        }
                    }
                    super::worker_supervisor::wait_for_work(WORKER_NAME, TICK_INTERVAL).await;
                }
            }
        },
    ))
}

/// One pass over every company whose daily run is due.
pub(crate) async fn consolidation_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    let companies: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companies ORDER BY id")
        .fetch_all(pool)
        .await?;
    let mut first_error = None;
    for company_id in companies {
        if let Err(error) = run_company(pool, company_id).await {
            tracing::warn!(
                target: "hsm.memory_consolidation",
                %company_id,
                "memory consolidation run failed: {error}"
            );
            let _ = record_run_error(pool, company_id, &error.to_string()).await;
            if first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

async fn record_run_error(pool: &PgPool, company_id: Uuid, error: &str) -> Result<(), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    sqlx::query(
        "UPDATE company_memory_consolidation_state SET last_error = $2, updated_at = now() WHERE company_id = $1",
    )
    .bind(company_id)
    .bind(error.chars().take(2_000).collect::<String>())
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

#[derive(sqlx::FromRow)]
struct MemoryRow {
    id: Uuid,
    scope: String,
    company_agent_id: Option<Uuid>,
    project_id: Option<Uuid>,
    entity_type: Option<String>,
    entity_id: Option<String>,
    context_key: Option<String>,
    created_at: DateTime<Utc>,
    is_consolidation: bool,
}

/// Claim the company's daily run, select groups, and record each new group
/// with its task, all in one tenant transaction.
async fn run_company(pool: &PgPool, company_id: Uuid) -> Result<usize, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    sqlx::query(
        "INSERT INTO company_memory_consolidation_state (company_id) VALUES ($1) ON CONFLICT (company_id) DO NOTHING",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
    let claimed: Option<Option<DateTime<Utc>>> = sqlx::query_scalar(
        r#"SELECT last_run_at FROM company_memory_consolidation_state
           WHERE company_id = $1 AND next_run_at <= now()
           FOR UPDATE SKIP LOCKED"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(last_run_at) = claimed else {
        return Ok(0);
    };
    let since =
        last_run_at.unwrap_or_else(|| Utc::now() - chrono::Duration::days(FIRST_RUN_LOOKBACK_DAYS));

    let rows: Vec<MemoryRow> = sqlx::query_as(
        r#"SELECT m.id, m.scope, m.company_agent_id, m.project_id, m.entity_type, m.entity_id,
                  m.context_key, m.created_at,
                  (m.source = 'memory_consolidation'
                   OR EXISTS (SELECT 1 FROM memory_edges e
                              WHERE e.from_memory_id = m.id AND e.relation_type = 'derives'))
                      AS is_consolidation
           FROM company_memory_entries m
           WHERE m.company_id = $1 AND m.is_latest
           ORDER BY m.created_at DESC
           LIMIT $2"#,
    )
    .bind(company_id)
    .bind(MAX_NODES)
    .fetch_all(&mut *tx)
    .await?;
    let nodes: Vec<MemoryNode> = rows
        .iter()
        .map(|row| MemoryNode {
            id: row.id.to_string(),
            scope_key: scope_key(
                &row.scope,
                row.company_agent_id.map(|id| id.to_string()).as_deref(),
                row.project_id.map(|id| id.to_string()).as_deref(),
            ),
            group_key: group_key(
                row.entity_type.as_deref(),
                row.entity_id.as_deref(),
                row.context_key.as_deref(),
            ),
            created_at_unix: row.created_at.timestamp(),
            is_consolidation: row.is_consolidation,
        })
        .collect();
    let groups = select_groups(
        &nodes,
        since.timestamp(),
        SelectionPolicy {
            max_groups: max_tasks(),
        },
    );

    let mut created = 0;
    for group in &groups {
        let Some(first) = group
            .parent_ids
            .first()
            .and_then(|id| rows.iter().find(|row| row.id.to_string() == *id))
        else {
            continue;
        };
        if record_group_tx(&mut tx, company_id, group, first).await? {
            created += 1;
        }
    }
    sqlx::query(
        r#"UPDATE company_memory_consolidation_state
           SET last_run_at = now(), next_run_at = now() + interval '1 day',
               last_error = NULL, updated_at = now()
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if created > 0 {
        tracing::info!(
            target: "hsm.memory_consolidation",
            %company_id,
            created,
            "proposed memory consolidation tasks"
        );
    }
    Ok(created)
}

/// Record one group (idempotent on its parent set) and create its task.
/// Returns false when the group was already recorded.
async fn record_group_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    group: &CandidateGroup,
    exemplar: &MemoryRow,
) -> Result<bool, sqlx::Error> {
    let parent_ids: Vec<Uuid> = group
        .parent_ids
        .iter()
        .filter_map(|id| Uuid::parse_str(id).ok())
        .collect();
    let candidate_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_memory_consolidation_candidates
               (company_id, parent_set_hash, parent_ids, group_key, scope,
                company_agent_id, project_id)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           ON CONFLICT (company_id, parent_set_hash) DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&group.parent_set_hash)
    .bind(&parent_ids)
    .bind(&group.group_key)
    .bind(&exemplar.scope)
    .bind(exemplar.company_agent_id)
    .bind(exemplar.project_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(candidate_id) = candidate_id else {
        return Ok(false);
    };

    let parents: Vec<(Uuid, String, String)> = sqlx::query_as(
        r#"SELECT id, title, body FROM company_memory_entries
           WHERE company_id = $1 AND id = ANY($2::uuid[])
           ORDER BY created_at, id"#,
    )
    .bind(company_id)
    .bind(&parent_ids)
    .fetch_all(&mut **tx)
    .await?;
    let specification = task_specification(candidate_id, group, &parents);
    let title = format!(
        "Consolidate {} memories: {}",
        parent_ids.len(),
        group.group_key.chars().take(120).collect::<String>()
    );
    let display_number = super::next_task_display_number_tx(tx, company_id).await?;
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks (company_id, primary_goal_id, project_id, goal_ancestry, title,
              specification, workspace_attachment_paths, capability_refs,
              owner_persona, checked_out_by, parent_task_id, spawned_by_rule_id,
              blocked_by_task_id, due_at, display_number, priority)
           VALUES ($1, NULL, NULL, '[]'::jsonb, $2, $3, '[]'::jsonb, $4::jsonb, $5,
                   NULL, NULL, NULL, NULL, NULL, $6, 0)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(redact_secret_text(&title))
    .bind(redact_secret_text(&specification))
    .bind(json!([{ "kind": "tool", "ref": "company_memory_consolidate" }]))
    .bind(task_owner())
    .bind(display_number)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE company_memory_consolidation_candidates SET task_id = $3, updated_at = now() WHERE company_id = $1 AND id = $2",
    )
    .bind(company_id)
    .bind(candidate_id)
    .bind(task_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'memory_consolidation_proposed', 'memory_consolidation_candidate',
                   $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(ACTOR)
    .bind(candidate_id.to_string())
    .bind(sqlx::types::Json(json!({
        "task_id": task_id,
        "group_key": group.group_key,
        "parent_ids": parent_ids,
        "parent_set_hash": group.parent_set_hash,
        "new_members": group.new_members,
    })))
    .execute(&mut **tx)
    .await?;
    Ok(true)
}

fn task_specification(
    candidate_id: Uuid,
    group: &CandidateGroup,
    parents: &[(Uuid, String, String)],
) -> String {
    let mut spec = format!(
        "Consolidate these {count} related company memories ({key}) into ONE memory.\n\n\
         Rules:\n\
         - Keep every distinct fact. Do not add facts that are not in the memories below.\n\
         - When memories disagree, keep both statements and say which is newer; do not pick one.\n\
         - Keep names, dates, amounts and identifiers exactly as written.\n\
         - Write a short title and a body of plain sentences.\n\n\
         When the draft is ready, call `company_memory_consolidate` with \
         `candidate_id` = `{candidate_id}`, your `title` and `body`. \
         The draft goes to human review; it is not live until approved.\n\n\
         ## Memories (oldest first)\n",
        count = parents.len(),
        key = group.group_key,
    );
    for (id, title, body) in parents {
        let body: String = body.chars().take(MAX_PARENT_CHARS).collect();
        let entry = format!("\n### {title}\nmemory_id: {id}\n{body}\n");
        if spec.chars().count() + entry.chars().count() > MAX_SPEC_CHARS {
            spec.push_str(
                "\n(Remaining memories omitted for length; consolidate what is shown.)\n",
            );
            break;
        }
        spec.push_str(&entry);
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn seed_memory(pool: &PgPool, company_id: Uuid, title: &str, context_key: &str) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries
                   (company_id, scope, title, body, tags, source, context_key)
               VALUES ($1, 'shared', $2, $3, ARRAY['ops']::text[], 'agent', $4)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(title)
        .bind(format!("{title} body"))
        .bind(context_key)
        .fetch_one(pool)
        .await
        .expect("memory")
    }

    async fn count(pool: &PgPool, sql: &str, company_id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(company_id)
            .fetch_one(pool)
            .await
            .expect("count")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn run_records_each_group_once_with_one_task(pool: PgPool) {
        let company_id = seed_company(&pool, "consolidation-run").await;
        seed_memory(&pool, company_id, "Billing owner is Dana", "billing").await;
        seed_memory(&pool, company_id, "Invoices go out on the 1st", "billing").await;
        seed_memory(&pool, company_id, "Lonely fact", "hiring").await;

        let created = run_company(&pool, company_id).await.expect("run");
        assert_eq!(created, 1, "only the billing group has two members");
        assert_eq!(
            count(&pool, "SELECT count(*) FROM company_memory_consolidation_candidates WHERE company_id = $1", company_id).await,
            1
        );
        let spec: String = sqlx::query_scalar(
            "SELECT t.specification FROM tasks t JOIN company_memory_consolidation_candidates c ON c.task_id = t.id WHERE c.company_id = $1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("task");
        assert!(
            spec.contains("Billing owner is Dana") && spec.contains("company_memory_consolidate")
        );

        // Not due again today.
        assert_eq!(run_company(&pool, company_id).await.expect("second run"), 0);
        // Due again with nothing new: the same parent set is not proposed twice.
        sqlx::query("UPDATE company_memory_consolidation_state SET next_run_at = now() - interval '1 minute', last_run_at = now() - interval '30 days' WHERE company_id = $1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("make due");
        assert_eq!(run_company(&pool, company_id).await.expect("third run"), 0);
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM tasks WHERE company_id = $1",
                company_id
            )
            .await,
            1
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn quarantined_consolidation_regains_lineage_on_approval(pool: PgPool) {
        use crate::company_os::memory_arbitrator::{
            consolidate_memory, restore_consolidation_lineage_tx, ConsolidationWriteRequest,
            MemoryWriteAdmission, MemoryWriteProvenance, MemoryWriteRequest,
        };
        let company_id = seed_company(&pool, "consolidation-lineage").await;
        let m1 = seed_memory(&pool, company_id, "Billing owner is Dana", "billing").await;
        let m2 = seed_memory(&pool, company_id, "Invoices go out on the 1st", "billing").await;
        let request = ConsolidationWriteRequest {
            memory: MemoryWriteRequest {
                admission: MemoryWriteAdmission::RequireReview,
                company_id,
                scope: "shared".into(),
                company_agent_id: None,
                project_id: None,
                title: "Billing".into(),
                body: "Dana owns billing. Invoices go out on the 1st.".into(),
                tags: vec!["memory:consolidation".into()],
                source: "memory_consolidation".into(),
                kind: Some("general".into()),
                context_key: Some("billing".into()),
                artifact_type: Some("general".into()),
                summary_l0: None,
                summary_l1: None,
                source_type: Some("system".into()),
                source_uri: Some("company-os://memory/consolidation-candidates/test".into()),
                entity_type: None,
                entity_id: None,
                provenance: MemoryWriteProvenance {
                    written_by: Some("agent:steward".into()),
                    writer_model: None,
                    policy_version: Some("test-policy-v1".into()),
                    run_id: None,
                },
                is_latest: None,
                ingest: None,
                supersession: None,
            },
            parent_memory_ids: vec![m1, m2],
            method: "agent-draft-reviewed-v1".into(),
        };
        let error = consolidate_memory(&pool, request)
            .await
            .expect_err("a reviewed draft is quarantined, not stored");
        let message = error.to_string();
        let candidate_id = message
            .split("memory admission quarantine candidate ")
            .nth(1)
            .and_then(|rest| rest.split(':').next())
            .and_then(|id| Uuid::parse_str(id.trim()).ok())
            .unwrap_or_else(|| panic!("not a quarantine: {message}"));

        // Approval inserts the held content; lineage comes from the receipt.
        let approved = seed_memory(&pool, company_id, "Billing", "billing").await;
        let mut tx = pool.begin().await.expect("tx");
        let written = restore_consolidation_lineage_tx(&mut tx, company_id, candidate_id, approved)
            .await
            .expect("restore");
        tx.commit().await.expect("commit");
        assert_eq!(written, 2, "one derives edge per parent");
        let edges: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM memory_edges WHERE from_memory_id = $1 AND relation_type = 'derives'",
        )
        .bind(approved)
        .fetch_one(&pool)
        .await
        .expect("edges");
        assert_eq!(edges, 2);

        // A candidate that was not a consolidation restores nothing.
        let mut tx = pool.begin().await.expect("tx");
        assert_eq!(
            restore_consolidation_lineage_tx(&mut tx, company_id, Uuid::new_v4(), approved)
                .await
                .expect("restore"),
            0
        );
    }

    #[test]
    fn specification_bounds_parent_text() {
        let group = CandidateGroup {
            scope_key: "shared|agent:-|project:-".into(),
            group_key: "context:billing".into(),
            parent_ids: vec!["a".into(), "b".into()],
            parent_set_hash: "sha256:x".into(),
            new_members: 1,
        };
        let long = "x".repeat(5_000);
        let parents: Vec<(Uuid, String, String)> = (0..40)
            .map(|i| (Uuid::nil(), format!("Fact {i}"), long.clone()))
            .collect();
        let spec = task_specification(Uuid::nil(), &group, &parents);
        assert!(spec.chars().count() <= MAX_SPEC_CHARS + 200);
        assert!(spec.contains("omitted for length"));
        assert!(!spec.contains(&"x".repeat(MAX_PARENT_CHARS + 1)));
    }
}
