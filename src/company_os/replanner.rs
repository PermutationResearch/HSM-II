//! Replanner — the ATG feedback loop, approval-gated.
//!
//! Watches the task graph for atoms whose latest agent run failed and turns
//! each failure into a *recovery proposal*: a `requires_human = true` child
//! task carrying the failure evidence and the graph-surgery options (retry,
//! re-decompose, cancel downstream). Proposals land in the Approvals inbox —
//! the replanner never mutates the graph silently. Downstream atoms stay
//! blocked naturally because their dependency edges point at the failed task.
//!
//! Fail-soft loop in the daemon-scheduler mold: one tokio task, per-row errors
//! logged and skipped, `HSM_REPLANNER=0` disables. One proposal per failed
//! task (deduped on an open child proposal), one governance receipt per
//! proposal.

use serde_json::json;
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use super::http_tasks::next_task_display_number_tx;

const RECEIPT_REPLAN_PROPOSAL: &str = "authored_replan_proposal";
const RECEIPT_REPLAN_RETRY_APPLIED: &str = "authored_replan_retry_applied";
const RECEIPT_REPLAN_REDECOMPOSE_APPLIED: &str = "authored_replan_redecompose_applied";
const RECEIPT_REPLAN_CANCEL_DOWNSTREAM_APPLIED: &str = "authored_replan_cancel_downstream_applied";
const REDECOMPOSE_REPLACEMENT_MARKER: &str = "redecompose_replacement";
const PROPOSAL_MARKER: &str = "replan_proposal";
const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);

fn replanner_enabled() -> bool {
    std::env::var("HSM_REPLANNER")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
}

pub fn start_replanner(pool: PgPool) {
    if !replanner_enabled() {
        tracing::info!(target: "hsm_replanner", "replanner disabled via HSM_REPLANNER=0");
        return;
    }
    tokio::spawn(async move {
        loop {
            if let Err(e) = replanner_tick(&pool).await {
                tracing::warn!(target: "hsm_replanner", "replanner tick failed: {e}");
            }
            tokio::time::sleep(TICK_INTERVAL).await;
        }
    });
}

#[derive(sqlx::FromRow)]
struct FailedTaskRow {
    task_id: Uuid,
    company_id: Uuid,
    title: String,
    failure_summary: Option<String>,
    dependents: i64,
}

/// One pass: propose recovery for every task whose newest agent run failed and
/// that has no open recovery proposal yet.
pub async fn replanner_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    apply_approved_recoveries(pool).await?;

    let failed = sqlx::query_as::<_, FailedTaskRow>(
        r#"SELECT t.id AS task_id, t.company_id, t.title,
                  lr.summary AS failure_summary,
                  (SELECT count(*) FROM task_dependencies d WHERE d.depends_on_task_id = t.id) AS dependents
           FROM tasks t
           JOIN LATERAL (
               SELECT ar.status, ar.summary
               FROM agent_runs ar
               WHERE ar.task_id = t.id
               ORDER BY ar.started_at DESC
               LIMIT 1
           ) lr ON TRUE
           WHERE t.state IN ('open', 'in_progress')
             AND lr.status = 'error'
             -- give retries/manual recovery a beat before proposing
             AND t.updated_at < now() - interval '2 minutes'
             -- one open proposal per failed task
             AND NOT EXISTS (
                 SELECT 1 FROM tasks p
                 WHERE p.parent_task_id = t.id
                   AND p.state NOT IN ('done', 'closed', 'cancelled')
                   AND p.capability_refs @> jsonb_build_array(jsonb_build_object('kind', 'replanner', 'ref', $1::text))
             )
           ORDER BY t.updated_at ASC
           LIMIT 20"#,
    )
    .bind(PROPOSAL_MARKER)
    .fetch_all(pool)
    .await?;

    for row in failed {
        if let Err(e) = propose_recovery(pool, &row).await {
            tracing::warn!(
                target: "hsm_replanner",
                task_id = %row.task_id,
                error = %e,
                "recovery proposal failed; skipping"
            );
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryAction {
    Retry,
    Redecompose,
    CancelDownstream,
}

impl RecoveryAction {
    fn from_status_reason(reason: Option<&str>) -> Option<Self> {
        let normalized = reason.unwrap_or("policy:auto").trim().to_ascii_lowercase();
        if normalized.contains("cancel downstream")
            || normalized.contains("cancel_downstream")
            || normalized.contains("cancel-downstream")
        {
            Some(Self::CancelDownstream)
        } else if normalized.contains("re-decompose")
            || normalized.contains("redecompose")
            || normalized.contains("re_decompose")
        {
            Some(Self::Redecompose)
        } else if normalized == "policy:auto" || normalized.contains("retry") {
            Some(Self::Retry)
        } else {
            None
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::Redecompose => "redecompose",
            Self::CancelDownstream => "cancel_downstream",
        }
    }
}

/// Consume proposals approved through the normal task decision endpoint.
/// `decision_mode=auto` transitions the proposal to `in_progress` and clears
/// `requires_human`. No note means retry; the explicit notes `re-decompose`
/// and `cancel downstream` select the two graph-surgery paths.
async fn apply_approved_recoveries(pool: &PgPool) -> Result<(), sqlx::Error> {
    let proposals = sqlx::query_as::<_, (Uuid, Option<String>)>(
        r#"SELECT p.id, p.status_reason
           FROM tasks p
           WHERE p.state = 'in_progress'
             AND p.requires_human = false
             AND p.parent_task_id IS NOT NULL
             AND p.capability_refs @> jsonb_build_array(
                   jsonb_build_object('kind', 'replanner', 'ref', $1::text))
           ORDER BY p.updated_at ASC
           LIMIT 20"#,
    )
    .bind(PROPOSAL_MARKER)
    .fetch_all(pool)
    .await?;

    for (proposal_id, status_reason) in proposals {
        let Some(action) = RecoveryAction::from_status_reason(status_reason.as_deref()) else {
            tracing::warn!(
                target: "hsm_replanner",
                proposal_task_id = %proposal_id,
                status_reason = ?status_reason,
                "approved recovery note did not name a supported action"
            );
            continue;
        };
        let mut tx = pool.begin().await?;
        // Lock the proposal task first. A competing tick waits and then sees
        // zero rows, while linked proposals must pass the same exact external
        // close settlement boundary as every other terminal writer.
        let claimed = sqlx::query_as::<_, (Uuid, Uuid)>(
            r#"SELECT company_id,parent_task_id
               FROM tasks
               WHERE id=$1 AND state='in_progress' AND requires_human=false
               FOR UPDATE"#,
        )
        .bind(proposal_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((company_id, failed_task_id)) = claimed else {
            tx.rollback().await?;
            continue;
        };
        let terminal = super::task_terminal_settlement::settle_task_terminal_tx(
            &mut tx,
            company_id,
            proposal_id,
            super::task_terminal_settlement::TerminalTaskState::Done,
            None,
        )
        .await?;
        if let Err(refusal) = terminal {
            tracing::warn!(
                target: "hsm_replanner",
                %proposal_id,
                reason = refusal.code(),
                "approved recovery remains nonterminal until close settlement"
            );
            tx.rollback().await?;
            continue;
        }
        sqlx::query(
            r#"UPDATE tasks
               SET requires_human=false,status_reason=$2,updated_at=now()
               WHERE id=$1"#,
        )
        .bind(proposal_id)
        .bind(format!("replanner:approved_{}_applied", action.slug()))
        .execute(&mut *tx)
        .await?;

        match action {
            RecoveryAction::Retry => {
                apply_retry_tx(&mut tx, company_id, proposal_id, failed_task_id).await?;
            }
            RecoveryAction::Redecompose => {
                apply_redecompose_tx(&mut tx, company_id, proposal_id, failed_task_id).await?;
            }
            RecoveryAction::CancelDownstream => {
                apply_cancel_downstream_tx(&mut tx, company_id, proposal_id, failed_task_id)
                    .await?;
            }
        }
        tx.commit().await?;
    }
    Ok(())
}

async fn insert_applied_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    failed_task_id: Uuid,
    action: &str,
    payload: serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, 'replanner', $2, 'task', $3, $4, 'system')"#,
    )
    .bind(company_id)
    .bind(action)
    .bind(failed_task_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn apply_retry_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE tasks
           SET state='open', checked_out_by=NULL, checked_out_until=NULL,
               status_reason='replanner:approved_retry', updated_at=now()
           WHERE id=$1 AND company_id=$2"#,
    )
    .bind(failed_task_id)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    insert_applied_receipt_tx(
        tx,
        company_id,
        failed_task_id,
        RECEIPT_REPLAN_RETRY_APPLIED,
        json!({
            "proposal_task_id": proposal_id,
            "failed_task_id": failed_task_id,
            "recovery": "retry",
        }),
    )
    .await
}

async fn apply_redecompose_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
) -> Result<(), sqlx::Error> {
    let failed = sqlx::query(
        r#"SELECT title, owner_persona, priority, primary_goal_id, parent_task_id,
                  blocked_by_task_id
           FROM tasks
           WHERE id=$1 AND company_id=$2
           FOR UPDATE"#,
    )
    .bind(failed_task_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    let title = failed.get::<String, _>("title");
    let owner = failed
        .get::<Option<String>, _>("owner_persona")
        .filter(|owner| !owner.trim().is_empty())
        .unwrap_or_else(|| "planner".to_string());
    let priority = failed.get::<i32, _>("priority");
    let primary_goal_id = failed.get::<Option<Uuid>, _>("primary_goal_id");
    let parent_task_id = failed.get::<Option<Uuid>, _>("parent_task_id");
    let blocked_by_task_id = failed.get::<Option<Uuid>, _>("blocked_by_task_id");
    let display_number = next_task_display_number_tx(tx, company_id).await?;
    let replacement_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks
           (company_id, title, specification, state, owner_persona, priority,
            display_number, primary_goal_id, parent_task_id, blocked_by_task_id,
            capability_refs)
           VALUES ($1,$2,$3,'open',$4,$5,$6,$7,$8,$9,$10)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(format!("Re-decompose: {title}"))
    .bind(format!(
        "Replace failed task `{failed_task_id}` with a validated atomic plan. Use company_plan_materialize to persist replacement atoms and dependency edges before marking this planning task done."
    ))
    .bind(owner)
    .bind(priority)
    .bind(display_number)
    .bind(primary_goal_id)
    .bind(parent_task_id)
    .bind(blocked_by_task_id)
    .bind(SqlxJson(json!([
        { "kind": "replanner", "ref": REDECOMPOSE_REPLACEMENT_MARKER },
        { "kind": "replaces_task", "ref": failed_task_id.to_string() }
    ])))
    .fetch_one(&mut **tx)
    .await?;

    let copied_prerequisites = sqlx::query(
        r#"INSERT INTO task_dependencies
           (company_id, task_id, depends_on_task_id, created_by)
           SELECT company_id, $2, depends_on_task_id, 'replanner'
           FROM task_dependencies
           WHERE company_id=$1 AND task_id=$3
           ON CONFLICT (task_id, depends_on_task_id) DO NOTHING"#,
    )
    .bind(company_id)
    .bind(replacement_id)
    .bind(failed_task_id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    let rewired_dependents = sqlx::query(
        r#"UPDATE task_dependencies
           SET depends_on_task_id=$3, created_by='replanner'
           WHERE company_id=$1 AND depends_on_task_id=$2"#,
    )
    .bind(company_id)
    .bind(failed_task_id)
    .bind(replacement_id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    sqlx::query(
        "UPDATE tasks SET blocked_by_task_id=$3 WHERE company_id=$1 AND blocked_by_task_id=$2",
    )
    .bind(company_id)
    .bind(failed_task_id)
    .bind(replacement_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM task_dependencies WHERE company_id=$1 AND task_id=$2")
        .bind(company_id)
        .bind(failed_task_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        r#"UPDATE tasks
           SET state='cancelled', checked_out_by=NULL, checked_out_until=NULL,
               status_reason='replanner:replaced_by_redecomposition', updated_at=now()
           WHERE id=$1 AND company_id=$2"#,
    )
    .bind(failed_task_id)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    insert_applied_receipt_tx(
        tx,
        company_id,
        failed_task_id,
        RECEIPT_REPLAN_REDECOMPOSE_APPLIED,
        json!({
            "proposal_task_id": proposal_id,
            "failed_task_id": failed_task_id,
            "replacement_task_id": replacement_id,
            "copied_prerequisites": copied_prerequisites,
            "rewired_dependents": rewired_dependents,
            "recovery": "re-decompose",
        }),
    )
    .await
}

async fn apply_cancel_downstream_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
) -> Result<(), sqlx::Error> {
    let cancelled_ids = sqlx::query_scalar::<_, Vec<Uuid>>(
        r#"WITH RECURSIVE branch(id) AS (
               SELECT $1::uuid
               UNION
               SELECT child.id
               FROM branch parent
               JOIN tasks child
                 ON child.company_id=$2
                AND (
                    child.blocked_by_task_id=parent.id
                    OR EXISTS (
                        SELECT 1 FROM task_dependencies d
                        WHERE d.company_id=$2
                          AND d.task_id=child.id
                          AND d.depends_on_task_id=parent.id
                    )
                )
           ), cancelled AS (
               UPDATE tasks
               SET state='cancelled', checked_out_by=NULL, checked_out_until=NULL,
                   status_reason='replanner:approved_cancel_downstream', updated_at=now()
               WHERE company_id=$2
                 AND id IN (SELECT id FROM branch)
                 AND state NOT IN ('done','closed','cancelled')
               RETURNING id
           )
           SELECT COALESCE(array_agg(id), ARRAY[]::uuid[]) FROM cancelled"#,
    )
    .bind(failed_task_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    insert_applied_receipt_tx(
        tx,
        company_id,
        failed_task_id,
        RECEIPT_REPLAN_CANCEL_DOWNSTREAM_APPLIED,
        json!({
            "proposal_task_id": proposal_id,
            "failed_task_id": failed_task_id,
            "cancelled_task_ids": cancelled_ids,
            "cancelled_count": cancelled_ids.len(),
            "recovery": "cancel downstream",
        }),
    )
    .await
}

async fn propose_recovery(pool: &PgPool, failed: &FailedTaskRow) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    // Serialize proposal creation per failed atom. The outer NOT EXISTS is an
    // efficient scan filter, but only this in-transaction recheck closes the
    // concurrent-tick race.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(failed.task_id.to_string())
        .execute(&mut *tx)
        .await?;
    let already_open: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM tasks p
               WHERE p.parent_task_id=$1
                 AND p.state NOT IN ('done','closed','cancelled')
                 AND p.capability_refs @> jsonb_build_array(
                       jsonb_build_object('kind','replanner','ref',$2::text))
           )"#,
    )
    .bind(failed.task_id)
    .bind(PROPOSAL_MARKER)
    .fetch_one(&mut *tx)
    .await?;
    if already_open {
        tx.commit().await?;
        return Ok(());
    }
    let display_number = next_task_display_number_tx(&mut tx, failed.company_id).await?;
    let failure = failed
        .failure_summary
        .as_deref()
        .map(|s| s.chars().take(600).collect::<String>())
        .unwrap_or_else(|| "agent run failed with no summary".to_string());
    let specification = format!(
        "The latest agent run for task \"{}\" failed.\n\nFailure evidence:\n{}\n\nDownstream tasks blocked on this atom: {}.\n\nChoose one recovery:\n1. Retry — reset the task to open (same owner) and let the dispatcher re-run it.\n2. Re-decompose — replace this atom with a new plan via company_plan_materialize and cancel this task.\n3. Cancel downstream — cancel this task and every dependent branch if the goal no longer needs it.\n\nApproving this proposal means executing option 1 unless the approval note says otherwise.",
        failed.title, failure, failed.dependents,
    );
    let proposal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks
           (company_id, title, specification, state, priority, display_number,
            parent_task_id, requires_human, capability_refs)
           VALUES ($1, $2, $3, 'open', 3, $4, $5, true, $6)
           RETURNING id"#,
    )
    .bind(failed.company_id)
    .bind(format!(
        "Recovery: {}",
        failed.title.chars().take(120).collect::<String>()
    ))
    .bind(&specification)
    .bind(display_number)
    .bind(failed.task_id)
    .bind(SqlxJson(
        json!([{ "kind": "replanner", "ref": PROPOSAL_MARKER }]),
    ))
    .fetch_one(&mut *tx)
    .await?;
    // Trusted internal writer → origin='system' (table defaults to 'external').
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, 'replanner', $2, 'task', $3, $4, 'system')"#,
    )
    .bind(failed.company_id)
    .bind(RECEIPT_REPLAN_PROPOSAL)
    .bind(failed.task_id.to_string())
    .bind(SqlxJson(json!({
        "proposal_task_id": proposal_id,
        "failed_task_id": failed.task_id,
        "dependents_blocked": failed.dependents,
        "policy": "graph surgery is proposed to the approvals inbox, never applied silently",
    })))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(
        target: "hsm_replanner",
        failed_task_id = %failed.task_id,
        proposal_task_id = %proposal_id,
        company_id = %failed.company_id,
        "recovery proposal filed to approvals inbox"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    async fn failed_run_yields_exactly_one_approval_gated_proposal(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('replanner', 'Replanner') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, state, display_number, updated_at)
               VALUES ($1, 'Ship the launch memo', 'in_progress', 1, now() - interval '10 minutes')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed task");
        sqlx::query(
            r#"INSERT INTO agent_runs (company_id, task_id, external_system, status, summary)
               VALUES ($1, $2, 'hsm_auto', 'error', 'worker crashed: provider timeout')"#,
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed failed run");

        replanner_tick(&pool).await.expect("tick");

        let (proposals, requires_human): (i64, bool) = sqlx::query_as(
            r#"SELECT count(*), bool_and(requires_human)
               FROM tasks WHERE company_id = $1 AND parent_task_id = $2"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("proposal row");
        assert_eq!(proposals, 1, "one failure yields one proposal");
        assert!(requires_human, "graph surgery must wait on a human");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND origin='system'",
        )
        .bind(company_id)
        .bind(RECEIPT_REPLAN_PROPOSAL)
        .fetch_one(&pool)
        .await
        .expect("receipt");
        assert_eq!(receipts, 1);

        // Idempotent: while the proposal is open, another tick adds nothing.
        replanner_tick(&pool).await.expect("second tick");
        let proposals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE company_id = $1 AND parent_task_id = $2",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("proposal count");
        assert_eq!(proposals, 1, "open proposal suppresses duplicates");
    }

    async fn seed_failed_task(pool: &sqlx::PgPool, slug: &str) -> FailedTaskRow {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, state, display_number, updated_at,
                                  checked_out_by, checked_out_until)
               VALUES ($1, 'Retry me', 'in_progress', 1, now() - interval '10 minutes',
                       'failed-worker', now() + interval '1 hour') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        sqlx::query(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,summary) VALUES($1,$2,'hsm_auto','error','boom')",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(pool)
        .await
        .expect("seed run");
        FailedTaskRow {
            task_id,
            company_id,
            title: "Retry me".to_string(),
            failure_summary: Some("boom".to_string()),
            dependents: 0,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_proposal_creation_is_deduplicated(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-concurrent").await;
        let (left, right) = tokio::join!(
            propose_recovery(&pool, &failed),
            propose_recovery(&pool, &failed)
        );
        left.expect("left proposal attempt");
        right.expect("right proposal attempt");

        let proposals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE company_id=$1 AND parent_task_id=$2",
        )
        .bind(failed.company_id)
        .bind(failed.task_id)
        .fetch_one(&pool)
        .await
        .expect("count proposals");
        assert_eq!(proposals, 1, "concurrent ticks must create one proposal");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn approved_recovery_proposal_executes_retry(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-approved-retry").await;
        propose_recovery(&pool, &failed).await.expect("propose");
        let proposal_id: Uuid = sqlx::query_scalar(
            "UPDATE tasks SET state='in_progress', requires_human=false, status_reason='policy:auto:retry' WHERE parent_task_id=$1 RETURNING id",
        )
        .bind(failed.task_id)
        .fetch_one(&pool)
        .await
        .expect("approve proposal");

        replanner_tick(&pool)
            .await
            .expect("apply approved recovery");

        let (state, checked_out_by): (String, Option<String>) =
            sqlx::query_as("SELECT state, checked_out_by FROM tasks WHERE id=$1")
                .bind(failed.task_id)
                .fetch_one(&pool)
                .await
                .expect("failed task");
        assert_eq!(state, "open");
        assert_eq!(checked_out_by, None);
        let proposal_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(proposal_id)
            .fetch_one(&pool)
            .await
            .expect("proposal state");
        assert_eq!(proposal_state, "done");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3 AND origin='system'",
        )
        .bind(failed.company_id)
        .bind(RECEIPT_REPLAN_RETRY_APPLIED)
        .bind(failed.task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("retry receipt");
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn approved_redecompose_replaces_atom_and_rewires_graph(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-approved-redecompose").await;
        let prerequisite_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Prerequisite','done',2) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed prerequisite");
        let dependent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Dependent','open',3) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed dependent");
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test'),($1,$4,$2,'test')",
        )
        .bind(failed.company_id)
        .bind(failed.task_id)
        .bind(prerequisite_id)
        .bind(dependent_id)
        .execute(&pool)
        .await
        .expect("seed graph");
        propose_recovery(&pool, &failed).await.expect("propose");
        sqlx::query(
            "UPDATE tasks SET state='in_progress', requires_human=false, status_reason='policy:auto:re-decompose' WHERE parent_task_id=$1",
        )
        .bind(failed.task_id)
        .execute(&pool)
        .await
        .expect("approve re-decompose");

        replanner_tick(&pool).await.expect("apply re-decompose");

        let failed_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(failed.task_id)
            .fetch_one(&pool)
            .await
            .expect("failed state");
        assert_eq!(failed_state, "cancelled");
        let replacement_id: Uuid = sqlx::query_scalar(
            r#"SELECT id FROM tasks
               WHERE company_id=$1
                 AND capability_refs @> '[{"kind":"replanner","ref":"redecompose_replacement"}]'::jsonb"#,
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("replacement planning task");
        let edges: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT task_id, depends_on_task_id FROM task_dependencies WHERE company_id=$1 ORDER BY task_id, depends_on_task_id",
        )
        .bind(failed.company_id)
        .fetch_all(&pool)
        .await
        .expect("rewired edges");
        assert!(edges.contains(&(replacement_id, prerequisite_id)));
        assert!(edges.contains(&(dependent_id, replacement_id)));
        assert!(!edges
            .iter()
            .any(|edge| edge.0 == failed.task_id || edge.1 == failed.task_id));
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_replan_redecompose_applied' AND origin='system'",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("receipt");
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn approved_cancel_downstream_cancels_transitive_branch_only(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-approved-cancel-downstream").await;
        let child_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Child','open',2) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed child");
        let grandchild_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Grandchild','open',3) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed grandchild");
        let unrelated_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Unrelated','open',4) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed unrelated");
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test'),($1,$4,$2,'test')",
        )
        .bind(failed.company_id)
        .bind(child_id)
        .bind(failed.task_id)
        .bind(grandchild_id)
        .execute(&pool)
        .await
        .expect("seed branch");
        propose_recovery(&pool, &failed).await.expect("propose");
        sqlx::query(
            "UPDATE tasks SET state='in_progress', requires_human=false, status_reason='policy:auto:cancel downstream' WHERE parent_task_id=$1",
        )
        .bind(failed.task_id)
        .execute(&pool)
        .await
        .expect("approve cancellation");

        replanner_tick(&pool).await.expect("apply cancellation");

        let states: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT id,state FROM tasks WHERE id=ANY($1) ORDER BY id")
                .bind(vec![failed.task_id, child_id, grandchild_id, unrelated_id])
                .fetch_all(&pool)
                .await
                .expect("branch states");
        for id in [failed.task_id, child_id, grandchild_id] {
            assert_eq!(
                states
                    .iter()
                    .find(|row| row.0 == id)
                    .map(|row| row.1.as_str()),
                Some("cancelled")
            );
        }
        assert_eq!(
            states
                .iter()
                .find(|row| row.0 == unrelated_id)
                .map(|row| row.1.as_str()),
            Some("open")
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_replan_cancel_downstream_applied' AND origin='system'",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("receipt");
        assert_eq!(receipts, 1);
    }
}
