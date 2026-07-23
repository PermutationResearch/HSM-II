//! Run fork ledger (bead `hsm-run-fork-branching-exw`, first slice).
//!
//! Forks a run at a decision point into competing branches and lets the
//! Gate/council machinery pick a winner. This module owns the durable
//! lineage and settlement invariants:
//!
//! - every branch gets its own workspace slug and budget scope, unique
//!   within the fork (the write-isolation and spend-attribution ground);
//! - gate selection is atomic and at-most-once: the winner is marked `won`,
//!   every other branch is ARCHIVED — never deleted — and the selection
//!   rationale is committed with a system-origin governance receipt in the
//!   same transaction;
//! - a second selection attempt fails closed.
//!
//! Branch EXECUTION composes above this ledger: worktree/CoW provisioning
//! (`cow_workspace`), spawning the child runs through the shared runtime
//! API, and assembling the evidence packs the Gate consumes. Nothing here
//! runs a branch; the ledger only makes forking auditable and settlement
//! exact.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

/// One branch to create at fork time.
#[derive(Clone, Debug)]
pub struct ForkBranchSpec {
    pub label: String,
    pub workspace_slug: String,
    pub budget_scope: String,
}

/// A created fork with its branch ids, in the order given.
#[derive(Clone, Debug)]
pub struct ForkOutcome {
    pub fork_id: Uuid,
    pub branch_ids: Vec<Uuid>,
}

/// Result of gate selection.
#[derive(Clone, Debug)]
pub struct SelectionOutcome {
    pub winner_branch_id: Uuid,
    pub archived_branch_ids: Vec<Uuid>,
}

/// Creates a fork of `parent_run_id` at `fork_point_sequence` with at least
/// two branches, atomically with its authoring receipt.
///
/// # Errors
///
/// Fewer than two branches, duplicate labels/workspaces/budget scopes,
/// an unknown parent run, or database failures.
pub async fn fork_run(
    pool: &PgPool,
    company_id: Uuid,
    parent_run_id: Uuid,
    fork_point_sequence: i64,
    created_by: &str,
    branches: &[ForkBranchSpec],
) -> Result<ForkOutcome, String> {
    if branches.len() < 2 {
        return Err("a fork requires at least two branches".to_owned());
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("fork transaction failed: {error}"))?;
    let fork_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO company_os_run_forks
             (company_id, parent_run_id, fork_point_sequence, created_by)
         VALUES ($1, $2, $3, $4)
         RETURNING id",
    )
    .bind(company_id)
    .bind(parent_run_id)
    .bind(fork_point_sequence)
    .bind(created_by)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("fork creation refused: {error}"))?;

    let mut branch_ids = Vec::with_capacity(branches.len());
    for branch in branches {
        let branch_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_os_run_fork_branches
                 (company_id, fork_id, label, workspace_slug, budget_scope)
             VALUES ($1, $2, $3, $4, $5)
             RETURNING id",
        )
        .bind(company_id)
        .bind(fork_id)
        .bind(&branch.label)
        .bind(&branch.workspace_slug)
        .bind(&branch.budget_scope)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| format!("fork branch `{}` refused: {error}", branch.label))?;
        branch_ids.push(branch_id);
    }

    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'run_fork_created', 'run_fork', $3, $4, 'info', 'system')",
    )
    .bind(company_id)
    .bind(created_by)
    .bind(fork_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.run_fork.v1",
        "parent_run_id": parent_run_id,
        "fork_point_sequence": fork_point_sequence,
        "branches": branches.iter().map(|branch| json!({
            "label": branch.label,
            "workspace_slug": branch.workspace_slug,
            "budget_scope": branch.budget_scope,
        })).collect::<Vec<_>>(),
    })))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("fork receipt failed: {error}"))?;

    tx.commit()
        .await
        .map_err(|error| format!("fork commit failed: {error}"))?;
    Ok(ForkOutcome {
        fork_id,
        branch_ids,
    })
}

/// Gate selection: marks `winner_branch_id` as `won`, archives every other
/// branch, and commits the rationale plus a system-origin receipt in one
/// transaction. At-most-once: a fork that already selected fails closed.
///
/// # Errors
///
/// An already-selected fork, a winner that does not belong to the fork, an
/// empty rationale, or database failures.
pub async fn select_winner(
    pool: &PgPool,
    company_id: Uuid,
    fork_id: Uuid,
    winner_branch_id: Uuid,
    selected_by: &str,
    rationale: &str,
) -> Result<SelectionOutcome, String> {
    let rationale = rationale.trim();
    if rationale.is_empty() {
        return Err("gate selection requires a non-empty rationale".to_owned());
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("selection transaction failed: {error}"))?;
    // Serialize on the fork row and enforce at-most-once selection.
    let existing_winner: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT winner_branch_id FROM company_os_run_forks
          WHERE company_id = $1 AND id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("fork lookup failed: {error}"))?;
    match existing_winner {
        None => return Err("unknown fork for this company".to_owned()),
        Some(Some(_)) => {
            return Err("this fork already selected a winner; selection is at-most-once".to_owned())
        }
        Some(None) => {}
    }
    let winner_rows = sqlx::query(
        "UPDATE company_os_run_fork_branches
            SET state = 'won', settled_at = now()
          WHERE company_id = $1 AND fork_id = $2 AND id = $3 AND state = 'executing'",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(winner_branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("winner settlement failed: {error}"))?
    .rows_affected();
    if winner_rows != 1 {
        return Err("the winner must be one of this fork's executing branches".to_owned());
    }
    let archived: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE company_os_run_fork_branches
            SET state = 'archived', settled_at = now()
          WHERE company_id = $1 AND fork_id = $2 AND id <> $3 AND state = 'executing'
          RETURNING id",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(winner_branch_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| format!("loser archival failed: {error}"))?;
    sqlx::query(
        "UPDATE company_os_run_forks
            SET winner_branch_id = $3, selection_rationale = $4, selected_at = now()
          WHERE company_id = $1 AND id = $2",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(winner_branch_id)
    .bind(rationale)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("selection record failed: {error}"))?;
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'run_fork_selected', 'run_fork', $3, $4, 'info', 'system')",
    )
    .bind(company_id)
    .bind(selected_by)
    .bind(fork_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.run_fork_selection.v1",
        "winner_branch_id": winner_branch_id,
        "archived_branch_ids": archived,
        "rationale": rationale,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("selection receipt failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("selection commit failed: {error}"))?;
    Ok(SelectionOutcome {
        winner_branch_id,
        archived_branch_ids: archived,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Fork Co', '/tmp/fork', '{}')
               RETURNING id"#,
        )
        .bind(format!("fork-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn run(pool: &PgPool, company_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO agent_runs (company_id, external_system) VALUES ($1, 'test')
             RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("run")
    }

    fn branches() -> Vec<ForkBranchSpec> {
        vec![
            ForkBranchSpec {
                label: "conservative".into(),
                workspace_slug: "ws-conservative".into(),
                budget_scope: "fork/conservative".into(),
            },
            ForkBranchSpec {
                label: "aggressive".into(),
                workspace_slug: "ws-aggressive".into(),
                budget_scope: "fork/aggressive".into(),
            },
        ]
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_fork_records_lineage_isolation_scopes_and_a_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let outcome = fork_run(&pool, company_id, parent, 41, "operator-1", &branches())
            .await
            .expect("fork");
        assert_eq!(outcome.branch_ids.len(), 2);

        let receipts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
              WHERE company_id = $1 AND action = 'run_fork_created' AND origin = 'system'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1);

        let scopes: Vec<(String, String)> = sqlx::query_as(
            "SELECT workspace_slug, budget_scope FROM company_os_run_fork_branches
              WHERE fork_id = $1 ORDER BY label",
        )
        .bind(outcome.fork_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(scopes.len(), 2);
        assert_ne!(scopes[0].0, scopes[1].0, "distinct workspaces");
        assert_ne!(scopes[0].1, scopes[1].1, "distinct budget scopes");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn branches_cannot_share_a_workspace_and_forks_need_two_branches(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let mut shared = branches();
        shared[1].workspace_slug = shared[0].workspace_slug.clone();
        let error = fork_run(&pool, company_id, parent, 1, "operator-1", &shared)
            .await
            .expect_err("shared workspace must be refused");
        assert!(error.contains("refused"), "{error}");
        // The refused fork left nothing behind (transactional).
        let forks: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM company_os_run_forks WHERE company_id = $1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(forks, 0);

        assert!(
            fork_run(&pool, company_id, parent, 1, "operator-1", &branches()[..1])
                .await
                .is_err(),
            "one branch is not a fork"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn gate_selection_archives_losers_with_rationale_and_is_at_most_once(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork = fork_run(&pool, company_id, parent, 7, "operator-1", &branches())
            .await
            .expect("fork");
        let winner = fork.branch_ids[0];
        let outcome = select_winner(
            &pool,
            company_id,
            fork.fork_id,
            winner,
            "gate",
            "conservative branch passed all checks with lower spend",
        )
        .await
        .expect("selection");
        assert_eq!(outcome.archived_branch_ids, vec![fork.branch_ids[1]]);

        let states: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT id, state FROM company_os_run_fork_branches WHERE fork_id = $1")
                .bind(fork.fork_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        for (id, state) in states {
            if id == winner {
                assert_eq!(state, "won");
            } else {
                assert_eq!(state, "archived", "losers are archived, never deleted");
            }
        }
        let rationale: String = sqlx::query_scalar(
            "SELECT selection_rationale FROM company_os_run_forks WHERE id = $1",
        )
        .bind(fork.fork_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(rationale.contains("lower spend"));

        let error = select_winner(
            &pool,
            company_id,
            fork.fork_id,
            fork.branch_ids[1],
            "gate",
            "second thoughts",
        )
        .await
        .expect_err("selection is at-most-once");
        assert!(error.contains("at-most-once"), "{error}");

        let receipts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
              WHERE company_id = $1 AND action = 'run_fork_selected'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1, "exactly one selection receipt");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_foreign_branch_cannot_win_and_empty_rationale_is_refused(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork_a = fork_run(&pool, company_id, parent, 1, "operator-1", &branches())
            .await
            .expect("fork a");
        let mut other = branches();
        other[0].workspace_slug = "ws-other-1".into();
        other[1].workspace_slug = "ws-other-2".into();
        other[0].budget_scope = "fork/other-1".into();
        other[1].budget_scope = "fork/other-2".into();
        let fork_b = fork_run(&pool, company_id, parent, 2, "operator-1", &other)
            .await
            .expect("fork b");

        let error = select_winner(
            &pool,
            company_id,
            fork_a.fork_id,
            fork_b.branch_ids[0],
            "gate",
            "wrong fork's branch",
        )
        .await
        .expect_err("a foreign branch cannot win");
        assert!(error.contains("this fork's executing branches"), "{error}");

        assert!(select_winner(
            &pool,
            company_id,
            fork_a.fork_id,
            fork_a.branch_ids[0],
            "gate",
            "   ",
        )
        .await
        .is_err());
    }
}
